use std::{collections::HashMap, sync::LazyLock};

use datafusion::{
    common::tree_node::{Transformed, TreeNode},
    config::ConfigOptions,
    logical_expr::LogicalPlan,
    optimizer::AnalyzerRule,
};
use rdf_fusion::logical::{
    RdfFusionLogicalPlanBuilder, RdfFusionLogicalPlanBuilderContext,
    quad_pattern::QuadPatternNode,
};
use rdf_fusion_common::{
    ActiveGraph, DFResult,
    NamedNodePattern::{self},
    TermPattern::{self},
    TriplePattern, Variable,
};
use rdf_fusion_extensions::RdfFusionContextView;

use crate::logical::{create_geosparql_function_expr, predicate_pattern};

static RELATIONAL_OPERATORS: LazyLock<HashMap<&str, &str>> = LazyLock::new(|| {
    HashMap::from([
        relation_pair!("sfEquals"),
        relation_pair!("sfDisjoint"),
        relation_pair!("sfIntersects"),
        relation_pair!("sfTouches"),
        relation_pair!("sfWithin"),
        relation_pair!("sfContains"),
        relation_pair!("sfOverlaps"),
        relation_pair!("sfCrosses"),
        relation_pair!("ehEquals"),
        relation_pair!("ehDisjoint"),
        relation_pair!("ehMeet"),
        relation_pair!("ehOverlap"),
        relation_pair!("ehCovers"),
        relation_pair!("ehCoveredBy"),
        relation_pair!("ehInside"),
        relation_pair!("ehContains"),
        relation_pair!("rcc8eq"),
        relation_pair!("rcc8dc"),
        relation_pair!("rcc8ec"),
        relation_pair!("rcc8po"),
        relation_pair!("rcc8tppi"),
        relation_pair!("rcc8tpp"),
        relation_pair!("rcc8ntpp"),
        relation_pair!("rcc8ntppi"),
    ])
});

#[derive(Debug)]
struct RelationRewriteRule {
    context: RdfFusionContextView,
}

/// Triple pattern `?s "geo:hasDefaultGeometry" ?o`.
fn has_default_geometry_patterns(
    subject: &Variable,
    object: &Variable,
) -> [TriplePattern; 1] {
    [predicate_pattern(
        subject,
        geo!("hasDefaultGeometry"),
        object,
    )]
}

/// Triple pattern `?s "ogc:asGeomLiteral" ?o` as defined in the Query Rewrite Extension.
fn as_geom_literal_patterns(subject: &Variable, object: &Variable) -> [TriplePattern; 6] {
    [
        predicate_pattern(subject, geo!("hasSerialization"), object),
        predicate_pattern(subject, geo!("asWKT"), object),
        predicate_pattern(subject, geo!("asGML"), object),
        predicate_pattern(subject, geo!("asGeoJSON"), object),
        predicate_pattern(subject, geo!("asKML"), object),
        predicate_pattern(subject, geo!("asDGGS"), object),
    ]
}

/// Return any pairs of `geo:SpatialObject`s whose default geometries' literal representations fulfill the predicate given by the IRI.
fn feature_feature_plan(
    builder: &RdfFusionLogicalPlanBuilderContext,
    so1: &Variable,
    so2: &Variable,
    iri: &str,
) -> DFResult<RdfFusionLogicalPlanBuilder> {
    let g1 = &Variable::new_unchecked("g1");
    let g2 = &Variable::new_unchecked("g2");
    let g1serial = &Variable::new_unchecked("g1serial");
    let g2serial = &Variable::new_unchecked("g2serial");

    let plan = builder.create_bgp(
        &ActiveGraph::DefaultGraph,
        None,
        &[
            has_default_geometry_patterns(so1, g1).as_slice(),
            has_default_geometry_patterns(so2, g2).as_slice(),
            as_geom_literal_patterns(g1, g1serial).as_slice(),
            as_geom_literal_patterns(g2, g2serial).as_slice(),
        ]
        .concat(),
    )?;

    let expr = create_geosparql_function_expr(&plan, iri, &[g1serial, g2serial])?;
    plan.filter(expr)
}

