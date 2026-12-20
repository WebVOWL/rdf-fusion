use std::sync::Arc;

use datafusion::{
    common::tree_node::{Transformed, TreeNode, TreeNodeRecursion},
    config::ConfigOptions,
    logical_expr::LogicalPlan,
    optimizer::AnalyzerRule,
};
use itertools::{Either, Itertools};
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

use crate::logical::{
    create_custom_function_expr, distinct_union, is_bgp_or_quad_pattern,
    predicate_pattern,
};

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
    builder: RdfFusionLogicalPlanBuilderContext,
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
            builder: RdfFusionLogicalPlanBuilderContext::new(context),
            active_graph,
            graph_variables,
        }
    }

    /// Triple pattern `?s "geo:hasDefaultGeometry" ?o`.
    fn has_default_geometry_plan(
        &self,
        subject: &TermPattern,
        object: &TermPattern,
    ) -> RdfFusionLogicalPlanBuilder {
        self.builder.create_pattern(
            self.active_graph.clone(),
            self.graph_variables.cloned(),
            predicate_pattern(subject, geo!("hasDefaultGeometry"), object),
        )
    }

    /// Triple pattern `?s "ogc:asGeomLiteral" ?o` as defined in the Query Rewrite Extension.
    // REVIEW If we implement subPropertyOf-entailment, we only need the pattern with "hasSerialization"!
    fn as_geom_literal_plan(
        &self,
        subject: &TermPattern,
        object: &TermPattern,
    ) -> DFResult<RdfFusionLogicalPlanBuilder> {
        self.builder
            .create_pattern(
                self.active_graph.clone(),
                self.graph_variables.cloned(),
                predicate_pattern(subject, geo!("hasSerialization"), object),
            )
            .union(
                self.builder
                    .create_pattern(
                        self.active_graph.clone(),
                        self.graph_variables.cloned(),
                        predicate_pattern(subject, geo!("asWKT"), object),
                    )
                    .build()?,
            )?
            .union(
                self.builder
                    .create_pattern(
                        self.active_graph.clone(),
                        self.graph_variables.cloned(),
                        predicate_pattern(subject, geo!("asGML"), object),
                    )
                    .build()?,
            )?
            .union(
                self.builder
                    .create_pattern(
                        self.active_graph.clone(),
                        self.graph_variables.cloned(),
                        predicate_pattern(subject, geo!("asGeoJSON"), object),
                    )
                    .build()?,
            )?
            .union(
                self.builder
                    .create_pattern(
                        self.active_graph.clone(),
                        self.graph_variables.cloned(),
                        predicate_pattern(subject, geo!("asKML"), object),
                    )
                    .build()?,
            )?
            .union(
                self.builder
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
        so1: &TermPattern, // geo:Feature
        so2: &TermPattern, // geo:Feature
        iri: &str,
    ) -> DFResult<RdfFusionLogicalPlanBuilder> {
        let g2 = &TermPattern::Variable(Variable::new_unchecked("g2"));

        self.has_default_geometry_plan(so2, g2).join(
            self.feature_geometry_plan(so1, g2, iri)?.build()?,
            SparqlJoinType::Inner,
            None,
        )
    }

    /// Return any pairs of `geo:SpatialObject`s where the literal representations of the first object's geometry and the second object fulfill the predicate given by the IRI.
    fn feature_geometry_plan(
        &self,
        so1: &TermPattern, // geo:Feature
        so2: &TermPattern, // geo:Geometry
        iri: &str,
    ) -> DFResult<RdfFusionLogicalPlanBuilder> {
        let g1 = &TermPattern::Variable(Variable::new_unchecked("g1"));

        self.has_default_geometry_plan(so1, g1).join(
            self.geometry_geometry_plan(g1, so2, iri)?.build()?,
            SparqlJoinType::Inner,
            None,
        )
    }

    /// Return any pairs of `geo:SpatialObject`s where the literal representations of the first object and the second object's geometry fulfill the predicate given by the IRI.
    fn geometry_feature_plan(
        &self,
        so1: &TermPattern, // geo:Geometry
        so2: &TermPattern, // geo:Feature
        iri: &str,
    ) -> DFResult<RdfFusionLogicalPlanBuilder> {
        // This rule is the same as the one above, just with the variables swapped!
        let g2 = &TermPattern::Variable(Variable::new_unchecked("g2"));

        self.has_default_geometry_plan(so2, g2).join(
            self.geometry_geometry_plan(so1, g2, iri)?.build()?,
            SparqlJoinType::Inner,
            None,
        )
    }

    /// Return any pairs of `geo:SpatialObject`s whose literal representations fulfill the predicate given by the IRI.
    fn geometry_geometry_plan(
        &self,
        so1: &TermPattern, // geo:Geometry
        so2: &TermPattern, // geo:Geometry
        iri: &str,
    ) -> DFResult<RdfFusionLogicalPlanBuilder> {
        let g1serial = &Variable::new_unchecked("g1serial");
        let g2serial = &Variable::new_unchecked("g2serial");

        let plan1 =
            self.as_geom_literal_plan(so1, &TermPattern::Variable(g1serial.clone()))?;
        let plan2 =
            self.as_geom_literal_plan(so2, &TermPattern::Variable(g2serial.clone()))?;

        // Note that an inner join on columns with no shared variables acts as a cross join.
        let plan = plan1.join(plan2.build()?, SparqlJoinType::Inner, None)?;

        let expr = create_custom_function_expr(&plan, iri, &[g1serial, g2serial])?;

        plan.filter(expr)
    }

    /// Combine all plans in a union and deduplicate the results.
    fn geometry_relation_plan(
        &self,
        so1: &TermPattern,
        so2: &TermPattern,
        iri: &str,
    ) -> DFResult<RdfFusionLogicalPlanBuilder> {
        let feature_feature = self.feature_feature_plan(so1, so2, iri)?;

        let feature_geometry = self.feature_geometry_plan(so1, so2, iri)?;

        let geometry_feature = self.geometry_feature_plan(so1, so2, iri)?;

        let geometry_geometry = self.geometry_geometry_plan(so1, so2, iri)?;

        // Combine the plans and project only the variables.
        let mut projection = Vec::with_capacity(2);
        if let TermPattern::Variable(so1) = so1 {
            projection.push(so1.clone());
        }
        if let TermPattern::Variable(so2) = so2 {
            projection.push(so2.clone());
        }

        let plan = feature_feature
            .union(feature_geometry.build()?)?
            .union(geometry_feature.build()?)?
            .union(geometry_geometry.build()?)?
            .project(projection.as_slice())?
            .distinct()?;
        Ok(plan)
    }

    fn try_transform_bgp(
        &self,
        plan: &LogicalPlan,
    ) -> Option<DFResult<RdfFusionLogicalPlanBuilder>> {
        if let LogicalPlan::Extension(ext) = plan
            && let Some(bgp_node) = ext.node.as_any().downcast_ref::<BgpNode>()
        {
            // Basic Graph Patterns join a bunch of sub-plans together. We need to replace only the ones we transform.
            let (plans, transformed_plans): (
                Vec<&LogicalPlan>,
                Vec<DFResult<RdfFusionLogicalPlanBuilder>>,
            ) = bgp_node.patterns.iter().partition_map(|plan| {
                self.try_transform_quad(plan).map_or_else(
                    || Either::Left(plan),
                    |transformed_plan| Either::Right(transformed_plan),
                )
            });

            // We only create a new plan if we managed to transform any sub-plans.
            transformed_plans
                .into_iter()
                .reduce(|lhs, rhs| lhs?.join(rhs?.build()?, SparqlJoinType::Inner, None))
                .map(|extended_plan| {
                    plans.into_iter().fold(extended_plan, |lhs, rhs| {
                        lhs?.join(rhs.clone(), SparqlJoinType::Inner, None)
                    })
                })
        } else {
            None
        }
    }

    fn try_transform_quad(
        &self,
        plan: &LogicalPlan,
    ) -> Option<DFResult<RdfFusionLogicalPlanBuilder>> {
        // Check if we have a QuadPatternNode with a relevant predicate.
        if let LogicalPlan::Extension(ext) = plan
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
            Some(self.geometry_relation_plan(so1, so2, iri).and_then(
                // If the original plan already includes a result, don't include it again.
                |transformed_plan| transformed_plan.union(plan.clone())?.distinct(),
            ))
        } else {
            None
        }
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
        let transformed_plan = plan.transform_down_up(
            // We need to skip BGPs and Quad Patterns on the way down to avoid transforming the inside of BGPs
            |plan| {
                if is_bgp_or_quad_pattern(&plan) {
                    Ok(Transformed::new(plan, false, TreeNodeRecursion::Jump))
                } else {
                    Ok(Transformed::no(plan))
                }
            },
            |plan| {
                if let Some(extended_plan) = self
                    .try_transform_bgp(&plan)
                    .or_else(|| self.try_transform_quad(&plan))
                {
                    let final_plan = extended_plan?.build()?;
                    // println!("{}", final_plan.display_indent());
                    // Don't rewrite any nodes inside a BGP.
                    Ok(Transformed::new(final_plan, true, TreeNodeRecursion::Jump))
                } else {
                    Ok(Transformed::no(plan))
                }
            },
        )?;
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
