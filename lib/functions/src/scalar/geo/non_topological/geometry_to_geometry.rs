use geo::{
    BoundingRect, Centroid, ConcaveHull, ConvexHull, CoordsIter, Geometry, LineString,
};
use geo_traits::to_geo::ToGeoGeometry;
use rdf_fusion_common::AResult;
use rdf_fusion_encoding::typed_family::{
    DowncastTypedFamilyArray, GeometryFamilyArray, TypedFamilyArray,
    TypedFamilyEncodingRef,
};

use crate::{
    aggregates::welzl,
    scalar::{
        extension_helpers::modular::ModularUDFTrait,
        geo::non_topological::{
            get_downcast_to_geo_family_arr, make_unary_geometry_args,
            non_topological::NonTopological, results_to_geo_family_arr,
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
    type Args<'a> = Option<Geometry>;
    type Return = Option<Geometry>;

    fn get_closure(&self) -> impl Fn(Self::Args<'_>) -> Self::Return + '_ {
        |args| {
            args.and_then(match self {
                Self::Boundary => |g: Geometry| {
                    g.exterior_coords_iter()
                        .collect::<LineString<f64>>()
                        .try_to_geometry()
                },
                Self::BoundingCircle => {
                    |g: Geometry| welzl(g.coords_iter().collect()).try_to_geometry()
                }
                Self::Centroid => {
                    |g: Geometry| g.centroid().and_then(|p| p.try_to_geometry())
                }
                Self::ConvexHull => |g: Geometry| {
                    match g {
                        Geometry::Polygon(g) => ConvexHull::convex_hull(&g),
                        Geometry::MultiPoint(g) => ConvexHull::convex_hull(&g),
                        Geometry::MultiLineString(g) => ConvexHull::convex_hull(&g),
                        Geometry::MultiPolygon(g) => ConvexHull::convex_hull(&g),
                        Geometry::Rect(g) => ConvexHull::convex_hull(&g.to_polygon()),
                        Geometry::Triangle(g) => ConvexHull::convex_hull(&g.to_polygon()),
                        _ => None?,
                    }
                    .try_to_geometry()
                },
                Self::ConcaveHull => |g: Geometry| {
                    match g {
                        Geometry::Polygon(g) => ConcaveHull::concave_hull(&g),
                        Geometry::MultiPoint(g) => ConcaveHull::concave_hull(&g),
                        Geometry::MultiLineString(g) => ConcaveHull::concave_hull(&g),
                        Geometry::MultiPolygon(g) => ConcaveHull::concave_hull(&g),
                        Geometry::Rect(g) => ConcaveHull::concave_hull(&g.to_polygon()),
                        Geometry::Triangle(g) => {
                            ConcaveHull::concave_hull(&g.to_polygon())
                        }
                        _ => None?,
                    }
                    .try_to_geometry()
                },
                Self::Envelope => {
                    |g: Geometry| g.bounding_rect().and_then(|g| g.try_to_geometry())
                }
            })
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
        make_unary_geometry_args(downcast_args)
    }

    fn results_to_tf(
        results: Vec<Self::Return>,
        tf_encoding: &TypedFamilyEncodingRef,
    ) -> AResult<TypedFamilyArray> {
        results_to_geo_family_arr(results, tf_encoding)
    }
}
