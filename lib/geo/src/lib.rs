//! Extension crate for RDF Fusion implementing the [GeoSPARQL 1.1](https://docs.ogc.org/is/22-047r1/22-047r1.html) standard.
//!
//! This crates implements:
//! - Simple Features
//! - Egenhofer
//! - Region Connection Calculus
//! - Non-topological functions
//! - Aggregate functions
//! - Projections between Coordinate Reference Systems (CRS)
//! - Support for units of measurement
//! - Parsing of GML, GeoJSON, and WKT.
//! - Standard properties for geo:SpatialObject and geo:Feature.
//!
//!
//! Currently, 73 % of the GeoSPARQL 1.0 standard is supported.
//! Note that a comprehensive compliance benchmark for GeoSPARQL 1.1 was not available at the time of making this extension.
//! Thus, a compliance benchmark of GeoSPARQL 1.0 is used for now.
//!
//! For a detailed overview of this crate's GeoSPARQL compliance, please refer to the [compliance benchmark](testsuite/tests/geosparql.rs).
//!
//! All implemented functions are callable using the prefix `geof: <http://www.opengis.net/def/function/geosparql/>`,
//! e.g. `geof:aggUnion(?geometries)`, as defined by the GeoSPARQL standard.

/// Adds the prefix `http://www.opengis.net/ont/geosparql#` to an expression.
macro_rules! geo {
    ($e:expr) => {
        concat!("http://www.opengis.net/ont/geosparql#", $e)
    };
}

/// Adds the prefix `http://www.opengis.net/def/function/geosparql/` to an expression.
macro_rules! geof {
    ($e:expr) => {
        concat!("http://www.opengis.net/def/function/geosparql/", $e)
    };
}

/// Adds the prefix `http://www.opengis.net/ont/sf#` to an expression.
macro_rules! sf {
    ($e:expr) => {
        concat!("http://www.opengis.net/ont/sf#", $e)
    };
}

/// Adds the prefix `http://www.opengis.net/ont/gml#` to an expression.
macro_rules! gml {
    ($e:expr) => {
        concat!("http://www.opengis.net/ont/gml#", $e)
    };
}

/// Adds the prefix `http://www.w3.org/2001/XMLSchema#` to an expression.
macro_rules! xsd {
    ($e:expr) => {
        concat!("http://www.w3.org/2001/XMLSchema#", $e)
    };
}

/// Adds the prefix `http://www.w3.org/1999/02/22-rdf-syntax-ns#` to an expression.
#[expect(unused_macros)]
macro_rules! rdf {
    ($e:expr) => {
        concat!("http://www.w3.org/1999/02/22-rdf-syntax-ns#", $e)
    };
}

/// Adds the prefix `http://www.w3.org/2000/01/rdf-schema#` to an expression.
macro_rules! rdfs {
    ($e:expr) => {
        concat!("http://www.w3.org/2000/01/rdf-schema#", $e)
    };
}

mod aggregate;
pub mod constants;
mod encoding;
#[cfg(test)]
mod geo_tests;
mod logical;
mod scalar;
#[cfg(test)]
mod test_utils;
pub mod util;

use rdf_fusion_common::DFResult;
use rdf_fusion_encoding::typed_family::TypedFamilyRef;
use rdf_fusion_execution::RdfFusionContextBuilder;

