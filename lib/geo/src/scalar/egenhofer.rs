use crate::geo_modular_udf;
use crate::scalar::relation::{GeoRelationOp, is_topologically_equal, matches_any_spec};
use geo::{CoordNum, GeoFloat, Geometry};
use rdf_fusion_common::DFResult;
use std::fmt::{Debug, Display, Formatter};
use std::hash::Hash;

geo_modular_udf!(eh_contains_udf, Egenhofer::Contains);
geo_modular_udf!(eh_covered_by_udf, Egenhofer::CoveredBy);
geo_modular_udf!(eh_covers_udf, Egenhofer::Covers);
geo_modular_udf!(eh_disjoint_udf, Egenhofer::Disjoint);
geo_modular_udf!(eh_equals_udf, Egenhofer::Equals);
geo_modular_udf!(eh_meet_udf, Egenhofer::Meet);
geo_modular_udf!(eh_overlap_udf, Egenhofer::Overlap);
geo_modular_udf!(eh_inside_udf, Egenhofer::Inside);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Egenhofer {
    Contains,
    CoveredBy,
    Covers,
    Disjoint,
    Equals,
    Meet,
    Overlap,
    Inside,
}

impl Display for Egenhofer {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            Self::Contains => "http://www.opengis.net/def/function/geosparql/ehContains",
            Self::CoveredBy => {
                "http://www.opengis.net/def/function/geosparql/ehCoveredBy"
            }
            Self::Covers => "http://www.opengis.net/def/function/geosparql/ehCovers",
            Self::Disjoint => "http://www.opengis.net/def/function/geosparql/ehDisjoint",
            Self::Equals => "http://www.opengis.net/def/function/geosparql/ehEquals",
            Self::Meet => "http://www.opengis.net/def/function/geosparql/ehMeet",
            Self::Overlap => "http://www.opengis.net/def/function/geosparql/ehOverlap",
            Self::Inside => "http://www.opengis.net/def/function/geosparql/ehInside",
        };
        f.write_str(name)
    }
}

impl GeoRelationOp for Egenhofer {
    fn evaluate<T: CoordNum + GeoFloat>(
        &self,
        lhs: &Geometry<T>,
        rhs: &Geometry<T>,
    ) -> DFResult<bool> {
        match self {
            Self::Equals => Ok(is_topologically_equal(lhs, rhs)),
            _ => matches_any_spec(lhs, rhs, self.get_specs()),
        }
    }

    fn get_specs(&self) -> &[&'static str] {
        match self {
            Self::Contains => &["T*TFF*FF*"],
            Self::CoveredBy => &["TFF*TFT**"],
            Self::Covers => &["T*TFT*FF*"],
            Self::Disjoint => &["FF*FF****"],
            Self::Equals => &["TFFFTFFFT"],
            Self::Meet => &["FT*******", "F**T*****", "F***T****"],
            Self::Overlap => &["T*T***T**"],
            Self::Inside => &["TFF*FFT**"],
        }
    }
}
