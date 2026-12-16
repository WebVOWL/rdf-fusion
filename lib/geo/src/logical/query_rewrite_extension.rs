use std::sync::Arc;

use datafusion::{
    common::tree_node::{Transformed, TreeNode, TreeNodeRecursion},
    config::ConfigOptions,
    logical_expr::LogicalPlan,
    optimizer::AnalyzerRule,
};
use rdf_fusion::logical::{
    RdfFusionLogicalPlanBuilder, RdfFusionLogicalPlanBuilderContext, bgp::BgpNode,
    join::SparqlJoinType, quad_pattern::QuadPatternNode,
};
use rdf_fusion_common::{
    ActiveGraph, DFResult,
    NamedNodePattern::{self},
    TermPattern::{self},
    TriplePattern, Variable,
};
use rdf_fusion_extensions::RdfFusionContextView;

use crate::logical::{create_custom_function_expr, predicate_pattern};

/// Generates a function with a match-statement based on the &strs provided.
///
/// For each case, the lhs will be prefixed with [geo!] and the rhs will be prefixed with [geof!].
macro_rules! make_relation_entailment {
    ($fn_name:ident; $($case:expr),* $(,)?) => {
        make_str_matcher!(
            $fn_name;
            $(geo!($case) => geof!($case)),*
        );
    };
}

make_relation_entailment!(
relational_operator;
    "sfEquals",
    "sfDisjoint",
    "sfIntersects",
    "sfTouches",
    "sfWithin",
    "sfContains",
    "sfOverlaps",
    "sfCrosses",
    "ehEquals",
    "ehDisjoint",
    "ehMeet",
    "ehOverlap",
    "ehCovers",
    "ehCoveredBy",
    "ehInside",
    "ehContains",
    "rcc8eq",
    "rcc8dc",
    "rcc8ec",
    "rcc8po",
    "rcc8tppi",
    "rcc8tpp",
    "rcc8ntpp",
    "rcc8ntppi",
);

#[derive(Debug)]
struct RelationRewriteRule<'a> {
    context: RdfFusionContextView,
    active_graph: ActiveGraph,
    graph_variables: Option<&'a Variable>,
}

impl<'a> RelationRewriteRule<'a> {
    pub fn new(
        context: RdfFusionContextView,
        active_graph: ActiveGraph,
        graph_variables: Option<&'a Variable>,
    ) -> Self {
        Self {
            context,
            active_graph,
            graph_variables,
        }
    }

    /// Triple pattern `?s "geo:hasDefaultGeometry" ?o`.
    fn has_default_geometry_plan(
        &self,
        builder: &RdfFusionLogicalPlanBuilderContext,
        subject: &TermPattern,
        object: &TermPattern,
    ) -> RdfFusionLogicalPlanBuilder {
        builder.create_pattern(
            self.active_graph.clone(),
            self.graph_variables.cloned(),
            predicate_pattern(subject, geo!("hasDefaultGeometry"), object),
        )
    }

    /// Triple pattern `?s "ogc:asGeomLiteral" ?o` as defined in the Query Rewrite Extension.
    // REVIEW If we implement subPropertyOf-entailment, we only need the pattern with "hasSerialization"!
    fn as_geom_literal_plan(
        &self,
        builder: &RdfFusionLogicalPlanBuilderContext,
        subject: &TermPattern,
        object: &TermPattern,
    ) -> DFResult<RdfFusionLogicalPlanBuilder> {
        builder
            .create_pattern(
                self.active_graph.clone(),
                self.graph_variables.cloned(),
                predicate_pattern(subject, geo!("hasSerialization"), object),
            )
            .union(
                builder
                    .create_pattern(
                        self.active_graph.clone(),
                        self.graph_variables.cloned(),
                        predicate_pattern(subject, geo!("asWKT"), object),
                    )
                    .build()?,
            )?
            .union(
                builder
                    .create_pattern(
                        self.active_graph.clone(),
                        self.graph_variables.cloned(),
                        predicate_pattern(subject, geo!("asGML"), object),
                    )
                    .build()?,
            )?
            .union(
                builder
                    .create_pattern(
                        self.active_graph.clone(),
                        self.graph_variables.cloned(),
                        predicate_pattern(subject, geo!("asGeoJSON"), object),
                    )
                    .build()?,
            )?
            .union(
                builder
                    .create_pattern(
                        self.active_graph.clone(),
                        self.graph_variables.cloned(),
                        predicate_pattern(subject, geo!("asKML"), object),
                    )
                    .build()?,
            )?
            .union(
                builder
                    .create_pattern(
                        self.active_graph.clone(),
                        self.graph_variables.cloned(),
                        predicate_pattern(subject, geo!("asDGGS"), object),
                    )
                    .build()?,
            )
    }

