use std::sync::{Arc, RwLock};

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

#[derive(Debug, Clone)]
pub struct RdfsEntailment {
    // Each graph maps to the entailment schemes that should be used when querying it.
    // Graphs are organized into groups that should share an entailment scheme, and graphs may appear in multiple groups at once.
    config: RdfsConfig,
    schemes: HashMap<GraphName, Vec<Arc<RwLock<RdfsEntailmentScheme>>>>,
}

impl RdfsEntailment {
    pub fn new(config: RdfsConfig) -> Self {
        let mut schemes = HashMap::new();
        for RdfsSchemeGroup { graphs, scheme } in config.scheme_groups() {
            let entailment_scheme =
                Arc::new(RwLock::new(if let Some(user_scheme) = scheme {
                    user_scheme.clone()
                } else {
                    RdfsEntailmentScheme::default()
                }));

            for graph in graphs {
                schemes
                    .entry(graph.clone())
                    .and_modify(|vec: &mut Vec<Arc<RwLock<RdfsEntailmentScheme>>>| {
                        vec.push(Arc::clone(&entailment_scheme))
                    })
                    .or_insert_with(|| vec![Arc::clone(&entailment_scheme)]);
            }
        }
        Self { config, schemes }
    }

    /// Regenerate reasoning schemes that would be affected by changes to ``graph``.
    ///
    /// In other words:
    ///
    /// Call this method if ``graph`` has been modified, deleted, or loaded to keep reasoning that involves it up-to-date.
    pub async fn update(
        &mut self,
        context: &RdfFusionContext,
        graph: GraphName,
    ) -> Result<(), QueryEvaluationError> {
        if let Some(affected_schemes) = self.schemes.get_mut(&graph) {
            let mut locks = affected_schemes
                .iter()
                .map(|lock| lock.write().expect("Poisoned lock."))
                .collect::<Vec<_>>();
            // A slightly janky way to access the affected schemes is used since the schemes don't track their participants.
            let mut affected_index: usize = 0;
            for group in self.config.scheme_groups() {
                if group.graphs().contains(&graph) {
                    affected_index += 1;

                    if let Some(scheme) = locks.get_mut(affected_index) {
                        **scheme = generate_scheme_from_context(context, group).await?;
                    }
                }
            }
        }
        Ok(())
    }

    /// Generate reasoning schemes for all graphs as specified by [Self::config]. Will replace all existing schemes.
    pub async fn initialize(
        &mut self,
        context: &RdfFusionContext,
    ) -> Result<(), QueryEvaluationError> {
        // Reset the schemes in case they were already initialized.
        self.schemes = HashMap::new();

        // To extract RDFS-data correctly, we need to query the loaded graphs without doing any rewriting.
        // We copy the pointer to the dataset into a brand new default context.
        let default_context = &RdfFusionContextBuilder::default()
            .with_storage(Arc::clone(context.storage()))
            .build()?;

        for group in self.config.scheme_groups() {
            let entailment_scheme = &Arc::new(RwLock::new(
                generate_scheme_from_context(default_context, group).await?,
            ));

            for graph_name in group.graphs() {
                self.schemes
                    .entry(graph_name.clone())
                    .and_modify(|vec: &mut Vec<Arc<RwLock<RdfsEntailmentScheme>>>| {
                        vec.push(Arc::clone(entailment_scheme))
                    })
                    .or_insert_with(|| vec![Arc::clone(entailment_scheme)]);
            }
        }
        Ok(())
    }

    pub fn schemes(&self) -> &HashMap<GraphName, Vec<Arc<RwLock<RdfsEntailmentScheme>>>> {
        &self.schemes
    }
}

/// Generate a reasoning scheme for the given ``graphs`` in the ``context``.
async fn generate_scheme_from_context(
    context: &RdfFusionContext,
    RdfsSchemeGroup { graphs, scheme }: &RdfsSchemeGroup,
) -> Result<RdfsEntailmentScheme, QueryEvaluationError> {
    let results = make_extraction_query(context, graphs.to_vec()).await?;

    let generated_scheme =
        RdfsEntailmentScheme::try_from_solution_stream(results).await?;

    Ok(if let Some(user_scheme) = scheme {
        generated_scheme.merge_with(user_scheme.clone())
    } else {
        generated_scheme
    })
}

/// Query the given ``graphs`` in the ``context`` to extract the information needed for reasoning.
async fn make_extraction_query(
    context: &RdfFusionContext,
    graphs: Vec<GraphName>,
) -> Result<QuerySolutionStream, QueryEvaluationError> {
    let plan_builder = RdfFusionLogicalPlanBuilderContext::new(context.create_view());

    let plan = plan_builder
        .create_pattern(
            ActiveGraph::Union(graphs),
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
