use algorithm::sweep::Intersections;
use datafusion::arrow::buffer::ScalarBuffer;
use geo::{Euclidean, Geometry, Length, LinesIter, algorithm};
use geo_traits::to_geo::ToGeoGeometry;
use geo_traits::{
    Dimensions, GeometryCollectionTrait, LineStringTrait, MultiLineStringTrait,
    MultiPointTrait, MultiPolygonTrait, PointTrait, PolygonTrait, RectTrait,
};
use geoarrow::array::{
    GeoArrowArrayAccessor, Geometry as ArrowGeometry, GeometryBuilder,
    SeparatedCoordBufferBuilder,
};
use geoarrow::datatypes::GeometryType;
use itertools::izip;
use rdf_fusion_common::{AResult, DFResult};
use rdf_fusion_encoding::typed_family::{
    DowncastTypedFamilyArray, FamilyArray, GeometryFamily, GeometryFamilyArray,
    TypedFamily, TypedFamilyArray, TypedFamilyEncodingRef,
};
use std::iter::FromIterator;
use std::sync::Arc;

use crate::scalar::geo::projections::to_wm;

pub mod buffer;
pub mod distance;
pub mod geometries_to_geometry;
pub mod geometry_to_boolean;
pub mod geometry_to_geometry;
pub mod geometry_to_iri;
pub mod geometry_to_numeric;
pub mod non_topological;
pub mod nth;
pub mod transform;

/// Turns a [Vec] of [DowncastTypedFamilyArray]s into a [GeometryFamilyArray], assuming its first
/// element is a [DowncastTypedFamilyArray::Extension] with the ID [GeometryFamily::FAMILY_ID].
fn get_downcast_to_geo_family_arr(
    downcasts: Vec<DowncastTypedFamilyArray>,
) -> Option<GeometryFamilyArray> {
    match downcasts[0] {
        DowncastTypedFamilyArray::Extension(GeometryFamily::FAMILY_ID, ref arg_array) => {
            Some(GeometryFamilyArray::from_array_unchecked(Arc::clone(
                arg_array,
            )))
        }
        _ => None,
    }
}
/// Turns a [Vec] of [DowncastTypedFamilyArray]s into a pair of [GeometryFamilyArray]s, assuming its first and second
/// elements are [DowncastTypedFamilyArray::Extension]s with the ID [GeometryFamily::FAMILY_ID].
fn get_downcast_to_binary_geo_family_arr(
    downcasts: Vec<DowncastTypedFamilyArray>,
) -> Option<(GeometryFamilyArray, GeometryFamilyArray)> {
    match (&downcasts[0], &downcasts[1]) {
        (
            DowncastTypedFamilyArray::Extension(GeometryFamily::FAMILY_ID, lhs_array),
            DowncastTypedFamilyArray::Extension(GeometryFamily::FAMILY_ID, rhs_array),
        ) => Some((
            GeometryFamilyArray::from_array_unchecked(Arc::clone(lhs_array)),
            GeometryFamilyArray::from_array_unchecked(Arc::clone(rhs_array)),
        )),
        _ => None,
    }
}
/// Collect the geometries from the given [GeometryFamilyArray] into an [Iterator] of [geoarrow::array::Geometry], returning [None] if any geometries are invalid.
fn make_unary_arrow_geometry_args(
    downcast_arg: &GeometryFamilyArray,
) -> impl Iterator<Item = Option<ArrowGeometry<'_>>> {
    downcast_arg.geometries().iter().map(|x| match x {
        Some(Ok(x)) => Some(x),
        _ => None,
    })
}

/// Collect the geometries from the given [GeometryFamilyArray] into an [Iterator] of [geoarrow::array::Geometry] and CRS-pairs, returning [None] if any geometries are invalid.
fn make_unary_arrow_geometry_args_with_crs(
    downcast_arg: &GeometryFamilyArray,
) -> impl Iterator<Item = Option<(ArrowGeometry<'_>, &str)>> {
    downcast_arg
        .geometries()
        .iter()
        .zip(downcast_arg.crs_array().iter())
        .map(|p| match p {
            (Some(Ok(x)), Some(crs)) => Some((x, crs)),
            _ => None,
        })
}

/// Collect the geometries from the given [GeometryFamilyArray] into an [Iterator] of [geo::Geometry], returning [None] if any geometries are empty or invalid.
fn make_unary_geometry_args(
    downcast_arg: &GeometryFamilyArray,
) -> impl Iterator<Item = Option<Geometry>> {
    downcast_arg.geometries().iter().map(|x| match x {
        Some(Ok(x)) => x.try_to_geometry(),
        _ => None,
    })
}

