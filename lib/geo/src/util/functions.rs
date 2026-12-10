//! Various utility functions for working with geometries in RDF Fusion, GeoArrow, and GeoRust.

use algorithm::sweep::Intersections;
use datafusion::arrow::buffer::ScalarBuffer;
use geo::line_measures::LengthMeasurable;
use geo::{
    Area, ChamberlainDuquetteArea, CoordsIter, Euclidean, Geodesic, GeodesicArea,
    Geometry, GeometryCollection, Haversine, Length, Line, LineString, LinesIter,
    MultiLineString, Point, algorithm,
};
use geo_traits::to_geo::{
    ToGeoGeometry, ToGeoLine, ToGeoLineString, ToGeoMultiLineString, ToGeoMultiPolygon,
    ToGeoPoint, ToGeoPolygon, ToGeoRect, ToGeoTriangle,
};
use geo_traits::{
    GeometryCollectionTrait, GeometryTrait, LineStringTrait, MultiLineStringTrait,
    MultiPointTrait, MultiPolygonTrait, PointTrait, PolygonTrait, RectTrait,
};
use geoarrow::array::{
    GeoArrowArrayAccessor, Geometry as ArrowGeometry, GeometryBuilder,
    SeparatedCoordBufferBuilder,
};
use geoarrow::datatypes::GeometryType;
use itertools::{Itertools, izip};
use rdf_fusion_common::{AResult, DFResult};
use rdf_fusion_encoding::typed_family::{
    DowncastTypedFamilyArray, FamilyArray, TypedFamily, TypedFamilyArray,
    TypedFamilyEncodingRef,
};
use std::iter::{FromIterator, once};
use std::ops::Index;
use std::sync::Arc;

use crate::constants::math::POINT_EQUALITY_THRESHOLD;
use crate::encoding::{GeometryFamily, GeometryFamilyArray};
use crate::util::projections::{Model, from_wm, project_to_common, to_wm};

/// Converts a geometry to a [`geo::Geometry`] that keeps its point set. `geo` has no empty points,
/// so they are left out: an empty point becomes an empty geometry collection (also as a member of
/// a collection), and the empty points of multi points are dropped. Unlike
/// [`ToGeoGeometry::try_to_geometry`], this never fails, so geometries with empty points can be
/// related to others and tested for emptiness.
pub fn to_relatable_geometry(geometry: &impl GeometryTrait<T = f64>) -> Geometry {
    use geo_traits::GeometryType;

    match geometry.as_type() {
        GeometryType::Point(point) => match point.try_to_point() {
            Some(point) => Geometry::Point(point),
            None => Geometry::GeometryCollection(GeometryCollection::empty()),
        },
        GeometryType::LineString(line_string) => {
            Geometry::LineString(line_string.to_line_string())
        }
        GeometryType::Polygon(polygon) => Geometry::Polygon(polygon.to_polygon()),
        GeometryType::MultiPoint(multi_point) => Geometry::MultiPoint(
            multi_point
                .points()
                .filter_map(|point| point.try_to_point())
                .collect(),
        ),
        GeometryType::MultiLineString(multi_line_string) => {
            Geometry::MultiLineString(multi_line_string.to_multi_line_string())
        }
        GeometryType::MultiPolygon(multi_polygon) => {
            Geometry::MultiPolygon(multi_polygon.to_multi_polygon())
        }
        GeometryType::GeometryCollection(collection) => Geometry::GeometryCollection(
            collection
                .geometries()
                .map(|member| to_relatable_geometry(&member))
                .collect(),
        ),
        GeometryType::Rect(rect) => Geometry::Rect(rect.to_rect()),
        GeometryType::Triangle(triangle) => Geometry::Triangle(triangle.to_triangle()),
        GeometryType::Line(line) => Geometry::Line(line.to_line()),
    }
}

