use crate::RdfFusionPlanner;
use crate::engine::RdfFusionContext;
use crate::sparql::{create_optimizer_rules, create_pyhsical_optimizer_rules};
use datafusion::execution::SessionStateBuilder;
use datafusion::execution::runtime_env::{RuntimeEnv, RuntimeEnvBuilder};
use datafusion::functions_aggregate::first_last::FirstValue;
use datafusion::logical_expr::AggregateUDF;
use datafusion::prelude::SessionConfig;
use rdf_fusion_common::DFResult;
use rdf_fusion_common::config::{RdfFusionOptions, RdfFusionSessionConfigExt};
use rdf_fusion_encoding::RdfFusionEncodings;
use rdf_fusion_encoding::plain_term::PLAIN_TERM_ENCODING;
use rdf_fusion_encoding::string::STRING_ENCODING;
use rdf_fusion_encoding::typed_family::{TypedFamilyEncoding, TypedFamilyRef};
use rdf_fusion_extensions::functions::RdfFusionFunctionRegistry;
use rdf_fusion_extensions::storage::QuadStorage;
use rdf_fusion_extensions::{
    FnAggregateUDF, FnAnalyzerRule, FnOptimizerRule, FnPhysicalOptimizerRule,
    FnScalarUDF, RdfFusionContextView,
};
use rdf_fusion_functions::registry::DefaultRdfFusionFunctionRegistry;
use rdf_fusion_storage::memory::MemoryQuadStorage;
use std::iter::once;
use std::sync::Arc;
use url::Url;

/// A builder for creating a new [`RdfFusionContext`] instance.
pub struct RdfFusionContextBuilder {
    storage: Option<Arc<dyn QuadStorage>>,
    session_config: Option<SessionConfig>,
    query_runtime: Option<Arc<RuntimeEnv>>,
    register_in_memory_store: bool,
    scalar_functions: Vec<FnScalarUDF>,
    aggregate_functions: Vec<FnAggregateUDF>,
    typed_families: Vec<TypedFamilyRef>,
    analyzer_rules: Vec<FnAnalyzerRule>,
    optimizer_rules: Vec<FnOptimizerRule>,
    physical_optimizer_rules: Vec<FnPhysicalOptimizerRule>,
}

impl Default for RdfFusionContextBuilder {
    fn default() -> Self {
        Self::new().with_single_partition_session_config()
    }
}

impl RdfFusionContextBuilder {
    /// Creates a new builder.
    pub fn new() -> Self {
        Self {
            storage: None,
            session_config: None,
            query_runtime: None,
            register_in_memory_store: true,
            scalar_functions: Vec::new(),
            aggregate_functions: Vec::new(),
            typed_families: Vec::new(),
            analyzer_rules: Vec::new(),
            optimizer_rules: Vec::new(),
            physical_optimizer_rules: Vec::new(),
        }
    }

    /// Creates a new builder and loads its [`SessionConfig`] from the environment.
    pub fn new_from_env() -> DFResult<Self> {
        Ok(Self::new()
            .with_session_config(Some(session_config_from_env_for_rdf_fusion()?)))
    }

    /// Sets the DataFusion [`SessionConfig`] for this RDF Fusion instance.
    pub fn with_session_config(mut self, session_config: Option<SessionConfig>) -> Self {
        self.session_config = session_config;
        self
    }

    /// Sets the DataFusion [`SessionConfig`] for this RDF Fusion instance.
    pub fn with_single_partition_session_config(self) -> Self {
        let mut session_config = SessionConfig::new()
            .with_batch_size(8192)
            .with_target_partitions(1);
        apply_rdf_fusion_parquet_defaults(&mut session_config);
        let options = session_config.options_mut();
        options.execution.parquet.pushdown_filters = true;
        // The BGP planner orders the joins itself (see `session_config_from_env_for_rdf_fusion`).
        options.optimizer.join_reordering = false;
        self.with_session_config(Some(session_config))
    }

    /// Sets the [`RuntimeEnv`] for this RDF Fusion instance. This can be used to limit the amount
    /// of memory used by the instance.
    pub fn with_runtime_env(mut self, query_runtime: Option<Arc<RuntimeEnv>>) -> Self {
        self.query_runtime = query_runtime;
        self
    }

    /// Sets the storage backend of this RDF Fusion instance.
    pub fn with_storage(mut self, storage: Arc<dyn QuadStorage>) -> Self {
        self.storage = Some(storage);
        self
    }

    /// Creates a simple in-memory storage for small datasets (e.g., in tests).
    ///
    /// The storage keeps all quads in an indexed in-memory dataset. It is not designed for large
    /// datasets. See [`MemoryQuadStorage`] for details.
    ///
    /// For larger datasets, use [`Self::with_storage`] with a scalable storage (e.g., the Delta
    /// Lake storage).
    pub fn in_memory(self) -> Self {
        self.with_storage(Arc::new(MemoryQuadStorage::new()))
    }

