use crate::RdfFusionContextBuilder;
use crate::reasoning::RdfsEntailment;
use crate::results::QueryResults;
use crate::sparql::QueryEvaluationError;
use crate::sparql::{
    QueryExplanation, QueryOptions, RdfFusionQuery, RdfFusionUpdate, UpdateOptions,
    evaluate_query, evaluate_update,
};
use datafusion::common::exec_err;
use datafusion::dataframe::DataFrame;
use datafusion::error::DataFusionError;
use datafusion::execution::SessionState;
use datafusion::prelude::SessionContext;
use rdf_fusion_common::config::{RdfFusionOptions, RdfFusionSessionConfigExt};
use rdf_fusion_common::{DFResult, NamedOrBlankNodeRef};
use rdf_fusion_common::{GraphName, GraphNameRef, NamedNodeRef, QuadRef, TermRef};
use rdf_fusion_encoding::{EncodingName, RdfFusionEncodings};
use rdf_fusion_extensions::RdfFusionContextView;
use rdf_fusion_extensions::functions::RdfFusionFunctionRegistryRef;
use rdf_fusion_extensions::storage::QuadStorage;
use rdf_fusion_logical::{
    ActiveGraph, RdfFusionLogicalPlanBuilder, RdfFusionLogicalPlanBuilderContext,
};
use std::sync::Arc;

/// Represents a connection to an instance of an RDF Fusion engine.
///
/// An RDF Fusion instance consists of:
/// - A [`SessionContext`]. This is the primary interaction point with DataFusion.
/// - An [`RdfFusionFunctionRegistry`] that holds the currently registered RDF Fusion built-ins.
/// - A [`RdfFusionEncodings`] that defines the used encodings.
/// - A reference to a [`QuadStorage`].
#[derive(Clone)]
pub struct RdfFusionContext {
    /// The DataFusion [SessionContext].
    ctx: SessionContext,
    /// Holds references to the registered built-in functions.
    functions: RdfFusionFunctionRegistryRef,
    /// Encoding configurations
    encodings: RdfFusionEncodings,
    /// The storage that backs this instance.
    storage: Arc<dyn QuadStorage>,
    /// The entailment schemes used by queries to this store.
    entailment: Option<RdfsEntailment>,
}

impl RdfFusionContext {
    /// Creates a new [RdfFusionContext] with the default configuration and the given `storage`.
    pub fn new(
        state: SessionState,
        functions: RdfFusionFunctionRegistryRef,
        encodings: RdfFusionEncodings,
        storage: Arc<dyn QuadStorage>,
        entailment: Option<RdfsEntailment>,
    ) -> Self {
        let session_context = SessionContext::from(state);
        Self {
            ctx: session_context,
            functions,
            encodings,
            storage,
            entailment,
        }
    }

    /// Creates a new [RdfFusionContextView] on this context. The resulting view should be passed
    /// around in the RDF Fusion ecosystem to access the current configuration without directly
    /// depending on the [RdfFusionContext].
    pub fn create_view(&self) -> RdfFusionContextView {
        RdfFusionContextView::new(
            Arc::clone(&self.functions),
            self.encodings.clone(),
            self.storage.encoding(),
        )
    }

    /// Provides a reference to the [SessionContext].
    pub fn session_context(&self) -> &SessionContext {
        &self.ctx
    }

    /// Returns a reference to the used [RdfFusionFunctionRegistry].
    pub fn functions(&self) -> &RdfFusionFunctionRegistryRef {
        &self.functions
    }

    /// Returns a reference to the used [RdfFusionEncodings].
    pub fn encodings(&self) -> &RdfFusionEncodings {
        &self.encodings
    }

    /// Provides access to the [QuadStorage] of this instance for writing operations.
    pub fn storage(&self) -> &Arc<dyn QuadStorage> {
        &self.storage
    }

    /// Returns a reference to the used [RdfsEntailment] if entailment is enabled. Otherwise [None].
    pub fn entailment(&self) -> &Option<RdfsEntailment> {
        &self.entailment
    }

    /// Returns the configuration options of this context.
    pub fn options(&self) -> RdfFusionOptions {
        self.ctx
            .state_ref()
            .read()
            .config()
            .rdf_fusion_options_or_default()
    }

    //
    // Querying
    //

