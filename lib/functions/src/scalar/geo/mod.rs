pub mod projections;
pub mod uom;
#[macro_use]
pub mod relation;
pub mod coordinate;
pub mod egenhofer;
pub mod non_topological;
pub mod region_connection_calc;
pub mod simple_features;
pub mod srid;

// Not public API.
#[doc(hidden)]
pub mod __private {
    pub use rdf_fusion_encoding::RdfFusionEncodings;
}
