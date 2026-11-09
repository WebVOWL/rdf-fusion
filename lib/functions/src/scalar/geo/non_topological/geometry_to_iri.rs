use crate::scalar::extension_helpers::modular::ModularUDFTrait;
use crate::scalar::geo::non_topological::non_topological::NonTopological;
use crate::scalar::geo::non_topological::{
    get_downcast_to_geo_family_arr, make_unary_arrow_geometry_args,
};
use std::fmt::{Display, Formatter};

use geo::Geometry;
use geo_traits::to_geo::ToGeoGeometry;
use geoarrow::array::Geometry as ArrowGeometry;
use rdf_fusion_common::AResult;
use rdf_fusion_encoding::typed_family::{GeometryFamilyArray, StringFamilyArray};
use rdf_fusion_encoding::typed_family::{TypedFamilyArray, TypedFamilyEncodingRef};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GeometryToIri {
    /// Returns the IRI corresponding to the SRS of the given geometry
    GetSRID,
    /// Returns the IRI corresponding to the type of the geometry
    ///
    /// Could work with plain term *and* typed value encoding
    GeometryType,
}

impl Display for GeometryToIri {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(&NonTopological::GeometryToIri(*self).to_string())
    }
}

impl ModularUDFTrait for GeometryToIri {
    const ARITY: usize = 1;
    type DowncastArgs = GeometryFamilyArray;
    type Args<'a> = ArrowGeometry<'a>;
    type Return = Option<&'static str>;

    fn get_closure(&self) -> impl Fn(Self::Args<'_>) -> Self::Return + '_ {
        match self {
            Self::GetSRID => todo!(),
            Self::GeometryType => |g: ArrowGeometry<'_>| {
                Some(match g.try_to_geometry()? {
                    Geometry::Point(_) => "http://www.opengis.net/ont/sf#Point",
                    Geometry::Line(_) => "http://www.opengis.net/ont/sf#Line",
                    Geometry::LineString(_) => "http://www.opengis.net/ont/sf#LineString",
                    Geometry::Polygon(_) => "http://www.opengis.net/ont/sf#Polygon",
                    Geometry::MultiPoint(_) => "http://www.opengis.net/ont/sf#MultiPoint",
                    Geometry::MultiLineString(_) => {
                        "http://www.opengis.net/ont/sf#MultiLineString"
                    }
                    Geometry::MultiPolygon(_) => {
                        "http://www.opengis.net/ont/sf#MultiPolygon"
                    }
                    Geometry::GeometryCollection(_) => {
                        "http://www.opengis.net/ont/sf#GeometryCollection"
                    }
                    Geometry::Rect(_) => "http://www.opengis.net/ont/sf#Polygon",
                    Geometry::Triangle(_) => "http://www.opengis.net/ont/sf#Triangle",
                })
            },
        }
    }

    fn results_to_tf(
        results: Vec<Self::Return>,
        tf_encoding: &TypedFamilyEncodingRef,
    ) -> AResult<TypedFamilyArray> {
        tf_encoding
            .create_array_from_family(StringFamilyArray::new_simple(results.into()))
    }

    fn get_downcast_args(
        downcasts: Vec<rdf_fusion_encoding::typed_family::DowncastTypedFamilyArray>,
    ) -> Option<Self::DowncastArgs> {
        get_downcast_to_geo_family_arr(downcasts)
    }

    fn make_args(downcast_args: &Self::DowncastArgs) -> Option<Vec<Self::Args<'_>>> {
        make_unary_arrow_geometry_args(downcast_args)
    }
}
