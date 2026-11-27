use std::sync::Arc;

use datafusion::logical_expr::{AggregateUDF, ScalarUDF};
use rdf_fusion_encoding::{RdfFusionEncodings, typed_family::TypedFamilyRef};

/// The type signature for building a custom scalar function.
pub type FnScalarUDF = Box<fn(RdfFusionEncodings) -> Arc<ScalarUDF>>;

/// The type signature for building a custom aggregate function.
pub type FnAggregateUDF = Box<fn(RdfFusionEncodings) -> Arc<AggregateUDF>>;

/// Use this trait to make your extension crate able to integrate with RDF Fusion.
///
/// # Example
/// This example shows how one could integrate a GeoSPARQL extension with RDF Fusion.
///
/// ```ignore
/// pub struct RdfFusionGeoExt;
///
/// impl RdfFusionExtension for RdfFusionGeoExt {
///     fn scalar_functions(&self) -> Vec<FnScalarUDF> {
///         vec![
///             eh_contains_udf,
///             eh_covered_by_udf,
///         ]
///         .into_iter()
///         .map(Box::new)
///         .collect()
///     }
///
///     fn aggregate_functions(&self) -> Vec<FnAggregateUDF> {
///         vec![
///             geo_bounding_box_udaf,
///             geo_bounding_circle_udaf,
///         ]
///         .into_iter()
///         .map(Box::new)
///         .collect()
///     }
///
///     fn typed_families(&self) -> Vec<TypedFamilyRef> {
///         vec![TypedFamilyRef::new::<GeometryFamily>()]
///     }
/// }
/// ```
///
/// You can then add your extension to RDF Fusion like this:
///
/// ```ignore
/// let store = StoreBuilder::new()
///     .in_memory()
///     .with_extension(RdfFusionGeoExt)
///     .build()?;
/// ```
pub trait RdfFusionExtension {
    /// Returns the scalar functions provided by this extension.
    fn scalar_functions(&self) -> Vec<FnScalarUDF>;

    /// Returns the aggregate functions provided by this extension.
    fn aggregate_functions(&self) -> Vec<FnAggregateUDF>;

    /// Returns the typed families provided by this extension.
    fn typed_families(&self) -> Vec<TypedFamilyRef>;
}
