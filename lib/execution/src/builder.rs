use crate::engine::RdfFusionContext;
use datafusion::execution::runtime_env::{RuntimeEnv, RuntimeEnvBuilder};
use datafusion::prelude::SessionConfig;
use rdf_fusion_common::DFResult;
use rdf_fusion_common::config::RdfFusionOptions;
use rdf_fusion_encoding::typed_family::{
    TypedFamilyEncoding, TypedFamilyEncodingRef, TypedFamilyRef,
};
use rdf_fusion_extensions::storage::QuadStorage;
use rdf_fusion_extensions::{FnAggregateUDF, FnScalarUDF};
use std::sync::Arc;
use url::Url;

/// A builder for creating a new [`RdfFusionContext`] instance.
pub struct RdfFusionContextBuilder {
    quad_storage: Arc<dyn QuadStorage>,
    session_config: Option<SessionConfig>,
    query_runtime: Option<Arc<RuntimeEnv>>,
    register_in_memory_store: bool,
    typed_family_encoding: Option<TypedFamilyEncodingRef>,
    scalar_functions: Vec<FnScalarUDF>,
    aggregate_functions: Vec<FnAggregateUDF>,
}

impl RdfFusionContextBuilder {
    /// Creates a new builder with the given quad storage.
    pub fn new(quad_storage: Arc<dyn QuadStorage>) -> Self {
        Self {
            quad_storage,
            session_config: None,
            query_runtime: None,
            register_in_memory_store: true,
            typed_family_encoding: None,
            scalar_functions: Vec::new(),
            aggregate_functions: Vec::new(),
        }
    }

    /// Creates a new builder with the given quad storage and loads the config from the environment.
    pub fn new_from_env(quad_storage: Arc<dyn QuadStorage>) -> DFResult<Self> {
        Ok(Self {
            quad_storage,
            session_config: Some(session_config_from_env_for_rdf_fusion()?),
            query_runtime: None,
            register_in_memory_store: true,
            typed_family_encoding: None,
            scalar_functions: Vec::new(),
            aggregate_functions: Vec::new(),
        })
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
        self.with_session_config(Some(session_config))
    }

    /// Sets the [`RuntimeEnv`] for this RDF Fusion instance. This can be used to limit the amount
    /// of memory used by the instance.
    pub fn with_runtime_env(mut self, query_runtime: Option<Arc<RuntimeEnv>>) -> Self {
        self.query_runtime = query_runtime;
        self
    }

    /// Sets whether an in-memory object store should be registered.
    pub fn with_register_in_memory_store(
        mut self,
        register_in_memory_store: bool,
    ) -> Self {
        self.register_in_memory_store = register_in_memory_store;
        self
    }

    /// Sets the [`TypedFamilyEncoding`] used for this RDF Fusion instance.
    ///
    /// This controls the types of [`TypedFamily`](rdf_fusion_encoding::typed_family::TypedFamily) RDF Fusion is
    /// able to process, e.g. [`DateTime`](rdf_fusion_encoding::typed_family::DateTimeFamily).
    pub fn with_typed_families(mut self, families: Vec<TypedFamilyRef>) -> Self {
        let typed_family_encoding =
            Arc::new(TypedFamilyEncoding::new_with_families(families));
        self.typed_family_encoding = Some(typed_family_encoding);
        self
    }

    /// Add extra scalar functions to this RDF Fusion instance.
    ///
    /// This is mostly useful for users seeking to integrate their functions with RDF Fusion.
    ///
    /// Note that the default scalar functions of RDF Fusion are registered regardless of this function.
    pub fn with_scalar_functions(mut self, functions: Vec<FnScalarUDF>) -> Self {
        self.scalar_functions.extend(functions);
        self
    }

    /// Add extra aggregate functions to this RDF Fusion instance.
    ///
    /// This is mostly useful for users seeking to integrate their functions with RDF Fusion.
    ///
    /// Note that the default aggregate functions of RDF Fusion are registered regardless of this function.
    pub fn with_aggregate_functions(mut self, functions: Vec<FnAggregateUDF>) -> Self {
        self.aggregate_functions.extend(functions);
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

        let ctx = RdfFusionContext::new(
            session_config,
            query_runtime,
            self.quad_storage,
            self.typed_family_encoding
                .unwrap_or_else(|| Arc::new(TypedFamilyEncoding::default())),
        );

        // Register custom functions.
        let registry = ctx.functions();
        for udf in self.scalar_functions {
            registry.register_udf(udf(ctx.encodings().clone()))?;
        }
        for udaf in self.aggregate_functions {
            registry.register_udaf(udaf(ctx.encodings().clone()))?;
        }

        Ok(ctx)
    }
}

/// Loads a [`SessionConfig`] from the environment with RDF Fusion defaults and [`RdfFusionOptions`]
/// installed.
pub fn session_config_from_env_for_rdf_fusion() -> DFResult<SessionConfig> {
    let mut session_config = SessionConfig::from_env()?;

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