    /// Return any pairs of `geo:SpatialObject`s whose default geometries' literal representations fulfill the predicate given by the IRI.
    fn feature_feature_plan(
        &self,
        builder: &RdfFusionLogicalPlanBuilderContext,
        so1: &TermPattern, // geo:Feature
        so2: &TermPattern, // geo:Feature
        iri: &str,
    ) -> DFResult<RdfFusionLogicalPlanBuilder> {
        let g2 = &TermPattern::Variable(Variable::new_unchecked("g2"));

        self.has_default_geometry_plan(builder, so2, g2).join(
            self.feature_geometry_plan(builder, so1, g2, iri)?.build()?,
            SparqlJoinType::Inner,
            None,
        )
    }

    /// Return any pairs of `geo:SpatialObject`s where the literal representations of the first object's geometry and the second object fulfill the predicate given by the IRI.
    fn feature_geometry_plan(
        &self,
        builder: &RdfFusionLogicalPlanBuilderContext,
        so1: &TermPattern, // geo:Feature
        so2: &TermPattern, // geo:Geometry
        iri: &str,
    ) -> DFResult<RdfFusionLogicalPlanBuilder> {
        let g1 = &TermPattern::Variable(Variable::new_unchecked("g1"));

        self.has_default_geometry_plan(builder, so1, g1).join(
            self.geometry_geometry_plan(builder, g1, so2, iri)?
                .build()?,
            SparqlJoinType::Inner,
            None,
        )
    }

    /// Return any pairs of `geo:SpatialObject`s where the literal representations of the first object and the second object's geometry fulfill the predicate given by the IRI.
    fn geometry_feature_plan(
        &self,
        builder: &RdfFusionLogicalPlanBuilderContext,
        so1: &TermPattern, // geo:Geometry
        so2: &TermPattern, // geo:Feature
        iri: &str,
    ) -> DFResult<RdfFusionLogicalPlanBuilder> {
        // This rule is the same as the one above, just with the variables swapped!
        self.feature_geometry_plan(builder, so2, so1, iri)
    }

    /// Return any pairs of `geo:SpatialObject`s whose literal representations fulfill the predicate given by the IRI.
    fn geometry_geometry_plan(
        &self,
        builder: &RdfFusionLogicalPlanBuilderContext,
        so1: &TermPattern, // geo:Geometry
        so2: &TermPattern, // geo:Geometry
        iri: &str,
    ) -> DFResult<RdfFusionLogicalPlanBuilder> {
        let g1serial = &Variable::new_unchecked("g1serial");
        let g2serial = &Variable::new_unchecked("g2serial");

        let plan1 = self.as_geom_literal_plan(
            builder,
            so1,
            &TermPattern::Variable(g1serial.clone()),
        )?;
        let plan2 = self.as_geom_literal_plan(
            builder,
            so2,
            &TermPattern::Variable(g2serial.clone()),
        )?;

        // Note that an inner join on columns with no shared variables acts as a cross join.
        let plan = plan1.join(plan2.build()?, SparqlJoinType::Inner, None)?;

        let expr = create_custom_function_expr(&plan, iri, &[g1serial, g2serial])?;

        // Project only the variables.
        let mut projection = Vec::with_capacity(2);
        if let TermPattern::Variable(so1) = so1 {
            projection.push(so1.clone());
        }
        if let TermPattern::Variable(so2) = so2 {
            projection.push(so2.clone());
        }

        plan.filter(expr)?.project(projection.as_slice())
    }