    /// Sets whether an in-memory object store should be registered.
    ///
    /// This in-memory store is used by the Parquet and DeltaQuads storage backends.
    ///
    /// Enabled by default.
    pub fn with_in_memory_object_store(mut self, register_in_memory_store: bool) -> Self {
        self.register_in_memory_store = register_in_memory_store;
        self
    }

    /// Add extra [typed families](rdf_fusion_encoding::typed_family::TypedFamily) to this RDF Fusion instance.
    ///
    /// This controls the types of [`TypedFamily`](rdf_fusion_encoding::typed_family::TypedFamily) RDF Fusion is
    /// able to process, e.g. [`DateTime`](rdf_fusion_encoding::typed_family::DateTimeFamily).
    ///
    /// # Important
    /// The [default families](TypedFamilyEncoding::default_families) are always registered and must not
    /// be supplied as argument to this method.
    pub fn with_typed_families(mut self, families: Vec<TypedFamilyRef>) -> Self {
        self.typed_families.extend(families);
        self
    }

    /// Add extra scalar functions to this RDF Fusion instance.
    ///
    /// This is mostly useful for users seeking to integrate their functions with RDF Fusion.
    ///
    /// # Important
    /// The default scalar functions are always registered and must not
    /// be supplied as argument to this method.
    pub fn with_scalar_functions(mut self, functions: Vec<FnScalarUDF>) -> Self {
        self.scalar_functions.extend(functions);
        self
    }

    /// Add extra aggregate functions to this RDF Fusion instance.
    ///
    /// This is mostly useful for users seeking to integrate their functions with RDF Fusion.
    ///
    /// # Important
    /// The default aggregate functions are always registered and must not
    /// be supplied as argument to this method.
    pub fn with_aggregate_functions(mut self, functions: Vec<FnAggregateUDF>) -> Self {
        self.aggregate_functions.extend(functions);
        self
    }

    /// Add extra analyzer rules to this RDF Fusion instance.
    ///
    /// This is mostly useful for users seeking to integrate their functions with RDF Fusion.
    ///
    /// # Important
    /// The default analyzer rules are always registered and must not
    /// be supplied as argument to this method.
    // NOTE There are no default analyzer rules as of writing this but better safe than sorry..
    pub fn with_analyzer_rules(mut self, rules: Vec<FnAnalyzerRule>) -> Self {
        self.analyzer_rules.extend(rules);
        self
    }

    /// Add extra optimizer rules to this RDF Fusion instance.
    ///
    /// This is mostly useful for users seeking to integrate their functions with RDF Fusion.
    ///
    /// # Important
    /// The default optimizer rules are always registered and must not
    /// be supplied as argument to this method.
    pub fn with_optimizer_rules(mut self, rules: Vec<FnOptimizerRule>) -> Self {
        self.optimizer_rules.extend(rules);
        self
    }
    /// Add extra physical optimizer rules to this RDF Fusion instance.
    ///
    /// This is mostly useful for users seeking to integrate their functions with RDF Fusion.
    ///
    /// # Important
    /// The default physical optimizer rules are always registered and must not
    /// be supplied as argument to this method.
    pub fn with_physical_optimizer_rules(
        mut self,
        rules: Vec<FnPhysicalOptimizerRule>,
    ) -> Self {
        self.physical_optimizer_rules.extend(rules);
        self
    }

