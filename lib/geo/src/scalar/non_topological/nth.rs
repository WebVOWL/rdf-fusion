use datafusion::arrow::datatypes::ArrowNativeType;
use geo::Geometry;
use geo_traits::to_geo::ToGeoGeometry;
use geoarrow::array::GeoArrowArrayAccessor;
use itertools::izip;
use rdf_fusion_common::{AResult, Integer, Numeric};
use rdf_fusion_encoding::typed_family::{
    DowncastTypedFamilyArray, FamilyArray, TypedFamilyArray, TypedFamilyEncodingRef,
};
use rdf_fusion_encoding::typed_family::{NumericFamilyArray, TypedFamily};
use std::fmt::{Debug, Display, Formatter};
use std::sync::Arc;

use crate::encoding::{GeometryFamily, GeometryFamilyArray};
use crate::scalar::modular::ModularUDFImpl;
use crate::scalar::non_topological::NonTopological;
use crate::util::modular_helpers::results_to_geo_family_arr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct GeometryN;

impl Display for GeometryN {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(&NonTopological::GeometryN.to_string())
    }
}

impl ModularUDFImpl for GeometryN {
    const ARITY: usize = 2;
    type DowncastArgs = (GeometryFamilyArray, NumericFamilyArray);
    type Args<'a> = Option<(Geometry, usize, &'a str)>;
    type Return<'b> = Option<(Geometry, &'b str)>;

    fn get_closure<'c>(&self) -> impl Fn(Self::Args<'c>) -> Self::Return<'c> {
        |args| {
            args.and_then(|(g, n, crs)| {
                match g {
                    Geometry::MultiPoint(g) => g.into_iter().nth(n).map(Geometry::Point),
                    Geometry::MultiLineString(g) => {
                        g.into_iter().nth(n).map(Geometry::LineString)
                    }
                    Geometry::MultiPolygon(g) => {
                        g.into_iter().nth(n).map(Geometry::Polygon)
                    }
                    Geometry::GeometryCollection(g) => g.into_iter().nth(n),
                    g => Some(g),
                }
                .map(|g| (g, crs))
            })
        }
    }

    fn get_downcast_args(
        downcasts: Vec<DowncastTypedFamilyArray>,
    ) -> Option<Self::DowncastArgs> {
        match (&downcasts[0], &downcasts[1]) {
            (
                DowncastTypedFamilyArray::Extension(GeometryFamily::FAMILY_ID, lhs_array),
                DowncastTypedFamilyArray::Numeric(rhs_array),
            ) => Some((
                GeometryFamilyArray::from_array_unchecked(Arc::clone(lhs_array)),
                rhs_array.clone(),
            )),
            _ => None,
        }
    }

    fn make_args(
        downcast_args: &Self::DowncastArgs,
    ) -> impl Iterator<Item = Self::Args<'_>> {
        let (lhs, rhs) = downcast_args;
        izip!(lhs.geometries().iter(), 0..rhs.len(), lhs.crs_iter()).map(|p| match p {
            (Some(Ok(g)), u, crs) => g.try_to_geometry().and_then(|g| {
                rhs.get_numeric_opt(u).and_then(|n| {
                    Some(match n {
                        // Indices may be given as i32 or i64
                        Numeric::Int(i) => (g, Integer::from(i).as_i64().as_usize(), crs),
                        Numeric::Integer(i) => (g, i.as_i64().as_usize(), crs),
                        _ => None?,
                    })
                })
            }),
            _ => None,
        })
    }

    fn results_to_tf<'d>(
        results: impl Iterator<Item = Self::Return<'d>>,
        tf_encoding: &TypedFamilyEncodingRef,
    ) -> AResult<TypedFamilyArray> {
        results_to_geo_family_arr(results.collect(), tf_encoding)
    }
}
