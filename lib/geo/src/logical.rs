use datafusion::logical_expr::{Expr, Extension, LogicalPlan};
use rdf_fusion::logical::{
    RdfFusionLogicalPlanBuilder, bgp::BgpNode, quad_pattern::QuadPatternNode,
};
use rdf_fusion_common::{
    DFResult, NamedNode, NamedNodePattern, TermPattern, TriplePattern, Variable,
};
use rdf_fusion_extensions::functions::FunctionName;

pub use crate::logical::query_rewrite_extension::geo_relation_rewrite_rule;
pub use crate::logical::rdfs_entailment_extension::geo_rdfs_entailment_rule;

/// Generates a function with a match-statement based on the &str pairs provided.
macro_rules! make_str_matcher {
    ($fn_name:ident; $($from:expr => $to:expr),* $(,)?) => {
        fn $fn_name(input: &str) -> Option<&str> {
            match input {
                $( $from => Some($to), )*
                _ => None,
            }
        }
    };
}

#[macro_use]
mod rdfs_data;
mod query_rewrite_extension;
mod rdfs_entailment_extension;

/// Helper function to create a [TriplePattern] with a specific predicate and variables for the subject and object.
fn predicate_pattern(
    subject: &TermPattern,
    predicate_iri: &'static str,
    object: &TermPattern,
) -> TriplePattern {
    TriplePattern {
        subject: subject.clone(),
        predicate: NamedNodePattern::NamedNode(NamedNode::new_unchecked(predicate_iri)),
        object: object.clone(),
    }
}

/// Create an [Expr] for a custom scalar function (identified by its IRI) invoked with the given arguments.
fn create_custom_function_expr(
    plan: &RdfFusionLogicalPlanBuilder,
    iri: &str,
    arguments: &[&Variable],
) -> DFResult<Expr> {
    let expr_builder = plan.expr_builder_root();
    // Build Exprs for the function arguments
    let arguments = arguments
        .iter()
        .map(|variable| expr_builder.variable(variable.as_ref())?.build())
        .collect::<DFResult<Vec<_>>>()?;
    // Try to find the UDF in the registry and make an Expr for it
    expr_builder
        .try_create_builder_for_udf(
            &FunctionName::Custom(NamedNode::new_unchecked(iri)),
            arguments,
        )?
        .build()
}

/// Creates a union of `lhs` and `rhs` such that the final result only includes values from `lhs` if they are not present in `rhs`.
/// FIXME This function currently causes an error due to a potential bug in RDF Fusion.
fn distinct_union(
    lhs: RdfFusionLogicalPlanBuilder,
    rhs: LogicalPlan,
) -> DFResult<RdfFusionLogicalPlanBuilder> {
    let not_exists = lhs.expr_builder_root().not_exists(rhs.clone())?.build()?;
    lhs.filter(not_exists)?.union(rhs)
}

// TODO: This was copied from lib\logical\src\lowering.rs but it should be made public somewhere.
fn is_bgp_or_quad_pattern(plan: &LogicalPlan) -> bool {
    let LogicalPlan::Extension(Extension { node }) = plan else {
        return false;
    };
    let node = node.as_any();
    node.is::<BgpNode>() || node.is::<QuadPatternNode>()
}