    /// Consumes the builder to create the [`RdfFusionContext`].
    pub fn build(self) -> DFResult<RdfFusionContext> {
        let mut session_config = match self.session_config {
            None => session_config_from_env_for_rdf_fusion()?,
            Some(session_config) => session_config,
        };

        // Ensure RdfFusionConfig is registered
        if session_config
            .options()
            .extensions
            .get::<RdfFusionOptions>()
            .is_none()
        {
            session_config
                .options_mut()
                .extensions
                .insert(RdfFusionOptions::from_env()?);
        }

        let query_runtime = self.query_runtime.unwrap_or_else(|| {
            RuntimeEnvBuilder::default()
                .build_arc()
                .expect("Default runtime env")
        });

        // Ensure that we have an in-memory object store registered.
        if self.register_in_memory_store {
            let memory_url = Url::parse("memory://").unwrap();
            if query_runtime
                .object_store_registry
                .get_store(&memory_url)
                .is_err()
            {
                query_runtime.register_object_store(
                    &memory_url,
                    Arc::new(object_store::memory::InMemory::new()),
                );
            }
        }

        // Ensure the unknown family is always last.
        let families = {
            let mut default_families = TypedFamilyEncoding::default_families();
            let unknown_family = default_families
                .pop()
                .expect("default families should exist");
            default_families
                .into_iter()
                .chain(self.typed_families)
                .chain(once(unknown_family))
                .collect()
        };

        let typed_family_encoding =
            Arc::new(TypedFamilyEncoding::new_with_families(families)?);

        let storage = self
            .storage
            .unwrap_or_else(|| Arc::new(MemoryQuadStorage::new()));

        // We need the SessionStateBuilder to register rules,
        // since we need to access an RdfFusionContextView.
        // This part was originally inside RdfFusionContext::new
        let object_id_encoding = storage.encoding().object_id_encoding().cloned();
        let encodings = RdfFusionEncodings::new(
            Arc::clone(&PLAIN_TERM_ENCODING),
            typed_family_encoding,
            object_id_encoding,
            Arc::clone(&STRING_ENCODING),
        );

        let registry: Arc<dyn RdfFusionFunctionRegistry> =
            Arc::new(DefaultRdfFusionFunctionRegistry::new(encodings.clone()));
        // Register custom functions.
        for udf in self.scalar_functions {
            registry.register_udf(udf(encodings.clone()))?;
        }
        for udaf in self.aggregate_functions {
            registry.register_udaf(udaf(encodings.clone()))?;
        }

        let context_view = RdfFusionContextView::new(
            Arc::clone(&registry),
            encodings.clone(),
            storage.encoding(),
        );

        let optimization_level = session_config
            .rdf_fusion_options()
            .map(|options| options.execution.optimization_level)
            .unwrap_or_default();
        // No standard analyzer rules as of now
        let analyzer_rules = self
            .analyzer_rules
            .into_iter()
            .map(|rule| rule(context_view.clone()))
            .collect();
        // Extend the standard optimizer rules with the user-defined ones
        let optimizer_rules =
            create_optimizer_rules(context_view.clone(), optimization_level)
                .into_iter()
                .chain(
                    self.optimizer_rules
                        .into_iter()
                        .map(|rule| rule(context_view.clone())),
                )
                .collect();
        // Extend the physical standard optimizer rules with the user-defined ones
        let physical_optimizer_rules =
            create_pyhsical_optimizer_rules(optimization_level)
                .into_iter()
                .chain(
                    self.physical_optimizer_rules
                        .into_iter()
                        .map(|rule| rule(context_view.clone())),
                )
                .collect();

        let state = SessionStateBuilder::new()
            .with_config(session_config)
            .with_runtime_env(query_runtime)
            .with_scalar_functions(registry.udfs())
            .with_aggregate_functions(vec![AggregateUDF::from(FirstValue::new()).into()]) // REVIEW Why are we not using the registry's UDAFs?
            .with_analyzer_rules(analyzer_rules)
            .with_optimizer_rules(optimizer_rules)
            .with_physical_optimizer_rules(physical_optimizer_rules)
            .with_query_planner(Arc::new(RdfFusionPlanner::new(
                context_view,
                Arc::clone(&storage),
            )))
            .build();

        // Now we can finally create the context.
        let ctx = RdfFusionContext::new(state, registry, encodings, storage);

        Ok(ctx)
    }
}

/// Loads a [`SessionConfig`] from the environment with RDF Fusion defaults and [`RdfFusionOptions`]
/// installed.
pub fn session_config_from_env_for_rdf_fusion() -> DFResult<SessionConfig> {
    let mut session_config = SessionConfig::from_env()?;

    // The BGP planner orders the joins (and chooses their build sides) itself. Swapping the
    // inputs of the joins based on DataFusion's statistics is disabled by default.
    if std::env::var("DATAFUSION_OPTIMIZER_JOIN_REORDERING").is_err() {
        session_config.options_mut().optimizer.join_reordering = false;
    }
    apply_rdf_fusion_parquet_defaults(&mut session_config);

    session_config
        .options_mut()
        .extensions
        .insert(RdfFusionOptions::from_env()?);

    Ok(session_config)
}

/// Applies RDF Fusion's defaults for writing Parquet files to the `session_config`.
///
/// An option is only changed if it has not been set via its environment variable (e.g.,
/// `DATAFUSION_EXECUTION_PARQUET_MAX_ROW_GROUP_SIZE`). The defaults differ from DataFusion's
/// defaults as follows:
/// - Smaller pages and row groups allow more fine-grained pruning for selective lookups.
/// - Longer statistics, as IRIs often share long prefixes.
/// - Bloom filters are written, with a number of distinct values that fits the row group size.
pub fn apply_rdf_fusion_parquet_defaults(session_config: &mut SessionConfig) {
    let is_unset = |name: &str| {
        std::env::var(format!("DATAFUSION_EXECUTION_PARQUET_{name}")).is_err()
    };
    let parquet = &mut session_config.options_mut().execution.parquet;

    if is_unset("DATA_PAGE_ROW_COUNT_LIMIT") {
        parquet.data_page_row_count_limit = 1024;
    }
    if is_unset("MAX_ROW_GROUP_SIZE") {
        parquet.max_row_group_size = 32 * 1024;
    }
    if is_unset("STATISTICS_TRUNCATE_LENGTH") {
        parquet.statistics_truncate_length = Some(256);
    }
    if is_unset("COLUMN_INDEX_TRUNCATE_LENGTH") {
        parquet.column_index_truncate_length = Some(256);
    }
    if is_unset("BLOOM_FILTER_ON_WRITE") {
        parquet.bloom_filter_on_write = true;
    }
    if is_unset("BLOOM_FILTER_NDV") && parquet.bloom_filter_on_write {
        parquet.bloom_filter_ndv = Some((parquet.max_row_group_size / 4) as u64);
    }
}
