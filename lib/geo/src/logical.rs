use datafusion::logical_expr::Expr;
use rdf_fusion::logical::RdfFusionLogicalPlanBuilder;
use rdf_fusion_common::{
    DFResult, NamedNode, NamedNodePattern, TermPattern, TriplePattern, Variable,
};
use rdf_fusion_extensions::functions::FunctionName;

pub use crate::logical::query_rewrite_extension::geo_relation_rewrite_rule;

/// Adds the prefix `http://www.opengis.net/ont/geosparql#` to an expression.
macro_rules! geo {
    ($e:expr) => {
        concat!("http://www.opengis.net/ont/geosparql#", $e)
    };
}

/// Adds the prefix `http://www.opengis.net/def/function/geosparql/` to an expression.
macro_rules! geof {
    ($e:expr) => {
        concat!("http://www.opengis.net/def/function/geosparql/", $e)
    };
}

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
mod query_rewrite_extension;
mod rdfs_entailment_extension;

/// Helper function to create a [TriplePattern] with a specific predicate and variables for the subject and object.
fn predicate_pattern(
    subject: &Variable,
    predicate_iri: &'static str,
    object: &Variable,
) -> TriplePattern {
    TriplePattern {
        subject: TermPattern::Variable(subject.clone()),
        predicate: NamedNodePattern::NamedNode(NamedNode::new_unchecked(predicate_iri)),
        object: TermPattern::Variable(object.clone()),
    }
}

/// Create an [Expr] for a custom scalar function (identified by its IRI) invoked with the given arguments.
fn create_geosparql_function_expr(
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
