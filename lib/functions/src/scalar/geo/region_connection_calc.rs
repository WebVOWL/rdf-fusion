use crate::scalar::geo::relation::GeoRelationOp;
use std::fmt::{Debug, Display, Formatter};
use std::hash::Hash;

geo_relation_udf!(rcc_dc_udf, RegionConnectionCalculus::DC);
geo_relation_udf!(rcc_ec_udf, RegionConnectionCalculus::EC);
geo_relation_udf!(rcc_eq_udf, RegionConnectionCalculus::EQ);
geo_relation_udf!(rcc_ntpp_udf, RegionConnectionCalculus::NTPP);
geo_relation_udf!(rcc_ntppi_udf, RegionConnectionCalculus::NTPPI);
geo_relation_udf!(rcc_po_udf, RegionConnectionCalculus::PO);
geo_relation_udf!(rcc_tpp_udf, RegionConnectionCalculus::TPP);
geo_relation_udf!(rcc_tppi_udf, RegionConnectionCalculus::TPPI);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RegionConnectionCalculus {
    /// Disconnected.
    DC,
    /// Externally connected.
    EC,
    /// Equals.
    EQ,
    /// Non-tangential proper part.
    NTPP,
    /// Non-tangential proper part inverse.
    NTPPI,
    /// Partially overlapping.
    PO,
    /// Tangential proper part.
    TPP,
    /// Tangential proper part inverse.
    TPPI,
}

impl Display for RegionConnectionCalculus {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            Self::DC => "http://www.opengis.net/def/function/geosparql/rcc8dc",
            Self::EC => "http://www.opengis.net/def/function/geosparql/rcc8ec",
            Self::EQ => "http://www.opengis.net/def/function/geosparql/rcc8eq",
            Self::NTPP => "http://www.opengis.net/def/function/geosparql/rcc8ntpp",
            Self::NTPPI => "http://www.opengis.net/def/function/geosparql/rcc8ntppi",
            Self::PO => "http://www.opengis.net/def/function/geosparql/rcc8po",
            Self::TPP => "http://www.opengis.net/def/function/geosparql/rcc8tpp",
            Self::TPPI => "http://www.opengis.net/def/function/geosparql/rcc8tppi",
        };
        f.write_str(name)
    }
}

impl GeoRelationOp for RegionConnectionCalculus {
    fn get_specs(&self) -> &[&'static str] {
        match self {
            Self::DC => &["FFTFFTTTT"],
            Self::EC => &["FFTFTTTTT"],
            Self::EQ => &["TFFFTFFFT"],
            Self::NTPP => &["TFFTFFTTT"],
            Self::NTPPI => &["TTTFFTFFT"],
            Self::PO => &["TTTTTTTTT"],
            Self::TPP => &["TFFTTFTTT"],
            Self::TPPI => &["TTTFTTFFT"],
        }
    }
}
