use std::sync::Arc;

use crate::{
    RdfFusionContextBuilder, results::QuerySolutionStream, sparql::QueryEvaluationError,
};
use rdf_fusion_common::{
    ActiveGraph, GraphName, GroundTerm, NamedNode, NamedNodePattern, TermPattern,
    TriplePattern, Variable,
};
use rdf_fusion_logical::{RdfFusionLogicalPlanBuilderContext, join::SparqlJoinType};
use std::collections::HashMap;

use crate::{
    RdfFusionContext,
    reasoning::{
        config::{RdfsConfig, RdfsSchemeGroup},
        scheme::RdfsEntailmentScheme,
    },
};

pub struct RdfsEntailment {
    // Each graph maps to the entailment schemes that should be used when querying it.
    // Graphs are organized into groups that should share an entailment scheme, and graphs may appear in multiple groups at once.
    config: RdfsConfig,
    schemes: HashMap<GraphName, Vec<Arc<RdfsEntailmentScheme>>>,
}

impl RdfsEntailment {
    pub fn new(config: RdfsConfig) -> Self {
        Self {
            config,
            schemes: HashMap::new(),
        }
    }

    pub async fn initialize(
        &mut self,
        context: &RdfFusionContext,
    ) -> Result<(), QueryEvaluationError> {
        // To extract RDFS-data correctly, we need to query the loaded graphs without doing any rewriting.
        // We copy the pointer to the dataset into a brand new default context.
        let default_context = RdfFusionContextBuilder::default()
            .with_storage(Arc::clone(context.storage()))
            .build()?;

        let plan_builder =
            RdfFusionLogicalPlanBuilderContext::new(default_context.create_view());

        let mut schemes = HashMap::new();

        for RdfsSchemeGroup { group, scheme } in self.config.scheme_groups() {
            let plan = plan_builder
                .create_pattern(
                    ActiveGraph::Union(group.to_vec()),
                    Some(Variable::new_unchecked("g")),
                    TriplePattern {
                        subject: TermPattern::Variable(Variable::new_unchecked("s")),
                        predicate: NamedNodePattern::Variable(Variable::new_unchecked(
                            "p",
                        )),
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
                default_context
                    .session_context()
                    .execute_logical_plan(plan)
                    .await?,
            )
            .await?;

            let generated_scheme =
                RdfsEntailmentScheme::try_from_solution_stream(results).await?;

            let entailment_scheme = if let Some(user_scheme) = scheme {
                &Arc::new(generated_scheme.merge_with(user_scheme.clone()))
            } else {
                &Arc::new(generated_scheme)
            };

            for graph_name in group {
                schemes
                    .entry(graph_name.clone())
                    .and_modify(|vec: &mut Vec<Arc<RdfsEntailmentScheme>>| {
                        vec.push(Arc::clone(entailment_scheme))
                    })
                    .or_insert_with(|| vec![Arc::clone(entailment_scheme)]);
            }
        }
        Ok(())
    }

    pub fn schemes(&self) -> &HashMap<GraphName, Vec<Arc<RdfsEntailmentScheme>>> {
        &self.schemes
    }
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
