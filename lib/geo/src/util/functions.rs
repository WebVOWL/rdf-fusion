//! Various utility functions for working with geometries in RDF Fusion, GeoArrow, and GeoRust.

use crate::constants::math::POINT_EQUALITY_THRESHOLD;
use crate::util::projections::Model;
use algorithm::sweep::Intersections;
use datafusion::arrow::buffer::ScalarBuffer;
use geo::line_measures::LengthMeasurable;
use geo::{
    Area, ChamberlainDuquetteArea, Euclidean, Geodesic, GeodesicArea, Geometry,
    GeometryCollection, Haversine, Length, LineString, LinesIter, MultiLineString,
    MultiPoint, Point, Polygon, algorithm,
};
use geo_traits::to_geo::{
    ToGeoLine, ToGeoLineString, ToGeoMultiLineString, ToGeoMultiPolygon, ToGeoPoint,
    ToGeoPolygon, ToGeoRect, ToGeoTriangle,
};
use geo_traits::{
    GeometryCollectionTrait, GeometryTrait, LineStringTrait, MultiLineStringTrait,
    MultiPointTrait, MultiPolygonTrait, PointTrait, PolygonTrait, RectTrait,
};
use geoarrow::array::{Geometry as ArrowGeometry, SeparatedCoordBufferBuilder};
use std::iter::{FromIterator, once};
use std::ops::Index;

/// Converts a geometry to a [`geo::Geometry`] that keeps its point set. `geo` has no empty points,
/// so they are left out: an empty point becomes an empty geometry collection (also as a member of
/// a collection), and the empty points of multi points are dropped. Unlike
/// [`ToGeoGeometry::try_to_geometry`], this never fails, so geometries with empty points can be
/// related to others and tested for emptiness.
///
/// [`ToGeoGeometry::try_to_geometry`]: geo_traits::to_geo::ToGeoGeometry::try_to_geometry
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

/// Return the number of dimensions of the given geometry, that is, whether the geometry represents a point (0), a line (1) or an area (2).
///
/// When passed a geometry collection,
/// will return the highest dimension of any contained geometries, or [None] if the collection is empty.
///
/// Empty geometries have the dimension of their type, e.g., 0 for `POINT EMPTY`.
pub fn dimensions(g: &impl GeometryTrait<T = f64>) -> Option<i64> {
    use geo_traits::GeometryType as G;
    match g.as_type() {
        G::Point(_) | G::MultiPoint(_) => Some(0),
        G::Line(_) | G::LineString(_) | G::MultiLineString(_) => Some(1),
        G::Polygon(_) | G::MultiPolygon(_) | G::Rect(_) | G::Triangle(_) => Some(2),
        G::GeometryCollection(g) => g.geometries().filter_map(|g| dimensions(&g)).max(),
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

fn end_points(ls: &LineString) -> Option<impl Iterator<Item = Point>> {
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

fn polygon_rings(p: &Polygon) -> impl Iterator<Item = &LineString> {
    once(p.exterior()).chain(PolygonTrait::interiors(p))
}

/// Returns the boundary of a given [Geometry] as either a [Geometry::MultiPoint] or a [Geometry::MultiLineString].
/// Based on the definitions for boundaries given in this resource:
///
/// <https://github.com/opengeospatial/geosemantics-semantic-resources/blob/main/resources/geosparql-swg/geosparql-1.1/ontologies/sf_geometries.ttl>
pub fn boundary(g: Geometry) -> Geometry {
    match g {
        // The boundary of a Point or MultiPoint is empty. The boundary of a GeometryCollection is not defined.
        Geometry::Point(_)
        | Geometry::MultiPoint(_)
        | Geometry::GeometryCollection(_) => MultiPoint::empty().into(),
        // The boundary of a Line or LineString is their endpoints if the endpoints are not the same.
        Geometry::Line(l) => if l.start == l.end {
            MultiPoint::empty()
        } else {
            MultiPoint::from_iter([l.start, l.end])
        }
        .into(),
        Geometry::LineString(ls) => end_points(&ls)
            .map_or_else(MultiPoint::empty, MultiPoint::from_iter)
            .into(),
        // The boundary of a Polygon is the set of rings that make up its exterior and interiors.
        Geometry::Polygon(p) => {
            if p.num_interior_rings() > 0 {
                MultiLineString::from_iter(polygon_rings(&p).cloned()).into()
            } else {
                p.exterior().clone().into()
            }
        }
        // The boundary of a MultiLineString consists of all the points that appear an odd number of times
        // in the boundaries of its elements.
        Geometry::MultiLineString(mls) => {
            // If a Point is not present in the boundary, add it.
            // If a Point is present in the boundary and we find something equal to it, remove it.
            let mut boundary = Vec::with_capacity(mls.num_line_strings() * 2);
            mls.line_strings()
                .filter_map(|ls| end_points(ls))
                .flatten()
                .for_each(|p0| {
                    if let Some(i) = boundary.iter().position(|p| approx_eq(&p0, p)) {
                        boundary.swap_remove(i);
                    } else {
                        boundary.push(p0);
                    }
                });
            boundary.shrink_to_fit();
            MultiPoint::from(boundary).into()
        }
        // The boundary of a MultiPolygon is the union of the sets of rings of its elements.
        Geometry::MultiPolygon(mp) => {
            MultiLineString::from_iter(mp.polygons().flat_map(polygon_rings).cloned())
                .into()
        }
        // Rectangles and Triangles can be treated as Polygons.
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
