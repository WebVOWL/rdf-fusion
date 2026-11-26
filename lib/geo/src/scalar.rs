#[macro_use]
mod relation;
mod coordinate;
mod egenhofer;
mod modular;
mod non_topological;
mod region_connection_calc;
mod serialization;
mod simple_features;

pub use crate::scalar::{
    coordinate::{get_x_udf, get_y_udf},
    egenhofer::{
        eh_contains_udf, eh_covered_by_udf, eh_covers_udf, eh_disjoint_udf,
        eh_equals_udf, eh_inside_udf, eh_meet_udf, eh_overlap_udf,
    },
    modular::{ModularScalarUDF, ModularUDFImpl},
    non_topological::*,
    region_connection_calc::{
        rcc_dc_udf, rcc_ec_udf, rcc_eq_udf, rcc_ntpp_udf, rcc_ntppi_udf, rcc_po_udf,
        rcc_tpp_udf, rcc_tppi_udf,
    },
    relation::{GeoRelationOp, GeoSparqlRelationUDF, geo_relate_udf},
    serialization::{geo_as_geojson_udf, geo_as_gml_udf, geo_as_kml_udf, geo_as_wkt_udf},
    simple_features::{
        sf_contains_udf, sf_crosses_udf, sf_disjoint_udf, sf_equals_udf,
        sf_intersects_udf, sf_overlaps_udf, sf_touches_udf, sf_within_udf,
    },
};