    /// Checks whether `quad` is contained in the instance.
    pub async fn contains(&self, quad: &QuadRef<'_>) -> DFResult<bool> {
        let active_graph_info = graph_name_to_active_graph(Some(quad.graph_name));
        let pattern_plan = self.plan_builder_context().create_matching_quads(
            active_graph_info,
            Some(quad.subject.into_owned()),
            Some(quad.predicate.into_owned()),
            Some(quad.object.into_owned()),
        );

        let count = DataFrame::new(self.ctx.state(), pattern_plan.build()?)
            .count()
            .await?;

        Ok(count > 0)
    }

    /// Used for obtaining a [RdfFusionLogicalPlanBuilderContext] for this RDF Fusion instance.
    fn plan_builder_context(&self) -> RdfFusionLogicalPlanBuilderContext {
        RdfFusionLogicalPlanBuilderContext::new(self.create_view())
    }

    /// Returns the number of quads in the instance.
    pub async fn len(&self) -> DFResult<usize> {
        self.storage
            .snapshot()
            .await
            .map_err(|err| DataFusionError::External(Box::new(err)))?
            .len(&self.ctx.state())
            .await
            .map_err(|err| DataFusionError::External(Box::new(err)))
    }

    /// Returns a builder for obtaining all quads that match the given pattern.
    pub fn quads_for_pattern_as_builder(
        &self,
        graph_name: Option<GraphNameRef<'_>>,
        subject: Option<NamedOrBlankNodeRef<'_>>,
        predicate: Option<NamedNodeRef<'_>>,
        object: Option<TermRef<'_>>,
    ) -> RdfFusionLogicalPlanBuilder {
        let active_graph_info = graph_name_to_active_graph(graph_name);
        self.plan_builder_context().create_matching_quads(
            active_graph_info,
            subject.map(NamedOrBlankNodeRef::into_owned),
            predicate.map(NamedNodeRef::into_owned),
            object.map(TermRef::into_owned),
        )
    }

    /// Returns a stream of all quads that match the given pattern.
    ///
    /// If `encoding` is [None], the quads are returned in the native storage encoding.
    pub async fn quads_for_pattern(
        &self,
        graph_name: Option<GraphNameRef<'_>>,
        subject: Option<NamedOrBlankNodeRef<'_>>,
        predicate: Option<NamedNodeRef<'_>>,
        object: Option<TermRef<'_>>,
        encoding: Option<EncodingName>,
    ) -> DFResult<DataFrame> {
        let mut builder =
            self.quads_for_pattern_as_builder(graph_name, subject, predicate, object);

        if let Some(encoding) = encoding {
            builder = builder.with_encoding(encoding)?;
        }

        Ok(DataFrame::new(self.ctx.state(), builder.build()?))
    }

    /// Evaluates a SPARQL [RdfFusionQuery] over the instance.
    pub async fn execute_query(
        &self,
        query: &RdfFusionQuery,
        options: QueryOptions,
    ) -> Result<(QueryResults, QueryExplanation), QueryEvaluationError> {
        Box::pin(evaluate_query(self, query, options)).await
    }

    /// Evaluates a SPARQL [`RdfFusionUpdate`] over the instance.
    pub async fn execute_update(
        &self,
        update: &RdfFusionUpdate,
        options: UpdateOptions,
    ) -> Result<(), QueryEvaluationError> {
        Box::pin(evaluate_update(self, update, options)).await
    }

    /// Updates the reasoning scheme used by queries in this context to match the loaded graphs.
    pub async fn update_entailment_scheme(&mut self) -> Result<(), QueryEvaluationError> {
        if let Some(ref mut entailment) = self.entailment {
            // RDFS-information must be extracted without any AnalyzerRules being applied, so we create a default context to do it.
            let default_context = RdfFusionContextBuilder::default()
                .with_storage(Arc::clone(&self.storage))
                .build()?;
            entailment.update_from_context(&default_context).await
        } else {
            exec_err!("Entailment is not enabled for this context!")? // REVIEW Should this be an exec_err or something else?
        }
    }
}

fn graph_name_to_active_graph(graph_name: Option<GraphNameRef<'_>>) -> ActiveGraph {
    let Some(graph_name) = graph_name else {
        return ActiveGraph::AllGraphs;
    };

    match graph_name {
        GraphNameRef::NamedNode(nn) => {
            ActiveGraph::Union(vec![GraphName::NamedNode(nn.into_owned())])
        }
        GraphNameRef::BlankNode(bnode) => {
            ActiveGraph::Union(vec![GraphName::BlankNode(bnode.into_owned())])
        }
        GraphNameRef::DefaultGraph => ActiveGraph::DefaultGraph,
    }
}