/// Collect the geometries from the given [GeometryFamilyArray] into an [Iterator] of pairs of [geo::Geometries](geo::Geometry) projected to [EPSG:3857](to_wm) and their original CRS,
/// returning [None] if any geometries are empty or invalid.
fn make_unary_wm_geometry_args(
    downcast_arg: &GeometryFamilyArray,
) -> impl Iterator<Item = Option<DFResult<(Geometry, &str)>>> {
    downcast_arg
        .geometries()
        .iter()
        .zip(downcast_arg.crs_array().iter())
        .map(|p| match p {
            (Some(Ok(x)), Some(crs)) => {
                x.try_to_geometry().map(|g| Ok((to_wm(g, crs)?, crs)))
            }
            _ => None,
        })
}

/// Collect pairs of geometries from the given [GeometryFamilyArrays](GeometryFamilyArray) into an [Iterator] of [geo::Geometry]-pairs, returning [None] if any geometries are empty or invalid.
fn make_binary_geometry_args(
    downcast_args: &(GeometryFamilyArray, GeometryFamilyArray),
) -> impl Iterator<Item = Option<(Geometry, Geometry)>> {
    let (lhs, rhs) = downcast_args;
    lhs.geometries()
        .iter()
        .zip(rhs.geometries().iter())
        .map(|p| match p {
            (Some(Ok(x)), Some(Ok(y))) => x
                .try_to_geometry()
                .and_then(|x| y.try_to_geometry().map(|y| (x, y))),
            _ => None,
        })
}

/// Collect pairs of geometries from the given [GeometryFamilyArrays](GeometryFamilyArray) into an [Iterator] of [geo::Geometry]-pairs projected to [EPSG:3857](to_wm) and the original CRS of the first [geo::Geometry],
/// returning [None] if any geometries are empty or invalid.
fn make_binary_wm_geometry_args(
    downcast_args: &(GeometryFamilyArray, GeometryFamilyArray),
) -> impl Iterator<Item = Option<DFResult<(Geometry, Geometry, &str)>>> {
    let (lhs, rhs) = downcast_args;
    izip!(
        lhs.geometries().iter(),
        lhs.crs_array().iter(),
        rhs.geometries().iter(),
        rhs.crs_array().iter(),
    )
    .map(|t| match t {
        (Some(Ok(x)), Some(crs_x), Some(Ok(y)), Some(crs_y)) => {
            x.try_to_geometry().and_then(|x| {
                y.try_to_geometry()
                    .map(|y| Ok((to_wm(x, crs_x)?, to_wm(y, crs_y)?, crs_x)))
            })
        }
        _ => None,
    })
}

fn results_to_geo_family_arr(
    results: Vec<Option<Geometry>>,
    tf_encoding: &TypedFamilyEncodingRef,
) -> AResult<TypedFamilyArray> {
    let builder = GeometryBuilder::from_nullable_geometries(
        results.as_slice(),
        GeometryType::new(Default::default()), //TODO: Capture metadata!
    )?;
    tf_encoding.create_array_from_family(GeometryFamilyArray::from(builder.finish()))
}

fn df_results_to_geo_family_arr(
    results: Vec<Option<DFResult<Geometry>>>,
    tf_encoding: &TypedFamilyEncodingRef,
) -> AResult<TypedFamilyArray> {
    let builder = GeometryBuilder::from_nullable_geometries(
        results
            .into_iter()
            .map(|opt_res| opt_res.transpose())
            .collect::<DFResult<Vec<_>>>()?
            .as_slice(),
        GeometryType::new(Default::default()), //TODO: Capture metadata!
    )?;
    tf_encoding.create_array_from_family(GeometryFamilyArray::from(builder.finish()))
}