pub use crate::aggregate::{
    geo_bounding_box_udaf, geo_bounding_circle_udaf, geo_centroid_udaf,
    geo_concave_hull_udaf, geo_convex_hull_udaf, geo_union_udaf,
};
pub use crate::encoding::{
    GeometryFamily, GeometryFamilyArray, GeometryFormat, GeometryKind, ReprojectToCrs84,
    WktLiteral, parse_geojson, parse_gml, parse_kml, parse_wkt, parse_wkt_literal,
};
use crate::logical::{geo_entailment_scheme, geo_relation_rewrite_rule};
pub use crate::scalar::{
    GeoRelationOp, ModularUDFImpl, eh_contains_udf, eh_covered_by_udf, eh_covers_udf,
    eh_disjoint_udf, eh_equals_udf, eh_inside_udf, eh_meet_udf, eh_overlap_udf,
    geo_area_udf, geo_as_geojson_udf, geo_as_gml_udf, geo_as_kml_udf, geo_as_wkt_udf,
    geo_boundary_udf, geo_bounding_circle_udf, geo_buffer_udf, geo_centroid_udf,
    geo_concave_hull_udf, geo_convex_hull_udf, geo_coordinate_dimension_udf,
    geo_difference_udf, geo_dimension_udf, geo_distance_udf, geo_envelope_udf,
    geo_geometry_n_udf, geo_geometry_type_udf, geo_get_srid_udf, geo_intersection_udf,
    geo_is_3d_udf, geo_is_empty_udf, geo_is_measured_udf, geo_is_simple_udf,
    geo_length_udf, geo_max_x_udf, geo_max_y_udf, geo_max_z_udf, geo_metric_area_udf,
    geo_metric_buffer_udf, geo_metric_distance_udf, geo_metric_length_udf,
    geo_metric_perimeter_udf, geo_min_x_udf, geo_min_y_udf, geo_min_z_udf,
    geo_num_geometries_udf, geo_perimeter_udf, geo_relate_udf, geo_spatial_dimension_udf,
    geo_symmetric_difference_udf, geo_transform_udf, geo_union_udf, get_x_udf, get_y_udf,
    rcc_dc_udf, rcc_ec_udf, rcc_eq_udf, rcc_ntpp_udf, rcc_ntppi_udf, rcc_po_udf,
    rcc_tpp_udf, rcc_tppi_udf, sf_contains_udf, sf_crosses_udf, sf_disjoint_udf,
    sf_equals_udf, sf_intersects_udf, sf_overlaps_udf, sf_touches_udf, sf_within_udf,
};

// Not public API. Used by the exported macros.
#[doc(hidden)]
pub mod __private {
    pub use crate::scalar::ModularScalarUDF;
    pub use datafusion::logical_expr::ScalarUDF;
    pub use rdf_fusion_encoding::RdfFusionEncodings;
}

#[derive(PartialEq, Eq, Debug, Clone, Copy)]

pub struct RdfFusionGeoExtConfigBuilder {
    use_entailment: bool,
    use_rewriting: bool,
    expect_normalized_axis_order: bool,
}

impl RdfFusionGeoExtConfigBuilder {
    pub const fn new() -> Self {
        Self {
            use_entailment: false,
            use_rewriting: false,
            expect_normalized_axis_order: false,
        }
    }
    pub const fn with_entailment(mut self) -> Self {
        self.use_entailment = true;
        self
    }
    pub const fn with_rewriting(mut self) -> Self {
        self.use_rewriting = true;
        self
    }
    pub const fn with_expect_normalized_axis_order(mut self) -> Self {
        self.expect_normalized_axis_order = true;
        self
    }
    pub const fn build(self) -> RdfFusionGeoExtConfig {
        RdfFusionGeoExtConfig::new(
            self.use_entailment,
            self.use_rewriting,
            self.expect_normalized_axis_order,
        )
    }
}

#[derive(PartialEq, Eq, Debug, Clone, Copy)]
pub struct RdfFusionGeoExtConfig {
    use_entailment: bool,
    use_rewriting: bool,
    expect_normalized_axis_order: bool,
}