/// Return any pairs of `geo:SpatialObject`s where the literal representations of the first object's geometry and the second object fulfill the predicate given by the IRI.
fn feature_geometry_plan(
    builder: &RdfFusionLogicalPlanBuilderContext,
    so1: &Variable,
    so2: &Variable,
    iri: &str,
) -> DFResult<RdfFusionLogicalPlanBuilder> {
    let g1 = &Variable::new_unchecked("g1");
    let g1serial = &Variable::new_unchecked("g1serial");
    let g2serial = &Variable::new_unchecked("g2serial");

    let plan = builder.create_bgp(
        &ActiveGraph::DefaultGraph,
        None,
        &[
            has_default_geometry_patterns(so1, g1).as_slice(),
            as_geom_literal_patterns(g1, g1serial).as_slice(),
            as_geom_literal_patterns(so2, g2serial).as_slice(),
        ]
        .concat(),
    )?;

    let expr = create_geosparql_function_expr(&plan, iri, &[g1serial, g2serial])?;
    plan.filter(expr)
}

/// Return any pairs of `geo:SpatialObject`s where the literal representations of the first object and the second object's geometry fulfill the predicate given by the IRI.
fn geometry_feature_plan(
    builder: &RdfFusionLogicalPlanBuilderContext,
    so1: &Variable,
    so2: &Variable,
    iri: &str,
) -> DFResult<RdfFusionLogicalPlanBuilder> {
    // This rule is the same as the one above, just with the variables swapped!
    feature_geometry_plan(builder, so2, so1, iri)
}

/// Return any pairs of `geo:SpatialObject`s whose literal representations fulfill the predicate given by the IRI.
fn geometry_geometry_plan(
    builder: &RdfFusionLogicalPlanBuilderContext,
    so1: &Variable,
    so2: &Variable,
    iri: &str,
) -> DFResult<RdfFusionLogicalPlanBuilder> {
    let g1serial = &Variable::new_unchecked("g1serial");
    let g2serial = &Variable::new_unchecked("g2serial");

    let plan = builder.create_bgp(
        &ActiveGraph::DefaultGraph,
        None,
        &[
            as_geom_literal_patterns(so1, g1serial),
            as_geom_literal_patterns(so2, g2serial),
        ]
        .as_flattened(),
    )?;

    let expr = create_geosparql_function_expr(&plan, iri, &[g1serial, g2serial])?;
    plan.filter(expr)
}

/// Combine all plans in a union and deduplicate the results.
fn geometry_relation_plan(
    builder: &RdfFusionLogicalPlanBuilderContext,
    so1: &Variable,
    so2: &Variable,
    iri: &str,
) -> DFResult<RdfFusionLogicalPlanBuilder> {
    let feature_feature = feature_feature_plan(builder, so1, so2, iri)?;

    let feature_geometry = feature_geometry_plan(builder, so1, so2, iri)?;

    let geometry_feature = geometry_feature_plan(builder, so1, so2, iri)?;

    let geometry_geometry = geometry_geometry_plan(builder, so1, so2, iri)?;

    feature_feature
        .union(feature_geometry.build()?)?
        .union(geometry_feature.build()?)?
        .union(geometry_geometry.build()?)?
        .distinct()
}

//NOTE we currently ignore the case where the predicate is a variable.
// This is fine, according to the GeoSPARQL 1.1, section 13.5, which says that when the predicate is a variable,
// all *or* none of the rewriting rules may apply, with implementations being free to decide for themselves.
impl AnalyzerRule for RelationRewriteRule {
    fn analyze(
        &self,
        plan: LogicalPlan,
        _config: &ConfigOptions,
    ) -> DFResult<LogicalPlan> {
        let transformed_plan = plan.transform(|plan| {
            // Check if we have a QuadPatternNode with a relevant predicate.
            // Downcast copied from rdf-fusion\lib\logical\src\bgp\pushdown.rs
            if let LogicalPlan::Extension(ref ext) = plan
                && let Some(quad_pattern_node) =
                    ext.node.as_any().downcast_ref::<QuadPatternNode>()
                && let TriplePattern {
                    subject: TermPattern::Variable(ref so1),
                    predicate: NamedNodePattern::NamedNode(ref predicate),
                    object: TermPattern::Variable(ref so2),
                } = quad_pattern_node.quad_pattern().triple_pattern
                && let Some(iri) = RELATIONAL_OPERATORS.get(predicate.as_str())
            {
                let builder =
                    RdfFusionLogicalPlanBuilderContext::new(self.context.clone());

                let final_plan = geometry_relation_plan(&builder, so1, so2, iri)?
                    .minus(plan.clone())? // If the original plan already includes a result, don't include it again.
                    .union(plan)? // The original plan is allowed to have duplicate results, so we don't use .distinct() here.
                    .build()?;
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
