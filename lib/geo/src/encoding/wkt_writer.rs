//! Writing of `geo:wktLiteral` values.
//!
//! The output matches the one of the `wkt` crate (e.g., `POINT Z(1 2 3)`), except that numbers are
//! written by [`write_number`] and that empty members of multi geometries are written as `EMPTY`.
//! The `wkt` crate writes them as `()`, which is not valid WKT, or panics.

use super::write_number;
use geo_traits::{
    CoordTrait, Dimensions, GeometryCollectionTrait, GeometryTrait, GeometryType,
    LineStringTrait, MultiLineStringTrait, MultiPointTrait, MultiPolygonTrait,
    PointTrait, PolygonTrait,
};
use std::fmt::{self, Write};

/// Writes the geometry as WKT without a coordinate reference system, i.e., in CRS84.
///
/// Fails for non-finite coordinates, which WKT cannot represent.
pub(super) fn write_wkt(
    out: &mut impl Write,
    geometry: &impl GeometryTrait<T = f64>,
) -> fmt::Result {
    match geometry.as_type() {
        GeometryType::Point(point) => {
            write_tag(out, "POINT", point.dim(), point.coord().is_none())?;
            write_point_text(out, point)
        }
        GeometryType::LineString(line_string) => {
            let is_empty = line_string.num_coords() == 0;
            write_tag(out, "LINESTRING", line_string.dim(), is_empty)?;
            write_coords_text(out, line_string)
        }
        GeometryType::Polygon(polygon) => {
            write_tag(out, "POLYGON", polygon.dim(), is_empty_polygon(polygon))?;
            write_polygon_text(out, polygon)
        }
        GeometryType::MultiPoint(multi_point) => {
            let is_empty = multi_point.num_points() == 0;
            write_tag(out, "MULTIPOINT", multi_point.dim(), is_empty)?;
            write_list(out, multi_point.points(), write_point_text)
        }
        GeometryType::MultiLineString(multi_line_string) => {
            let is_empty = multi_line_string.num_line_strings() == 0;
            write_tag(out, "MULTILINESTRING", multi_line_string.dim(), is_empty)?;
            write_list(out, multi_line_string.line_strings(), write_coords_text)
        }
        GeometryType::MultiPolygon(multi_polygon) => {
            let is_empty = multi_polygon.num_polygons() == 0;
            write_tag(out, "MULTIPOLYGON", multi_polygon.dim(), is_empty)?;
            write_list(out, multi_polygon.polygons(), write_polygon_text)
        }
        GeometryType::GeometryCollection(collection) => {
            let is_empty = collection.num_geometries() == 0;
            write_tag(out, "GEOMETRYCOLLECTION", collection.dim(), is_empty)?;
            write_list(out, collection.geometries(), write_wkt)
        }
        // Not produced by the WKT parser or GeoArrow geometry arrays.
        GeometryType::Rect(_) | GeometryType::Triangle(_) | GeometryType::Line(_) => {
            Err(fmt::Error)
        }
    }
}

/// Writes the keyword with the tag of the dimension. Empty geometries are followed by a space, as
/// in `POINT EMPTY`.
fn write_tag(
    out: &mut impl Write,
    keyword: &str,
    dim: Dimensions,
    is_empty: bool,
) -> fmt::Result {
    let tag = match dim {
        Dimensions::Xy => "",
        Dimensions::Xyz => " Z",
        Dimensions::Xym => " M",
        Dimensions::Xyzm => " ZM",
        Dimensions::Unknown(_) => return Err(fmt::Error),
    };
    write!(out, "{keyword}{tag}")?;
    if is_empty {
        out.write_char(' ')?;
    }
    Ok(())
}

fn is_empty_polygon(polygon: &impl PolygonTrait<T = f64>) -> bool {
    polygon
        .exterior()
        .is_none_or(|exterior| exterior.num_coords() == 0)
}

/// Writes `(x y)`, or `EMPTY`.
fn write_point_text(
    out: &mut impl Write,
    point: &impl PointTrait<T = f64>,
) -> fmt::Result {
    match point.coord() {
        Some(coord) => {
            out.write_char('(')?;
            write_coord(out, &coord)?;
            out.write_char(')')
        }
        None => out.write_str("EMPTY"),
    }
}

/// Writes `(x y,x y)`, or `EMPTY`.
fn write_coords_text(
    out: &mut impl Write,
    line_string: &impl LineStringTrait<T = f64>,
) -> fmt::Result {
    if line_string.num_coords() == 0 {
        return out.write_str("EMPTY");
    }
    out.write_char('(')?;
    for (i, coord) in line_string.coords().enumerate() {
        if i > 0 {
            out.write_char(',')?;
        }
        write_coord(out, &coord)?;
    }
    out.write_char(')')
}

