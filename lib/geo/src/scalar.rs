#[macro_use]
mod relation;
mod coordinate;
mod egenhofer;
mod modular;
mod non_topological;
mod region_connection_calc;
pub mod simple_features;

// Not public API.
#[doc(hidden)]
mod __private {
    pub(crate) use rdf_fusion_encoding::RdfFusionEncodings;
}

pub mod prelude {
    //! Exports all the core types of the scalar module.
    pub use crate::scalar::{
        egenhofer::{
            eh_contains_udf, eh_covered_by_udf, eh_covers_udf, eh_disjoint_udf,
            eh_equals_udf, eh_inside_udf, eh_meet_udf, eh_overlap_udf,
        },
        non_topological::*,
        region_connection_calc::{
            rcc_dc_udf, rcc_ec_udf, rcc_eq_udf, rcc_ntpp_udf, rcc_ntppi_udf, rcc_po_udf,
            rcc_tpp_udf, rcc_tppi_udf,
        },
        relation::{GeoRelationOp, geo_relate_udf},
        simple_features::{
            sf_contains_udf, sf_crosses_udf, sf_disjoint_udf, sf_equals_udf,
            sf_intersects_udf, sf_overlaps_udf, sf_touches_udf, sf_within_udf,
        },
    };
    pub use crate::{geo_modular_udf, geo_relation_udf};
}
