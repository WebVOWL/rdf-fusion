use std::sync::Arc;

use rdf_fusion::{
    logical::{RdfFusionLogicalPlanBuilderContext, join::SparqlJoinType},
    store::Store,
};
use rdf_fusion_common::{
    ActiveGraph, GraphName, GroundTerm, NamedNode, NamedNodePattern, TermPattern,
    TriplePattern, Variable,
};
use rdf_fusion_execution::{
    RdfFusionContextBuilder, results::QuerySolutionStream, sparql::QueryEvaluationError,
};
use std::collections::HashMap;

use crate::reasoning::{
    config::{RdfsConfig, RdfsSchemeGroup},
    scheme::RdfsEntailmentScheme,
};

pub struct RdfsEntailment {
    // Each graph maps to the entailment schemes that should be used when querying it.
    // Graphs are organized into groups that should share an entailment scheme, and graphs may appear in multiple groups at once.
    schemes: HashMap<GraphName, Vec<Arc<RdfsEntailmentScheme>>>,
}

impl RdfsEntailment {
    pub async fn initialize(
        store: &Store,
        config: RdfsConfig,
    ) -> Result<Self, QueryEvaluationError> {
        // To extract RDFS-data correctly, we need to query the loaded graphs without doing any rewriting.
        // We copy the pointer to the dataset into a brand new default context.
        let default_store: Store = RdfFusionContextBuilder::default()
            .with_storage(Arc::clone(store.context().storage()))
            .try_into()?;

        let plan_builder = RdfFusionLogicalPlanBuilderContext::new(
            default_store.context().create_view(),
        );

        let mut schemes = HashMap::new();

        for RdfsSchemeGroup { group, scheme } in config.into_scheme_groups() {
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
                            &[vec![
                                Some(GroundTerm::NamedNode(NamedNode::new_unchecked(
                                    rdf!("type"),
                                ))),
                                Some(GroundTerm::NamedNode(NamedNode::new_unchecked(
                                    rdfs!("subClassOf"),
                                ))),
                                Some(GroundTerm::NamedNode(NamedNode::new_unchecked(
                                    rdfs!("subPropertyOf"),
                                ))),
                                Some(GroundTerm::NamedNode(NamedNode::new_unchecked(
                                    rdfs!("domain"),
                                ))),
                                Some(GroundTerm::NamedNode(NamedNode::new_unchecked(
                                    rdfs!("range"),
                                ))),
                            ]],
                        )?
                        .build()?,
                    SparqlJoinType::Inner,
                    None,
                )?
                .build()?;

            let results = QuerySolutionStream::try_from_dataframe(
                default_store
                    .context()
                    .session_context()
                    .execute_logical_plan(plan)
                    .await?,
            )
            .await?;

            let generated_scheme =
                RdfsEntailmentScheme::try_from_solution_stream(results).await?;

            let entailment_scheme = if let Some(user_scheme) = scheme {
                &Arc::new(generated_scheme.merge_with(user_scheme))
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

        Ok(Self { schemes })
    }

    pub fn schemes(&self) -> &HashMap<GraphName, Vec<Arc<RdfsEntailmentScheme>>> {
        &self.schemes
    }
}