/// Writes `((x y,x y),(x y,x y))` with the exterior and interior rings, or `EMPTY`.
fn write_polygon_text(
    out: &mut impl Write,
    polygon: &impl PolygonTrait<T = f64>,
) -> fmt::Result {
    let Some(exterior) = polygon.exterior().filter(|ring| ring.num_coords() > 0) else {
        return out.write_str("EMPTY");
    };
    out.write_char('(')?;
    write_coords_text(out, &exterior)?;
    for interior in polygon.interiors() {
        out.write_char(',')?;
        write_coords_text(out, &interior)?;
    }
    out.write_char(')')
}

/// Writes `(member,member)`, or `EMPTY` if there are no members.
fn write_list<W: Write, T>(
    out: &mut W,
    members: impl Iterator<Item = T>,
    write_member: impl Fn(&mut W, &T) -> fmt::Result,
) -> fmt::Result {
    let mut members = members.peekable();
    if members.peek().is_none() {
        return out.write_str("EMPTY");
    }
    out.write_char('(')?;
    for (i, member) in members.enumerate() {
        if i > 0 {
            out.write_char(',')?;
        }
        write_member(out, &member)?;
    }
    out.write_char(')')
}

/// Writes all values of the coordinate, separated by spaces.
fn write_coord(out: &mut impl Write, coord: &impl CoordTrait<T = f64>) -> fmt::Result {
    for i in 0..coord.dim().size() {
        if i > 0 {
            out.write_char(' ')?;
        }
        write_number(out, coord.nth(i).ok_or(fmt::Error)?)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;
    use wkt::Wkt;
    use wkt::types::{Coord, Dimension, MultiPoint, Point};

    fn write(value: &str) -> String {
        let mut out = String::new();
        write_wkt(&mut out, &Wkt::<f64>::from_str(value).unwrap()).unwrap();
        out
    }

    #[test]
    fn writes_like_the_wkt_crate() {
        for value in [
            "POINT (1 2)",
            "POINT EMPTY",
            "POINT Z (1 2 3)",
            "POINT M (1 2 3)",
            "POINT ZM (1 2 3 4)",
            "LINESTRING (0 0, 1 1)",
            "LINESTRING EMPTY",
            "POLYGON ((0 0, 10 0, 10 10, 0 0), (1 1, 2 1, 2 2, 1 1))",
            "POLYGON EMPTY",
            "MULTIPOINT ((1 2), (3 4))",
            "MULTILINESTRING ((0 0, 1 1), (2 2, 3 3))",
            "MULTIPOLYGON (((0 0, 1 0, 1 1, 0 0)), ((5 5, 6 5, 6 6, 5 5)))",
            "MULTIPOLYGON EMPTY",
            "GEOMETRYCOLLECTION (POINT (1 2), LINESTRING (0 0, 1 1))",
            "GEOMETRYCOLLECTION EMPTY",
        ] {
            let geometry = Wkt::<f64>::from_str(value).unwrap();
            let mut expected = String::new();
            wkt::to_wkt::write_geometry(&mut expected, &geometry).unwrap();
            assert_eq!(write(value), expected, "{value}");
        }
    }

    #[test]
    fn writes_empty_members() {
        for value in [
            "MULTILINESTRING((0 0,1 1),EMPTY)",
            "MULTIPOLYGON(((0 0,1 0,1 1,0 0)),EMPTY)",
            "GEOMETRYCOLLECTION(POINT EMPTY,GEOMETRYCOLLECTION EMPTY)",
        ] {
            assert_eq!(write(value), value);
        }

        // The WKT parser does not support empty points in multi points.
        let points = vec![
            Point::from_coord(Coord {
                x: 1.0,
                y: 2.0,
                z: None,
                m: None,
            }),
            Point::empty(Dimension::XY),
        ];
        let mut out = String::new();
        write_wkt(
            &mut out,
            &Wkt::MultiPoint(MultiPoint::new(points, Dimension::XY)),
        )
        .unwrap();
        assert_eq!(out, "MULTIPOINT((1 2),EMPTY)");
    }

    #[test]
    fn writes_short_numbers() {
        assert_eq!(write("POINT (1e300 -0.000000015)"), "POINT(1e300 -1.5e-8)");
        assert_eq!(write("POINT (123456.789 0.5)"), "POINT(123456.789 0.5)");
    }

    #[test]
    fn rejects_non_finite_coordinates() {
        let point = Point::from_coord(Coord {
            x: f64::INFINITY,
            y: 1.0,
            z: None,
            m: None,
        });
        assert!(write_wkt(&mut String::new(), &Wkt::Point(point)).is_err());
    }
}