/// Return the number of dimensions of the given [Geometry], that is, whether the geometry represents a point (0), a line (1) or an area (2).
///
/// When passed a [GeometryCollection](Geometry::GeometryCollection),
/// will return the highest dimension of any contained geometries, or [None] if the collection is empty.
fn dimensions(g: &Geometry) -> Option<i32> {
    use Geometry as G;
    match g {
        G::Point(_) | G::MultiPoint(_) => Some(0),
        G::Line(_) | G::LineString(_) | G::MultiLineString(_) => Some(1),
        G::Polygon(_) | G::MultiPolygon(_) | G::Rect(_) | G::Triangle(_) => Some(2),
        G::GeometryCollection(g) => {
            g.iter().map(dimensions).fold(None, |a, b| match (a, b) {
                (Some(x), Some(y)) => Some(x.max(y)),
                (Some(_), _) => a,
                _ => b,
            })
        }
    }
}
/// Returns the perimeter of a given geometry.
/// Geometries that have no area (e.g. lines) will have their perimeter equal their length.
/// Geometries that have no area or length (e.g. points) will have a perimeter of zero.
fn perimeter(g: &Geometry) -> f64 {
    use Geometry as G;
    match g {
        G::Line(g) => Euclidean.length(g),
        G::LineString(g) => Euclidean.length(g),
        G::MultiLineString(g) => Euclidean.length(g),
        G::Point(_) | G::MultiPoint(_) => 0.0,
        G::Polygon(g) => Euclidean.length(g.exterior()),
        G::MultiPolygon(g) => g.polygons().map(|g| Euclidean.length(g.exterior())).sum(),
        G::GeometryCollection(g) => g.geometries().map(perimeter).sum(),
        G::Rect(g) => g.height() * 2.0 + g.width() * 2.0,
        G::Triangle(g) => Euclidean.length(g.to_polygon().exterior()),
    }
}
/// Add all coordinates in the given [ArrowGeometry] to the supplied [SeparatedCoordBufferBuilder].
fn push_coords(g: ArrowGeometry, builder: &mut SeparatedCoordBufferBuilder) {
    match g {
        ArrowGeometry::Point(g) => {
            if let Some(c) = g.coord() {
                builder.push_coord(&c);
            }
        }
        ArrowGeometry::LineString(g) => {
            builder.reserve(g.num_coords());
            g.coords().for_each(|c| builder.push_coord(&c));
        }
        ArrowGeometry::Polygon(g) => {
            if let Some(e) = g.exterior() {
                push_coords(ArrowGeometry::LineString(e), builder);
            }
            g.interiors()
                .for_each(|i| push_coords(ArrowGeometry::LineString(i), builder));
        }
        ArrowGeometry::MultiPoint(g) => g.points().for_each(|p| {
            builder.reserve(g.num_points());
            push_coords(ArrowGeometry::Point(p), builder)
        }),

        ArrowGeometry::MultiLineString(g) => g
            .line_strings()
            .for_each(|l| push_coords(ArrowGeometry::LineString(l), builder)),
        ArrowGeometry::MultiPolygon(g) => g
            .polygons()
            .for_each(|p| push_coords(ArrowGeometry::Polygon(p), builder)),
        ArrowGeometry::GeometryCollection(g) => {
            g.geometries().for_each(|g| push_coords(g, builder))
        }
        ArrowGeometry::Rect(g) => {
            builder.reserve(2);
            builder.push_coord(&g.max());
            builder.push_coord(&g.min());
        }
    };
}
/// Returns the [ScalarBuffer] holding the values of the coordinate dimension specified by `BUFFER_INDEX`.
/// If the buffer of the given [Geometry](ArrowGeometry) is not valid for the index, e.g. when using `BUFFER_INDEX = 3` for a 2D-geometry, returns [None].
fn get_raw<const BUFFER_INDEX: usize>(
    g: ArrowGeometry,
    dims: Dimensions,
) -> Option<ScalarBuffer<f64>> {
    if BUFFER_INDEX < dims.size()
        && let Ok(dim) = dims.try_into()
    {
        let mut builder = SeparatedCoordBufferBuilder::new(dim);
        push_coords(g, &mut builder);
        let buffer = builder.finish();
        Some(buffer.buffers()[BUFFER_INDEX].to_owned())
    } else {
        None
    }
}
/// Returns true iff the input [Geometry] intersects with itself.
///
/// Always false for [Geometry::Point], [Geometry::Line], [Geometry::MultiPoint], [Geometry::Rect], and [Geometry::Triangle].
fn self_intersects(g: &Geometry) -> bool {
    match g {
        Geometry::Point(_)
        | Geometry::Line(_)
        | Geometry::MultiPoint(_)
        | Geometry::Rect(_)
        | Geometry::Triangle(_) => false,
        Geometry::LineString(g) => Intersections::from_iter(g.lines()).any(|_| true),
        Geometry::Polygon(g) => Intersections::from_iter(g.lines_iter()).any(|_| true),
        Geometry::MultiLineString(g) => {
            Intersections::from_iter(g.lines_iter()).any(|_| true)
        }
        Geometry::MultiPolygon(g) => {
            Intersections::from_iter(g.lines_iter()).any(|_| true)
        }
        Geometry::GeometryCollection(g) => g.iter().any(self_intersects),
    }
}
/// Returns true iff the input [Geometry] has interior rings (also called "holes").
///
/// May return true only for [Geometry::Polygon], [Geometry::MultiPolygon], and [Geometry::GeometryCollection].
fn has_interiors(g: &Geometry) -> bool {
    match g {
        Geometry::Polygon(g) => g.num_interiors() > 0,
        Geometry::MultiPolygon(g) => g.polygons().any(|g| g.num_interiors() > 0),
        Geometry::GeometryCollection(g) => g.iter().any(has_interiors),
        _ => false,
    }
}
