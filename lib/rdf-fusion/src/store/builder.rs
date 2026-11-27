use std::sync::Arc;

use crate::store::Store;
use datafusion::common::config_err;
use rdf_fusion_common::DFResult;
use rdf_fusion_encoding::typed_family::TypedFamilyEncoding;
use rdf_fusion_execution::{RdfFusionContext, RdfFusionContextBuilder};
use rdf_fusion_extensions::{
    FnAggregateUDF, FnScalarUDF, RdfFusionExtension, storage::QuadStorage,
};
use rdf_fusion_storage::memory::MemoryQuadStorage;

#[derive(Clone, Default)]
pub struct StoreBuilder {
    context: Option<RdfFusionContext>,
    storage: Option<Arc<dyn QuadStorage>>,
    scalar_functions: Vec<FnScalarUDF>,
    aggregate_functions: Vec<FnAggregateUDF>,
    extensions: Vec<Arc<dyn RdfFusionExtension>>,
}

impl StoreBuilder {
    /// A builder for creating a new [`Store`] instance.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the storage backend of this RDF Fusion instance.
    ///
    /// For more control over the query engine, use [`Self::with_context`] and
    /// [`RdfFusionContextBuilder`].
    pub fn with_storage(mut self, storage: Arc<dyn QuadStorage>) -> Self {
        self.storage = Some(storage);
        self
    }

    /// Sets the [RdfFusionContext] of this RDF Fusion instance.
    ///
    /// This overrides the work of any previously called method of this builder instance.
    pub fn with_context(mut self, context: RdfFusionContext) -> Self {
        self.context = Some(context);
        self
    }

    /// Creates a [`Store`] with a simple in-memory storage for small datasets (e.g., in tests).
    ///
    /// The storage keeps all quads in an indexed in-memory dataset. It is not designed for large
    /// datasets. See [`MemoryQuadStorage`] for details.
    ///
    /// For larger datasets, use [`Self::with_storage`] with a scalable storage (e.g., the Delta
    /// Lake storage).
    pub fn in_memory(self) -> Self {
        self.with_storage(Arc::new(MemoryQuadStorage::new()))
    }

    /// Add extra scalar functions to this RDF Fusion instance.
    ///
    /// This is mostly useful for users seeking to integrate their functions with RDF Fusion.
    pub fn with_scalar_functions(mut self, functions: Vec<FnScalarUDF>) -> Self {
        self.scalar_functions.extend(functions);
        self
    }

    /// Add extra aggregate functions to this RDF Fusion instance.
    ///
    /// This is mostly useful for extension crates seeking to integrate their functions with RDF Fusion.
    pub fn with_aggregate_functions(mut self, functions: Vec<FnAggregateUDF>) -> Self {
        self.aggregate_functions.extend(functions);
        self
    }

    /// Add an extension to this RDF Fusion instance.
    pub fn with_extension(
        mut self,
        extension: impl RdfFusionExtension + 'static,
    ) -> Self {
        self.extensions.push(Arc::new(extension));
        self
    }

    /// Consumes the builder to create the [`Store`].
    pub fn build(self) -> DFResult<Store> {
        let context = self.context.map_or_else(
            || {
                let mut custom_udfs = self.scalar_functions;
                let mut custom_udafs = self.aggregate_functions;
                let mut custom_families = Vec::new();

                for ext in self.extensions {
                    custom_udfs.extend(ext.scalar_functions());
                    custom_udafs.extend(ext.aggregate_functions());
                    custom_families.extend(ext.typed_families());
                }

                let storage = self.storage.map_or_else(
                    || config_err!("store is missing a storage backend"),
                    Ok,
                )?;

                RdfFusionContextBuilder::new(storage)
                    .with_single_partition_session_config()
                    .with_scalar_functions(custom_udfs)
                    .with_aggregate_functions(custom_udafs)
                    .with_typed_families(
                        TypedFamilyEncoding::default_families()
                            .into_iter()
                            .chain(custom_families)
                            .collect(),
                    )
                    .build()
            },
            Ok,
        )?;
        Ok(Store::new(context))
    }
}
