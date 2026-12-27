use rdf_fusion_common::{
    ActiveGraph, GroundTerm, NamedNode, NamedNodePattern, TermPattern, TriplePattern,
    Variable,
    quads::{COL_GRAPH, COL_OBJECT, COL_PREDICATE, COL_SUBJECT},
};
use rdf_fusion_logical::{RdfFusionLogicalPlanBuilderContext, join::SparqlJoinType};

/// Adds the prefix `http://www.w3.org/1999/02/22-rdf-syntax-ns#` to an expression.
macro_rules! rdf {
    ($e:expr) => {
        concat!("http://www.w3.org/1999/02/22-rdf-syntax-ns#", $e)
    };
}

/// Adds the prefix `http://www.w3.org/2000/01/rdf-schema#` to an expression.
macro_rules! rdfs {
    ($e:expr) => {
        concat!("http://www.w3.org/2000/01/rdf-schema#", $e)
    };
}

#[macro_use]
mod scheme;
#[macro_use]
mod axioms;
mod closure;
mod rdfs;
mod rewriting;
mod rewriting_utils;

use crate::{
    RdfFusionContext, results::QuerySolutionStream, sparql::QueryEvaluationError,
};
pub use crate::{
    reasoning::{
        rdfs::RdfsEntailment, rewriting::rdfs_entailment_rule,
        scheme::RdfsEntailmentScheme,
    },
    scheme_table_entry,
};

/// Query the given ``context`` to extract the information needed for reasoning.
pub(crate) async fn make_extraction_query(
    context: &RdfFusionContext,
) -> Result<QuerySolutionStream, QueryEvaluationError> {
    let plan_builder = RdfFusionLogicalPlanBuilderContext::new(context.create_view());
    let plan = plan_builder
        .create_pattern(
            ActiveGraph::AllGraphs,
            Some(Variable::new_unchecked(COL_GRAPH)),
            TriplePattern {
                subject: TermPattern::Variable(Variable::new_unchecked(COL_SUBJECT)),
                predicate: NamedNodePattern::Variable(Variable::new_unchecked(
                    COL_PREDICATE,
                )),
                object: TermPattern::Variable(Variable::new_unchecked(COL_OBJECT)),
            },
        )
        .join(
            plan_builder
                .create_values(
                    &[Variable::new_unchecked(COL_PREDICATE)],
                    extraction_properties().as_slice(),
                )?
                .build()?,
            SparqlJoinType::Inner,
            None,
        )?
        .with_plain_terms()?
        .build()?;
    let dataframe = context.session_context().execute_logical_plan(plan).await?;
    let results = QuerySolutionStream::try_from_dataframe(dataframe).await?;

    Ok(results)
}

macro_rules! value_term {
    ($e:expr) => {
        Some(GroundTerm::NamedNode(NamedNode::new_unchecked($e)))
    };
}

/// Return the properties needed to extract RDFS-information.
fn extraction_properties() -> Vec<Vec<Option<GroundTerm>>> {
    vec![
        vec![value_term!(rdf!("type"))],
        vec![value_term!(rdfs!("subClassOf"))],
        vec![value_term!(rdfs!("subPropertyOf"))],
        vec![value_term!(rdfs!("domain"))],
        vec![value_term!(rdfs!("range"))],
    ]
}