/// Turns a [Vec] of [DowncastTypedFamilyArray]s into a [GeometryFamilyArray], assuming its first
/// element is a [DowncastTypedFamilyArray::Extension] with the ID [GeometryFamily::FAMILY_ID].
pub fn get_downcast_to_geo_family_arr(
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
pub fn get_downcast_to_binary_geo_family_arr(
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
/// Collect the geometries from the given [GeometryFamilyArray]
/// into an [Iterator] yielding [geoarrow::array::Geometries](ArrowGeometry),
/// or [None] if a geometry is invalid.
pub fn make_unary_arrow_geometry_args(
    downcast_arg: &GeometryFamilyArray,
) -> impl Iterator<Item = Option<ArrowGeometry<'_>>> {
    downcast_arg.geometries().iter().map(|x| match x {
        Some(Ok(x)) => Some(x),
        _ => None,
    })
}

/// Collect the geometries from the given [GeometryFamilyArray]
/// into an [Iterator] yielding pairs of [geoarrow::array::Geometries](ArrowGeometry) and their CRSs,
/// or [None] if any geometry in a pair is empty or invalid.
pub fn make_unary_arrow_geometry_args_with_crs(
    downcast_arg: &GeometryFamilyArray,
) -> impl Iterator<Item = Option<(ArrowGeometry<'_>, &str)>> {
    downcast_arg
        .geometries()
        .iter()
        .zip(downcast_arg.crs_iter())
        .map(|p| match p {
            (Some(Ok(x)), crs) => Some((x, crs)),
            _ => None,
        })
}

/// Collect the geometries from the given [GeometryFamilyArray]
/// into an [Iterator] yielding [geo::Geometries](geo::Geometry) projected to a common CRS, and the [Model] for said CRS,
/// or [None] if a geometry is empty or invalid.
pub fn make_unary_geometry_model_args(
    downcast_arg: &GeometryFamilyArray,
) -> impl Iterator<Item = Option<DFResult<(Geometry, Model)>>> {
    downcast_arg
        .geometries()
        .iter()
        .zip(downcast_arg.crs_iter())
        .map(|p| match p {
            (Some(Ok(x)), crs) => x.try_to_geometry().map(|g| project_to_common(g, crs)),
            _ => None,
        })
}

/// Collect the geometries from the given [GeometryFamilyArray]
/// into an [Iterator] yielding pairs of [geo::Geometries](geo::Geometry) projected to [EPSG:3857](to_wm) and their original CRS,
/// or [None] if a geometry is empty or invalid.
pub fn make_unary_wm_geometry_args_with_crs(
    downcast_arg: &GeometryFamilyArray,
) -> impl Iterator<Item = Option<DFResult<(Geometry, &str)>>> {
    downcast_arg
        .geometries()
        .iter()
        .zip(downcast_arg.crs_iter())
        .map(|p| match p {
            (Some(Ok(x)), crs) => x.try_to_geometry().map(|g| Ok((to_wm(g, crs)?, crs))),
            _ => None,
        })
}

/// Collect pairs of geometries from the given [GeometryFamilyArrays](GeometryFamilyArray)
/// into an [Iterator] yielding pairs of [geo::Geometries](geo::Geometry) projected to [EPSG:3857](to_wm),
/// or [None] if any geometry in a pair is empty or invalid.
pub fn make_binary_wm_geometry_args(
    downcast_args: &(GeometryFamilyArray, GeometryFamilyArray),
) -> impl Iterator<Item = Option<DFResult<(Geometry, Geometry)>>> {
    let (lhs, rhs) = downcast_args;
    izip!(
        lhs.geometries().iter(),
        lhs.crs_iter(),
        rhs.geometries().iter(),
        rhs.crs_iter()
    )
    .map(|t| match t {
        (Some(Ok(x)), crs_x, Some(Ok(y)), crs_y) => x.try_to_geometry().and_then(|x| {
            y.try_to_geometry()
                .map(|y| Ok((to_wm(x, crs_x)?, to_wm(y, crs_y)?)))
        }),
        _ => None,
    })
}

/// Collect pairs of geometries from the given [GeometryFamilyArrays](GeometryFamilyArray)
/// into an [Iterator] yielding triples of [geo::Geometries](geo::Geometry) projected to [EPSG:3857](to_wm) and the original CRS of the first [geo::Geometry],
/// returning [None] if any geometries are empty or invalid.
pub fn make_binary_wm_geometry_args_with_crs(
    downcast_args: &(GeometryFamilyArray, GeometryFamilyArray),
) -> impl Iterator<Item = Option<DFResult<(Geometry, Geometry, &str)>>> {
    let (lhs, rhs) = downcast_args;
    izip!(
        lhs.geometries().iter(),
        lhs.crs_iter(),
        rhs.geometries().iter(),
        rhs.crs_iter(),
    )
    .map(|t| match t {
        (Some(Ok(x)), crs_x, Some(Ok(y)), crs_y) => x.try_to_geometry().and_then(|x| {
            y.try_to_geometry()
                .map(|y| Ok((to_wm(x, crs_x)?, to_wm(y, crs_y)?, crs_x)))
        }),
        _ => None,
    })
}

/// Turn a [Vec] of [Optional](Option) [Geometries](Geometry) projected to [EPSG:3857](to_wm) and their [CRSs](str)
/// into a [GeometryFamilyArray] using the given [TypedFamilyEncodingRef].
pub fn results_to_geo_family_arr(
    results: Vec<Option<(Geometry, &str)>>,
    tf_encoding: &TypedFamilyEncodingRef,
) -> AResult<TypedFamilyArray> {
    let (geoms, crss): (Vec<_>, Vec<_>) = results.into_iter().map(|p| p.unzip()).unzip();
    let builder = GeometryBuilder::from_nullable_geometries(
        geoms.as_slice(),
        GeometryType::new(Default::default()),
    )?;
    tf_encoding.create_array_from_family(GeometryFamilyArray::from((
        builder.finish(),
        crss.into(),
    )))
}

/// Given an [IntoIterator] of [Optional](Option) [DFResults](DFResult) collect its items into a [FromIterator] of [Options](Option)
/// or return a [DataFusionError](datafusion::error::DataFusionError) if any of the results are [Err].
///
/// For an example of use, see the implementation of [wm_results_to_geo_family_arr].
pub fn transpose_results<T, U, V>(results: U) -> DFResult<V>
where
    U: IntoIterator<Item = Option<DFResult<T>>>,
    V: FromIterator<Option<T>>,
{
    results
        .into_iter()
        .map(|opt_res: Option<DFResult<T>>| opt_res.transpose())
        .collect()
}

/// Turn an [Iterator] of [Optional](Option) [DFResults](DFResult) with [Geometries](Geometry) projected to [EPSG:3857](to_wm) and their [CRSs](str)
/// into a [GeometryFamilyArray] using the given [TypedFamilyEncodingRef].
pub fn wm_results_to_geo_family_arr<'a>(
    results: impl Iterator<Item = Option<DFResult<(Geometry, &'a str)>>>,
    tf_encoding: &TypedFamilyEncodingRef,
) -> AResult<TypedFamilyArray> {
    results_to_geo_family_arr(transpose_results(results_from_wm(results))?, tf_encoding)
}

/// Given an [Iterator] of [Optional](Option) [DFResults](DFResult) with [Geometries](Geometry) projected to [EPSG:3857](to_wm) and their [CRSs](str),
/// [project](from_wm) all the [Geometries](Geometry) to their [CRS](str).
pub fn results_from_wm<'a>(
    results: impl Iterator<Item = Option<DFResult<(Geometry, &'a str)>>>,
) -> impl Iterator<Item = Option<DFResult<(Geometry, &'a str)>>> {
    results.map(|opt_res_p| {
        opt_res_p.map(|res_p| res_p.and_then(|(g, crs)| Ok((from_wm(g, crs)?, crs))))
    })
}

/// Return the number of dimensions of the given [Geometry], that is, whether the geometry represents a point (0), a line (1) or an area (2).
///
/// When passed a [GeometryCollection](Geometry::GeometryCollection),
/// will return the highest dimension of any contained geometries, or [None] if the collection is empty.
pub fn dimensions(g: &Geometry) -> Option<i32> {
    use Geometry as G;
    match g {
        G::Point(_) | G::MultiPoint(_) => Some(0),
        G::Line(_) | G::LineString(_) | G::MultiLineString(_) => Some(1),
        G::Polygon(_) | G::MultiPolygon(_) | G::Rect(_) | G::Triangle(_) => Some(2),
        G::GeometryCollection(g) => g.iter().filter_map(dimensions).reduce(i32::max),
    }
}

/// Returns the area of a given geometry, respecting its model of the Earth.
pub fn area(g: &Geometry, m: Model) -> f64 {
    match m {
        Model::Plane => g.unsigned_area(),
        Model::Sphere => g.chamberlain_duquette_unsigned_area(),
        Model::Ellipsoid => g.geodesic_area_unsigned(),
    }
}

/// Returns the length of a measurable geometry, respecting its model of the Earth.
pub fn length(g: &impl LengthMeasurable<f64>, m: Model) -> f64 {
    match m {
        Model::Plane => Euclidean.length(g),
        Model::Sphere => Haversine.length(g),
        Model::Ellipsoid => Geodesic.length(g),
    }
}

/// Returns the perimeter of a given geometry, respecting its model of the Earth..
/// Geometries that have no area (e.g. lines) will have their perimeter equal their length.
/// Geometries that have no area or length (e.g. points) will have a perimeter of zero.
pub fn perimeter(g: &Geometry, m: Model) -> f64 {
    use Geometry as G;
    match g {
        G::Line(g) => length(g, m),
        G::LineString(g) => length(g, m),
        G::MultiLineString(g) => length(g, m),
        G::Point(_) | G::MultiPoint(_) => 0.0,
        G::Polygon(g) => length(g.exterior(), m),
        G::MultiPolygon(g) => g.polygons().map(|g| length(g.exterior(), m)).sum(),
        G::GeometryCollection(g) => g.geometries().map(|g| perimeter(g, m)).sum(),
        G::Rect(g) => perimeter(&G::Polygon(g.to_polygon()), m),
        G::Triangle(g) => perimeter(&G::Polygon(g.to_polygon()), m),
    }
}

/// Add all coordinates in the given [ArrowGeometry] to the supplied [SeparatedCoordBufferBuilder].
pub fn push_coords(g: ArrowGeometry, builder: &mut SeparatedCoordBufferBuilder) {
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
pub fn get_raw<const BUFFER_INDEX: usize>(g: ArrowGeometry) -> Option<ScalarBuffer<f64>> {
    let dims = g.dim();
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
/// Always false for [Geometry::Point], [Geometry::Line].
pub fn self_intersects(g: &Geometry) -> bool {
    match g {
        Geometry::Point(_) | Geometry::Line(_) => false,
        Geometry::MultiPoint(g) => {
            (0..g.len()).any(|i| ((i + 1)..g.len()).any(|j| g.index(i) == g.index(j)))
        }
        Geometry::Rect(g) => g.height() == 0. || g.width() == 0.,
        Geometry::Triangle(g) => g.v1() == g.v2() || g.v1() == g.v3() || g.v2() == g.v3(),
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
pub fn has_interiors(g: &Geometry) -> bool {
    match g {
        Geometry::Polygon(g) => g.num_interiors() > 0,
        Geometry::MultiPolygon(g) => g.polygons().any(|g| g.num_interiors() > 0),
        Geometry::GeometryCollection(g) => g.iter().any(has_interiors),
        _ => false,
    }
}

fn get_end_points(ls: &LineString) -> Option<impl Iterator<Item = Point>> {
    if ls.is_closed() {
        None
    } else {
        let mut points = ls.points();
        Some(
            [
                points.next().expect("Open LineString should not be empty"),
                points
                    .next_back()
                    .expect("Open LineString should have at least two points"),
            ]
            .into_iter(),
        )
    }
}

// Rust won't let me compare f64s so now we're doing it like this. >:(
fn approx_eq(a: &Point, b: &Point) -> bool {
    f64::abs(a.x() - b.x()) + f64::abs(a.y() - b.y()) < POINT_EQUALITY_THRESHOLD
}

/// Returns the boundary of a given [Geometry] as either a [Geometry::LineString] or a [Geometry::MultiLineString].
/// Based on the definitions for boundaries given in this resource:
///
/// https://github.com/opengeospatial/geosemantics-semantic-resources/blob/main/resources/geosparql-swg/geosparql-1.1/ontologies/sf_geometries.ttl
pub fn boundary(g: Geometry) -> Geometry {
    match g {
        Geometry::Point(_)
        | Geometry::MultiPoint(_)
        | Geometry::GeometryCollection(_) => LineString::empty().into(),
        Geometry::Line(l) => if l.start == l.end {
            LineString::empty()
        } else {
            LineString::from(l)
        }
        .into(),
        Geometry::LineString(ls) => get_end_points(&ls)
            .map_or_else(|| LineString::empty(), LineString::from_iter)
            .into(),
        Geometry::Polygon(p) => MultiLineString::from_iter(
            once(p.exterior())
                .chain(PolygonTrait::interiors(&p))
                .cloned(),
        )
        .into(),
        Geometry::MultiLineString(mls) => {
            // The MultiLineString's boundary consists of all the points that appear an odd number of times
            // in the boundaries of its LineStrings.
            // This definition is not particularly compatible with Rust. Excuse the mess.
            let points = mls
                .line_strings()
                .filter_map(|ls| get_end_points(ls))
                .flatten()
                .collect_vec();
            let mut odd_times_points = Vec::new();
            for a in points.iter() {
                let mut count = 0;
                for b in points.iter() {
                    if approx_eq(&a, &b) {
                        count += 1
                    }
                    if count > 2 {
                        odd_times_points.push(a);
                    }
                }
            }
            let mut deduped_points = Vec::new();
            for a in odd_times_points.into_iter() {
                if !deduped_points.iter().any(|b| approx_eq(&a, b)) {
                    deduped_points.push(*a)
                }
            }
            LineString::from_iter(deduped_points.into_iter()).into()
        }
        Geometry::MultiPolygon(mp) => {
            let lines = mp.lines_iter().collect_vec();
            let mut deduped_lines = Vec::new();
            for a in lines {
                if !deduped_lines.iter().any(|b: &Line| {
                    a.coords_iter()
                        .any(|a| b.coords_iter().any(|b| approx_eq(&a.into(), &b.into())))
                }) {
                    deduped_lines.push(a)
                }
            }
            MultiLineString::from_iter(deduped_lines.into_iter()).into()
        }
        Geometry::Rect(r) => boundary(r.to_polygon().into()),
        Geometry::Triangle(t) => boundary(t.to_polygon().into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use geo::Point;

    #[test]
    fn converts_empty_points_to_empty_geometries() {
        let empty = Geometry::GeometryCollection(GeometryCollection::empty());
        let wkt = |value: &str| crate::encoding::parse_wkt(value).unwrap();
        assert_eq!(to_relatable_geometry(&wkt("POINT EMPTY")), empty);
        assert_eq!(
            to_relatable_geometry(&wkt("MULTIPOINT ((1 2), EMPTY)")),
            Geometry::MultiPoint(vec![Point::new(1.0, 2.0)].into())
        );
        assert_eq!(
            to_relatable_geometry(&wkt("GEOMETRYCOLLECTION (POINT EMPTY, POINT (1 2))")),
            Geometry::GeometryCollection(GeometryCollection(vec![
                empty,
                Geometry::Point(Point::new(1.0, 2.0)),
            ]))
        );
    }
}
