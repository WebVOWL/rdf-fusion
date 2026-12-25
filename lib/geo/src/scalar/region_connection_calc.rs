use crate::geo_modular_udf;
use crate::scalar::relation::{GeoRelationOp, is_topologically_equal, matches_any_spec};
use crate::util::functions::dimensions;
use geo::{CoordNum, GeoFloat, Geometry};
use rdf_fusion_common::DFResult;
use std::fmt::{Debug, Display, Formatter};
use std::hash::Hash;

geo_modular_udf!(rcc_dc_udf, RegionConnectionCalculus::Dc);
geo_modular_udf!(rcc_ec_udf, RegionConnectionCalculus::Ec);
geo_modular_udf!(rcc_eq_udf, RegionConnectionCalculus::Eq);
geo_modular_udf!(rcc_ntpp_udf, RegionConnectionCalculus::Ntpp);
geo_modular_udf!(rcc_ntppi_udf, RegionConnectionCalculus::Ntppi);
geo_modular_udf!(rcc_po_udf, RegionConnectionCalculus::Po);
geo_modular_udf!(rcc_tpp_udf, RegionConnectionCalculus::Tpp);
geo_modular_udf!(rcc_tppi_udf, RegionConnectionCalculus::Tppi);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RegionConnectionCalculus {
    /// Disconnected.
    Dc,
    /// Externally connected.
    Ec,
    /// Equals.
    Eq,
    /// Non-tangential proper part.
    Ntpp,
    /// Non-tangential proper part inverse.
    Ntppi,
    /// Partially overlapping.
    Po,
    /// Tangential proper part.
    Tpp,
    /// Tangential proper part inverse.
    Tppi,
}

impl Display for RegionConnectionCalculus {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            Self::Dc => "http://www.opengis.net/def/function/geosparql/rcc8dc",
            Self::Ec => "http://www.opengis.net/def/function/geosparql/rcc8ec",
            Self::Eq => "http://www.opengis.net/def/function/geosparql/rcc8eq",
            Self::Ntpp => "http://www.opengis.net/def/function/geosparql/rcc8ntpp",
            Self::Ntppi => "http://www.opengis.net/def/function/geosparql/rcc8ntppi",
            Self::Po => "http://www.opengis.net/def/function/geosparql/rcc8po",
            Self::Tpp => "http://www.opengis.net/def/function/geosparql/rcc8tpp",
            Self::Tppi => "http://www.opengis.net/def/function/geosparql/rcc8tppi",
        };
        f.write_str(name)
    }
}

impl GeoRelationOp for RegionConnectionCalculus {
    fn evaluate<T: CoordNum + GeoFloat>(
        &self,
        lhs: &Geometry<T>,
        rhs: &Geometry<T>,
    ) -> DFResult<bool> {
        if dimensions(lhs).is_none_or(|d| d == 2)
            && dimensions(rhs).is_none_or(|d| d == 2)
        {
            match self {
                Self::Eq => Ok(is_topologically_equal(lhs, rhs)),
                _ => matches_any_spec(lhs, rhs, self.get_specs()),
            }
        } else {
            Ok(false)
        }
    }

    fn get_specs(&self) -> &[&'static str] {
        match self {
            Self::Dc => &["FFTFFTTTT"],
            Self::Ec => &["FFTFTTTTT"],
            Self::Eq => &["TFFFTFFFT"],
            Self::Ntpp => &["TFFTFFTTT"],
            Self::Ntppi => &["TTTFFTFFT"],
            Self::Po => &["TTTTTTTTT"],
            Self::Tpp => &["TFFTTFTTT"],
            Self::Tppi => &["TTTFTTFFT"],
        }
    }
}