impl RdfFusionGeoExtConfig {
    pub const fn new(
        use_entailment: bool,
        use_rewriting: bool,
        expect_normalized_axis_order: bool,
    ) -> Self {
        Self {
            use_entailment,
            use_rewriting,
            expect_normalized_axis_order,
        }
    }
    /// Preset config with all optional features disabled.
    pub const fn no_opts() -> Self {
        Self {
            use_entailment: false,
            use_rewriting: false,
            expect_normalized_axis_order: false,
        }
    }
    /// Preset config with only the query rewriting feature enabled.
    pub const fn rewriting() -> Self {
        Self {
            use_entailment: false,
            use_rewriting: true,
            expect_normalized_axis_order: false,
        }
    }
    /// Preset config with only the RDFS entailment feature enabled.
    pub const fn entailment() -> Self {
        Self {
            use_entailment: true,
            use_rewriting: false,
            expect_normalized_axis_order: false,
        }
    }
}

pub trait RdfFusionGeoExt {
    /// Add GeoSPARQL support to this RDF Fusion instance.
    fn with_geo(self, config: RdfFusionGeoExtConfig) -> DFResult<Self>
    where
        Self: Sized;
}

impl RdfFusionGeoExt for RdfFusionContextBuilder {
    fn with_geo(self, config: RdfFusionGeoExtConfig) -> DFResult<Self>
    where
        Self: Sized,
    {
        let mut builder = self
            .with_scalar_functions(vec![
                eh_contains_udf,
                eh_covered_by_udf,
                eh_covers_udf,
                eh_disjoint_udf,
                eh_equals_udf,
                eh_inside_udf,
                eh_meet_udf,
                eh_overlap_udf,
                geo_area_udf,
                geo_as_geojson_udf,
                geo_as_gml_udf,
                geo_as_kml_udf,
                geo_as_wkt_udf,
                geo_boundary_udf,
                geo_bounding_circle_udf,
                geo_buffer_udf,
                geo_centroid_udf,
                geo_concave_hull_udf,
                geo_convex_hull_udf,
                geo_coordinate_dimension_udf,
                geo_difference_udf,
                geo_dimension_udf,
                geo_distance_udf,
                geo_envelope_udf,
                geo_geometry_n_udf,
                geo_geometry_type_udf,
                geo_get_srid_udf,
                geo_intersection_udf,
                geo_is_3d_udf,
                geo_is_empty_udf,
                geo_is_measured_udf,
                geo_is_simple_udf,
                geo_length_udf,
                geo_max_x_udf,
                geo_max_y_udf,
                geo_max_z_udf,
                geo_metric_area_udf,
                geo_metric_buffer_udf,
                geo_metric_distance_udf,
                geo_metric_length_udf,
                geo_metric_perimeter_udf,
                geo_min_x_udf,
                geo_min_y_udf,
                geo_min_z_udf,
                geo_num_geometries_udf,
                geo_perimeter_udf,
                geo_relate_udf,
                geo_spatial_dimension_udf,
                geo_symmetric_difference_udf,
                geo_transform_udf,
                geo_union_udf,
                get_x_udf,
                get_y_udf,
                rcc_dc_udf,
                rcc_ec_udf,
                rcc_eq_udf,
                rcc_ntpp_udf,
                rcc_ntppi_udf,
                rcc_po_udf,
                rcc_tpp_udf,
                rcc_tppi_udf,
                sf_contains_udf,
                sf_crosses_udf,
                sf_disjoint_udf,
                sf_equals_udf,
                sf_intersects_udf,
                sf_overlaps_udf,
                sf_touches_udf,
                sf_within_udf,
            ])
            .with_aggregate_functions(vec![
                geo_bounding_box_udaf,
                geo_bounding_circle_udaf,
                geo_centroid_udaf,
                geo_concave_hull_udaf,
                geo_convex_hull_udaf,
                geo_union_udaf,
            ])
            .with_typed_families(vec![TypedFamilyRef::new::<GeometryFamily>()]);
        if config.use_entailment {
            builder = builder.with_entailment_scheme(geo_entailment_scheme());
        }
        if config.use_rewriting {
            builder = builder.with_analyzer_rules(vec![geo_relation_rewrite_rule]);
        }
        Ok(builder)
    }
}
