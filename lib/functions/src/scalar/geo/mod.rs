#[macro_use]
pub mod relation;
pub mod coordinate;
pub mod egenhofer;
// pub mod extent;
pub mod region_connection_calc;
pub mod simple_features;

// Not public API.
#[doc(hidden)]
pub mod __private {
    pub use rdf_fusion_encoding::RdfFusionEncodings;
}
pub mod non_topological;

pub mod srid;
pub mod transform;
