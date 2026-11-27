//! Extension crate for RDF Fusion implementing the [GeoSPARQL](https://docs.ogc.org/is/22-047r1/22-047r1.html) standard.
//!
//! This crates implements:
//! - Simple Features
//! - Egenhofer
//! - Region Connection Calculus
//! - Non-topological functions
//! - Aggregate functions
//! - Projections between Coordinate Reference Systems (CRS)
//! - Support for units of measurement
//! - and more.
//!
//! Currently, 46% of the standard is supported.
//!
//! For a detailed overview of this crate's GeoSPARQL compliance, please refer to the [compliance benchmark](testsuite/tests/geosparql.rs).
//!
//! All implemented functions are callable using the prefix `geof: <http://www.opengis.net/def/function/geosparql/>`,
//! e.g. `geof:aggUnion(?geometries)`, as defined in the GeoSPARQL standard.

mod aggregate;
mod constants;
mod encoding;
mod scalar;
mod util;

pub mod prelude {
    //! Exports all the core types of the crate.
    pub use crate::aggregate::{
        geo_bounding_box_udaf, geo_bounding_circle_udaf, geo_centroid_udaf,
        geo_concave_hull_udaf, geo_convex_hull_udaf, geo_union_udaf,
    };
    pub use crate::constants::crs::*;
    pub use crate::scalar::prelude::*;
    pub use crate::util::projections::{from_wm, to_wm};
}
