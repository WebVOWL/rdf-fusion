use std::sync::{Arc, RwLock};

use crate::{results::QuerySolutionStream, sparql::QueryEvaluationError};
use rdf_fusion_common::{
    ActiveGraph, GroundTerm, NamedNode, NamedNodePattern, TermPattern, TriplePattern,
    Variable,
};
use rdf_fusion_logical::{RdfFusionLogicalPlanBuilderContext, join::SparqlJoinType};

use crate::{RdfFusionContext, reasoning::scheme::RdfsEntailmentScheme};

#[derive(Debug, Clone)]
pub struct RdfsEntailment {
    // Each graph maps to the entailment schemes that should be used when querying it.
    // Graphs are organized into groups that should share an entailment scheme, and graphs may appear in multiple groups at once.
    scheme: Arc<RwLock<RdfsEntailmentScheme>>,
}

impl RdfsEntailment {
    pub fn new(scheme: RdfsEntailmentScheme) -> Self {
        Self {
            scheme: Arc::new(RwLock::new(scheme)),
        }
    }

    /// Generate a reasoning scheme for the given ``context``.
    pub async fn from_context(
        context: &RdfFusionContext,
    ) -> Result<Self, QueryEvaluationError> {
        let results = make_extraction_query(context).await?;

        let generated_scheme =
            RdfsEntailmentScheme::try_from_solution_stream(results).await?;

        Ok(Self::new(generated_scheme))
    }

    pub fn scheme(&self) -> &Arc<RwLock<RdfsEntailmentScheme>> {
        &self.scheme
    }
}

/// Query the given ``context`` to extract the information needed for reasoning.
async fn make_extraction_query(
    context: &RdfFusionContext,
) -> Result<QuerySolutionStream, QueryEvaluationError> {
    let plan_builder = RdfFusionLogicalPlanBuilderContext::new(context.create_view());

    let plan = plan_builder
        .create_pattern(
            ActiveGraph::AllGraphs,
            Some(Variable::new_unchecked("g")),
            TriplePattern {
                subject: TermPattern::Variable(Variable::new_unchecked("s")),
                predicate: NamedNodePattern::Variable(Variable::new_unchecked("p")),
                object: TermPattern::Variable(Variable::new_unchecked("o")),
            },
        )
        .join(
            plan_builder
                .create_values(
                    &[Variable::new_unchecked("p")],
                    &[extraction_properties()],
                )?
                .build()?,
            SparqlJoinType::Inner,
            None,
        )?
        .build()?;

    let results = QuerySolutionStream::try_from_dataframe(
        context.session_context().execute_logical_plan(plan).await?,
    )
    .await?;
    Ok(results)
}

macro_rules! value_term {
    ($e:expr) => {
        Some(GroundTerm::NamedNode(NamedNode::new_unchecked($e)))
    };
}

/// Return the properties needed to extract RDFS-information.
fn extraction_properties() -> Vec<Option<GroundTerm>> {
    vec![
        value_term!(rdf!("type")),
        value_term!(rdfs!("subClassOf")),
        value_term!(rdfs!("subPropertyOf")),
        value_term!(rdfs!("domain")),
        value_term!(rdfs!("range")),
    ]
}