    /// Combine all plans in a union and deduplicate the results.
    fn geometry_relation_plan(
        &self,
        builder: &RdfFusionLogicalPlanBuilderContext,
        so1: &TermPattern,
        so2: &TermPattern,
        iri: &str,
    ) -> DFResult<RdfFusionLogicalPlanBuilder> {
        let feature_feature = self.feature_feature_plan(builder, so1, so2, iri)?;

        let feature_geometry = self.feature_geometry_plan(builder, so1, so2, iri)?;

        let geometry_feature = self.geometry_feature_plan(builder, so1, so2, iri)?;

        let geometry_geometry = self.geometry_geometry_plan(builder, so1, so2, iri)?;

        feature_feature
            .union(feature_geometry.build()?)?
            .union(geometry_feature.build()?)?
            .union(geometry_geometry.build()?)?
            .distinct()
    }
}

//NOTE we currently ignore the case where the predicate is a variable.
// This is fine, according to the GeoSPARQL 1.1, section 13.5, which says that when the predicate is a variable,
// all *or* none of the rewriting rules may apply, with implementations being free to decide for themselves.
impl<'a> AnalyzerRule for RelationRewriteRule<'a> {
    fn analyze(
        &self,
        plan: LogicalPlan,
        _config: &ConfigOptions,
    ) -> DFResult<LogicalPlan> {
        let transformed_plan = plan.transform(|plan| {
            if let LogicalPlan::Extension(ref ext) = plan
                && let Some(bgp_node) = ext.node.as_any().downcast_ref::<BgpNode>()
            {
                let mut plan_extensions = Vec::new();
                let builder =
                    RdfFusionLogicalPlanBuilderContext::new(self.context.clone());

                for pattern in bgp_node.patterns.iter() {
                    pattern.apply(|bgp_plan| {
                        // Check if we have a QuadPatternNode with a relevant predicate.
                        if let LogicalPlan::Extension(ext) = bgp_plan
                            && let Some(quad_pattern_node) =
                                ext.node.as_any().downcast_ref::<QuadPatternNode>()
                            && let TriplePattern {
                                subject: ref so1,
                                predicate: NamedNodePattern::NamedNode(ref predicate),
                                object: ref so2,
                            } = quad_pattern_node.quad_pattern().triple_pattern
                            && let Some(iri) = relational_operator(predicate.as_str())
                        {
                            // Build a plan for the associated query function.
                            plan_extensions.push(
                                self.geometry_relation_plan(&builder, so1, so2, iri)?, //self.geometry_geometry_plan(&builder, so1, so2, iri)?,
                            );
                        }
                        Ok(TreeNodeRecursion::Continue)
                    })?;
                }

                if plan_extensions.is_empty() {
                    return Ok(Transformed::no(plan));
                }

                let mut iter = plan_extensions.into_iter();
                let mut extended_plan =
                    iter.next().expect("Iterator should not be empty");
                for extension in iter {
                    extended_plan = extended_plan.union(extension.build()?)?;
                }

                // If the original plan already includes a result, don't include it again.
                let not_exists = extended_plan
                    .expr_builder_root()
                    .not_exists(plan.clone())?
                    .build()?;
                let final_plan =
                    extended_plan.filter(not_exists)?.union(plan)?.build()?;

                Ok(Transformed::yes(final_plan))
            } else {
                Ok(Transformed::no(plan))
            }
        })?;
        Ok(transformed_plan.data)
    }

    fn name(&self) -> &str {
        "query_rewrite_extension"
    }
}

pub fn geo_relation_rewrite_rule(
    context: RdfFusionContextView,
) -> Arc<dyn AnalyzerRule + Send + Sync> {
    Arc::new(RelationRewriteRule::new(
        context,
        ActiveGraph::DefaultGraph,
        None,
        // TODO: Get these from somewhere
    ))
}
