use geo::{
    BoundingRect, Centroid, ConcaveHull, ConvexHull, CoordsIter, Geometry, LineString,
};
use geo_traits::to_geo::ToGeoGeometry;
use rdf_fusion_common::{AResult, DFResult};
use rdf_fusion_encoding::typed_family::{
    DowncastTypedFamilyArray, GeometryFamilyArray, TypedFamilyArray,
    TypedFamilyEncodingRef,
};

use crate::{
    aggregates::welzl,
    scalar::{
        extension_helpers::modular::ModularUDFTrait,
        geo::non_topological::{
            get_downcast_to_geo_family_arr, make_unary_wm_geometry_args_with_crs,
            non_topological::NonTopological, wm_results_to_geo_family_arr,
        },
    },
};
use std::fmt::{Debug, Display, Formatter};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GeometryToGeometry {
    Boundary,
    BoundingCircle,
    Centroid,
    ConvexHull,
    ConcaveHull,
    /// Returns the minimum bounding box for the given geometry
    Envelope,
}

impl Display for GeometryToGeometry {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(&NonTopological::GeometryToGeometry(*self).to_string())
    }
}

impl ModularUDFTrait for GeometryToGeometry {
    const ARITY: usize = 1;
    type DowncastArgs = GeometryFamilyArray;
    type Args<'a> = Option<DFResult<(Geometry, &'a str)>>;
    type Return<'b> = Option<DFResult<(Geometry, &'b str)>>;

    fn get_closure<'c>(&self) -> impl Fn(Self::Args<'c>) -> Self::Return<'c> {
        |args| match args {
            Some(Ok((g, crs))) => match self {
                Self::Boundary => g
                    .exterior_coords_iter()
                    .collect::<LineString<f64>>()
                    .try_to_geometry()
                    .map(|g| Ok((g, crs))),
                Self::BoundingCircle => welzl(g.coords_iter().collect())
                    .try_to_geometry()
                    .map(|g| Ok((g, crs))),
                Self::Centroid => g
                    .centroid()
                    .and_then(|p| p.try_to_geometry())
                    .map(|g| Ok((g, crs))),
                Self::ConvexHull => match g {
                    Geometry::Polygon(g) => ConvexHull::convex_hull(&g),
                    Geometry::MultiPoint(g) => ConvexHull::convex_hull(&g),
                    Geometry::MultiLineString(g) => ConvexHull::convex_hull(&g),
                    Geometry::MultiPolygon(g) => ConvexHull::convex_hull(&g),
                    Geometry::Rect(g) => ConvexHull::convex_hull(&g.to_polygon()),
                    Geometry::Triangle(g) => ConvexHull::convex_hull(&g.to_polygon()),
                    _ => None?,
                }
                .try_to_geometry()
                .map(|g| Ok((g, crs))),
                Self::ConcaveHull => match g {
                    Geometry::Polygon(g) => ConcaveHull::concave_hull(&g),
                    Geometry::MultiPoint(g) => ConcaveHull::concave_hull(&g),
                    Geometry::MultiLineString(g) => ConcaveHull::concave_hull(&g),
                    Geometry::MultiPolygon(g) => ConcaveHull::concave_hull(&g),
                    Geometry::Rect(g) => ConcaveHull::concave_hull(&g.to_polygon()),
                    Geometry::Triangle(g) => ConcaveHull::concave_hull(&g.to_polygon()),
                    _ => None?,
                }
                .try_to_geometry()
                .map(|g| Ok((g, crs))),
                Self::Envelope => g
                    .bounding_rect()
                    .and_then(|g| g.try_to_geometry())
                    .map(|g| Ok((g, crs))),
            },
            Some(Err(err)) => Some(Err(err)),
            _ => None,
        }
    }

    fn get_downcast_args(
        downcasts: Vec<DowncastTypedFamilyArray>,
    ) -> Option<Self::DowncastArgs> {
        get_downcast_to_geo_family_arr(downcasts)
    }

    fn make_args(
        downcast_args: &Self::DowncastArgs,
    ) -> impl Iterator<Item = Self::Args<'_>> {
        make_unary_wm_geometry_args_with_crs(downcast_args)
    }

    fn results_to_tf<'d>(
        results: impl Iterator<Item = Self::Return<'d>>,
        tf_encoding: &TypedFamilyEncodingRef,
    ) -> AResult<TypedFamilyArray> {
        wm_results_to_geo_family_arr(results, tf_encoding)
    }
}
