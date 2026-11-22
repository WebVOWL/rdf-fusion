//! Parsing and writing of `geo:geoJSONLiteral` values.
//!
//! The JSON is parsed by `serde_json`, and its GeoJSON objects are converted here. The `geojson`
//! crate is not used, as it rejects points with empty coordinates.

use super::{GeometryFormat, coord, is_crs84, with_common_altitude, write_number};
use geo_traits::{
    CoordTrait, Dimensions, GeometryCollectionTrait, GeometryTrait, GeometryType,
    LineStringTrait, MultiLineStringTrait, MultiPointTrait, MultiPolygonTrait,
    PointTrait, PolygonTrait,
};
use serde_json::{Map, Value};
use std::fmt::{self, Write};
use wkt::Wkt;
use wkt::types::{
    Coord, Dimension, GeometryCollection, LineString, MultiLineString, MultiPoint,
    MultiPolygon, Point, Polygon,
};

/// A JSON object.
type Object = Map<String, Value>;

/// Parses the lexical form of a `geo:geoJSONLiteral`. An empty literal is an empty geometry.
///
/// Besides geometries, a feature is accepted, whose geometry is used. A feature without a geometry
/// is an empty geometry, like GeoSPARQL's example of an empty literal, `{"geometry": null}`, which
/// is read as a feature although it has no `type`. Feature collections are rejected. GeoJSON is
/// always in CRS84, so a `crs` member (of the GeoJSON 2008 format) must be null or name CRS84.
///
/// Positions need at least two values. As allowed by RFC 7946, values after the third are ignored,
/// and a point with empty coordinates is empty. The positions of a literal may differ in whether
/// they have a Z value. If any has one, a missing Z value is 0.
pub fn parse_geojson(lexical: &str) -> Option<Wkt<f64>> {
    GeometryFormat::GeoJson.parse(lexical)
}

/// Parses the lexical form of a `geo:geoJSONLiteral` like [`parse_geojson`], without normalizing
/// the geometry.
pub(super) fn parse(lexical: &str) -> Option<Wkt<f64>> {
    let lexical = lexical.trim();
    if lexical.is_empty() {
        return Some(empty_geometry());
    }

    // The nesting is bounded by the recursion limit of `serde_json`.
    let object = serde_json::from_str::<Object>(lexical).ok()?;
    let geometry = match object.get("type") {
        Some(Value::String(kind)) if kind == "FeatureCollection" => return None,
        Some(Value::String(kind)) if kind == "Feature" => convert_feature(&object)?,
        None if object.contains_key("geometry") => convert_feature(&object)?,
        _ => convert_geometry(&object)?,
    };
    Some(with_common_altitude(geometry))
}

/// Returns whether a GeoJSON literal that the parser accepts conforms to RFC 7946 as it is: it
/// must be a geometry rather than a feature, and neither it nor its members may have a `crs`
/// member, which RFC 7946 removed.
pub(super) fn conforms(lexical: &str) -> bool {
    serde_json::from_str::<Object>(lexical.trim())
        .is_ok_and(|object| is_rfc7946_geometry(&object))
}

fn is_rfc7946_geometry(object: &Object) -> bool {
    if object.contains_key("crs") {
        return false;
    }
    match object.get("type").and_then(Value::as_str) {
        Some("GeometryCollection") => object
            .get("geometries")
            .and_then(Value::as_array)
            .is_some_and(|members| {
                members
                    .iter()
                    .all(|member| member.as_object().is_some_and(is_rfc7946_geometry))
            }),
        Some("Feature" | "FeatureCollection") | None => false,
        Some(_) => true,
    }
}

fn empty_geometry() -> Wkt<f64> {
    Wkt::GeometryCollection(GeometryCollection::empty(Dimension::XY))
}

/// Returns whether the `crs` member, if any, is null or names CRS84.
fn uses_only_crs84(object: &Object) -> bool {
    match object.get("crs") {
        None | Some(Value::Null) => true,
        Some(crs) => crs
            .get("properties")
            .and_then(|properties| properties.get("name"))
            .and_then(Value::as_str)
            .is_some_and(|name| is_crs84(name.trim())),
    }
}

fn convert_feature(feature: &Object) -> Option<Wkt<f64>> {
    if !uses_only_crs84(feature) {
        return None;
    }
    match feature.get("geometry")? {
        Value::Null => Some(empty_geometry()),
        geometry => convert_geometry(geometry.as_object()?),
    }
}

/// Converts a geometry. Its parts are two-dimensional until [`with_common_altitude`] gives them
/// the dimension of the coordinates.
fn convert_geometry(geometry: &Object) -> Option<Wkt<f64>> {
    if !uses_only_crs84(geometry) {
        return None;
    }
    let dim = Dimension::XY;
    let kind = geometry.get("type")?.as_str()?;
    if kind == "GeometryCollection" {
        let members = list(geometry.get("geometries")?, |member| {
            convert_geometry(member.as_object()?)
        })?;
        return Some(Wkt::GeometryCollection(GeometryCollection::new(
            members, dim,
        )));
    }

    let coordinates = geometry.get("coordinates")?;
    let geometry = match kind {
        "Point" => {
            let is_empty = coordinates.as_array()?.is_empty();
            let coord = if is_empty {
                None
            } else {
                Some(position(coordinates)?)
            };
            Wkt::Point(Point::new(coord, dim))
        }
        "MultiPoint" => {
            let points =
                list(coordinates, |p| Some(Point::new(Some(position(p)?), dim)))?;
            Wkt::MultiPoint(MultiPoint::new(points, dim))
        }
        "LineString" => Wkt::LineString(line_string(coordinates)?),
        "MultiLineString" => Wkt::MultiLineString(MultiLineString::new(
            list(coordinates, line_string)?,
            dim,
        )),
        "Polygon" => Wkt::Polygon(polygon(coordinates)?),
        "MultiPolygon" => {
            Wkt::MultiPolygon(MultiPolygon::new(list(coordinates, polygon)?, dim))
        }
        _ => return None,
    };
    Some(geometry)
}

/// Converts the elements of a JSON array.
fn list<T>(value: &Value, convert: impl FnMut(&Value) -> Option<T>) -> Option<Vec<T>> {
    value.as_array()?.iter().map(convert).collect()
}

/// Converts a position, ignoring the values after the third.
fn position(value: &Value) -> Option<Coord<f64>> {
    let values = list(value, Value::as_f64)?;
    coord(&values[..values.len().min(3)])
}

fn line_string(positions: &Value) -> Option<LineString<f64>> {
    Some(LineString::new(list(positions, position)?, Dimension::XY))
}

/// Converts a polygon. A polygon whose exterior ring is empty is empty, see
/// [`super::normalize`].
fn polygon(rings: &Value) -> Option<Polygon<f64>> {
    Some(Polygon::new(list(rings, line_string)?, Dimension::XY))
}

/// Writes the geometry as a GeoJSON geometry object (RFC 7946), which is in CRS84. Empty
/// geometries have empty `coordinates`, which RFC 7946 allows to read as empty geometries.
///
/// Fails for geometries that GeoJSON cannot represent: geometries with M values and multi points
/// with empty points, as a position needs at least two values. Also fails for non-finite
/// coordinates.
pub(super) fn write_geojson(
    out: &mut impl Write,
    geometry: &impl GeometryTrait<T = f64>,
) -> fmt::Result {
    let has_z = match geometry.dim() {
        Dimensions::Xy => false,
        Dimensions::Xyz => true,
        _ => return Err(fmt::Error),
    };
    GeoJsonWriter { out, has_z }.geometry(geometry)
}

/// Writes geometries as compact GeoJSON.
struct GeoJsonWriter<'a, W> {
    out: &'a mut W,
    /// Whether the positions have Z values.
    has_z: bool,
}

impl<W: Write> GeoJsonWriter<'_, W> {
    fn geometry(&mut self, geometry: &impl GeometryTrait<T = f64>) -> fmt::Result {
        match geometry.as_type() {
            GeometryType::Point(point) => {
                self.start("Point")?;
                match point.coord() {
                    Some(coord) => self.position(&coord)?,
                    None => self.out.write_str("[]")?,
                }
            }
            GeometryType::LineString(line_string) => {
                self.start("LineString")?;
                self.positions(line_string)?;
            }
            GeometryType::Polygon(polygon) => {
                self.start("Polygon")?;
                self.rings(polygon)?;
            }
            GeometryType::MultiPoint(multi_point) => {
                self.start("MultiPoint")?;
                self.list(multi_point.points(), |writer, point| {
                    writer.position(&point.coord().ok_or(fmt::Error)?)
                })?;
            }
            GeometryType::MultiLineString(multi_line_string) => {
                self.start("MultiLineString")?;
                self.list(multi_line_string.line_strings(), |writer, line_string| {
                    writer.positions(line_string)
                })?;
            }
            GeometryType::MultiPolygon(multi_polygon) => {
                self.start("MultiPolygon")?;
                self.list(multi_polygon.polygons(), |writer, polygon| {
                    writer.rings(polygon)
                })?;
            }
            GeometryType::GeometryCollection(collection) => {
                self.out
                    .write_str(r#"{"type":"GeometryCollection","geometries":"#)?;
                self.list(collection.geometries(), |writer, geometry| {
                    writer.geometry(geometry)
                })?;
            }
            // Not produced by the parsers or GeoArrow geometry arrays.
            GeometryType::Rect(_) | GeometryType::Triangle(_) | GeometryType::Line(_) => {
                return Err(fmt::Error);
            }
        }
        self.out.write_char('}')
    }

    /// Writes the beginning of a geometry object with `coordinates`.
    fn start(&mut self, kind: &str) -> fmt::Result {
        write!(self.out, r#"{{"type":"{kind}","coordinates":"#)
    }

    fn list<T>(
        &mut self,
        items: impl Iterator<Item = T>,
        mut write_item: impl FnMut(&mut Self, &T) -> fmt::Result,
    ) -> fmt::Result {
        self.out.write_char('[')?;
        for (i, item) in items.enumerate() {
            if i > 0 {
                self.out.write_char(',')?;
            }
            write_item(self, &item)?;
        }
        self.out.write_char(']')
    }

    fn positions(&mut self, line_string: &impl LineStringTrait<T = f64>) -> fmt::Result {
        self.list(line_string.coords(), |writer, coord| writer.position(coord))
    }

    /// Writes the rings of a polygon. An empty polygon has none.
    fn rings(&mut self, polygon: &impl PolygonTrait<T = f64>) -> fmt::Result {
        let Some(exterior) = polygon.exterior().filter(|ring| ring.num_coords() > 0)
        else {
            return match polygon.num_interiors() {
                0 => self.out.write_str("[]"),
                _ => Err(fmt::Error),
            };
        };
        self.out.write_char('[')?;
        self.positions(&exterior)?;
        for interior in polygon.interiors() {
            self.out.write_char(',')?;
            self.positions(&interior)?;
        }
        self.out.write_char(']')
    }

    fn position(&mut self, coord: &impl CoordTrait<T = f64>) -> fmt::Result {
        self.out.write_char('[')?;
        write_number(self.out, coord.x())?;
        self.out.write_char(',')?;
        write_number(self.out, coord.y())?;
        if self.has_z {
            self.out.write_char(',')?;
            write_number(self.out, coord.nth(2).ok_or(fmt::Error)?)?;
        }
        self.out.write_char(']')
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    fn wkt(value: &str) -> Wkt<f64> {
        Wkt::from_str(value).unwrap()
    }

    fn geojson(value: &str) -> String {
        let mut out = String::new();
        write_geojson(&mut out, &wkt(value)).unwrap();
        out
    }

    #[test]
    fn parses_geometries() {
        for (geojson, expected) in [
            (r#"{"type":"Point","coordinates":[1,2]}"#, "POINT (1 2)"),
            // Z values are kept.
            (
                r#"{"type":"Point","coordinates":[1,2,3]}"#,
                "POINT Z (1 2 3)",
            ),
            (
                r#"{"type":"LineString","coordinates":[[0,0,1],[1,1,2]]}"#,
                "LINESTRING Z (0 0 1, 1 1 2)",
            ),
            (
                r#"{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,0]]]}"#,
                "POLYGON ((0 0, 1 0, 1 1, 0 0))",
            ),
            (
                r#"{"type":"MultiPoint","coordinates":[[1,2],[3,4]]}"#,
                "MULTIPOINT ((1 2), (3 4))",
            ),
            (
                r#"{"type":"MultiLineString","coordinates":[[[0,0],[1,1]]]}"#,
                "MULTILINESTRING ((0 0, 1 1))",
            ),
            (
                r#"{"type":"MultiPolygon","coordinates":[[[[0,0],[1,0],[1,1],[0,0]]]]}"#,
                "MULTIPOLYGON (((0 0, 1 0, 1 1, 0 0)))",
            ),
            (
                r#"{"type":"GeometryCollection","geometries":[{"type":"Point","coordinates":[1,2]}]}"#,
                "GEOMETRYCOLLECTION (POINT (1 2))",
            ),
            (
                r#"{"type":"LineString","coordinates":[]}"#,
                "LINESTRING EMPTY",
            ),
            (r#"{"type":"Polygon","coordinates":[[]]}"#, "POLYGON EMPTY"),
            // RFC 7946 allows to read empty coordinates as an empty geometry.
            (r#"{"type":"Point","coordinates":[]}"#, "POINT EMPTY"),
            (
                r#"{"type":"GeometryCollection","geometries":[{"type":"Point","coordinates":[]}]}"#,
                "GEOMETRYCOLLECTION (POINT EMPTY)",
            ),
            // Values after the third are ignored.
            (
                r#"{"type":"Point","coordinates":[1,2,3,4]}"#,
                "POINT Z (1 2 3)",
            ),
            // Missing Z values are 0.
            (
                r#"{"type":"LineString","coordinates":[[0,0],[1,1,1]]}"#,
                "LINESTRING Z (0 0 0, 1 1 1)",
            ),
            (
                r#"{"type":"GeometryCollection","geometries":[{"type":"Point","coordinates":[1,2]},{"type":"Point","coordinates":[1,2,3]}]}"#,
                "GEOMETRYCOLLECTION Z (POINT Z (1 2 0), POINT Z (1 2 3))",
            ),
        ] {
            assert_eq!(parse_geojson(geojson), Some(wkt(expected)), "{geojson}");
        }
    }

    #[test]
    fn parses_features() {
        assert_eq!(
            parse_geojson(
                r#"{"type":"Feature","properties":{"name":"A"},"geometry":{"type":"Point","coordinates":[1,2]}}"#
            ),
            Some(wkt("POINT (1 2)"))
        );
        // Empty geometries, including GeoSPARQL's example without a type
        for value in [
            r#"{"type":"Feature","properties":{},"geometry":null}"#,
            r#"{"geometry": null}"#,
            "",
        ] {
            assert_eq!(
                parse_geojson(value),
                Some(wkt("GEOMETRYCOLLECTION EMPTY")),
                "{value}"
            );
        }
    }

    #[test]
    fn checks_the_crs() {
        let crs84 = r#"{"type":"Point","coordinates":[1,2],"crs":{"type":"name","properties":{"name":"urn:ogc:def:crs:OGC:1.3:CRS84"}}}"#;
        assert_eq!(parse_geojson(crs84), Some(wkt("POINT (1 2)")));
        // GeoJSON 2008 allows a null CRS.
        let null = r#"{"type":"Point","coordinates":[1,2],"crs":null}"#;
        assert_eq!(parse_geojson(null), Some(wkt("POINT (1 2)")));
        let epsg = r#"{"type":"Point","coordinates":[1,2],"crs":{"type":"name","properties":{"name":"EPSG:3857"}}}"#;
        assert_eq!(parse_geojson(epsg), None);
        let member = format!(r#"{{"type":"GeometryCollection","geometries":[{epsg}]}}"#);
        assert_eq!(parse_geojson(&member), None);
    }

    #[test]
    fn checks_whether_literals_conform_to_rfc7946() {
        for value in [
            r#"{"type":"Point","coordinates":[1,2,3,4]}"#,
            r#"{"type":"Point","coordinates":[1,2],"bbox":[1,2,1,2],"title":"A"}"#,
            r#"{"type":"Point","coordinates":[]}"#,
            r#"{"type":"GeometryCollection","geometries":[{"type":"Point","coordinates":[1,2]}]}"#,
        ] {
            assert!(conforms(value), "{value}");
        }
        let crs = r#""crs":{"type":"name","properties":{"name":"urn:ogc:def:crs:OGC:1.3:CRS84"}}"#;
        for value in [
            r#"{"type":"Feature","properties":{},"geometry":{"type":"Point","coordinates":[1,2]}}"#,
            r#"{"geometry":null}"#,
            &format!(r#"{{"type":"Point","coordinates":[1,2],{crs}}}"#),
            r#"{"type":"Point","coordinates":[1,2],"crs":null}"#,
            &format!(
                r#"{{"type":"GeometryCollection","geometries":[{{"type":"Point","coordinates":[1,2],{crs}}}]}}"#
            ),
            "",
        ] {
            assert!(!conforms(value), "{value}");
        }
    }

    #[test]
    fn rejects_invalid_literals() {
        for geojson in [
            "not JSON",
            r#"{"type":"FeatureCollection","features":[]}"#,
            // Positions with a single value used to panic in the conversion of the crate.
            r#"{"type":"LineString","coordinates":[[1],[2,3]]}"#,
            r#"{"type":"MultiPoint","coordinates":[[1]]}"#,
            r#"{"type":"Polygon","coordinates":[[[0],[1,0],[1,1],[0]]]}"#,
            // An empty exterior ring with an interior ring
            r#"{"type":"Polygon","coordinates":[[],[[0,0],[1,0],[1,1],[0,0]]]}"#,
            // Only points may have empty coordinates.
            r#"{"type":"MultiPoint","coordinates":[[]]}"#,
            r#"{"type":"LineString","coordinates":[[0,0],[]]}"#,
            // Not geometries
            r#"[1,2]"#,
            r#"{"type":"Point"}"#,
            r#"{"type":"Circle","coordinates":[1,2]}"#,
            r#"{"type":"Point","coordinates":["1","2"]}"#,
        ] {
            assert_eq!(parse_geojson(geojson), None, "{geojson}");
        }
    }

    #[test]
    fn writes_geojson() {
        assert_eq!(
            geojson("POINT (1 2)"),
            r#"{"type":"Point","coordinates":[1,2]}"#
        );
        assert_eq!(
            geojson("POLYGON Z ((0 0 1, 1 0 1, 1 1 1, 0 0 1))"),
            r#"{"type":"Polygon","coordinates":[[[0,0,1],[1,0,1],[1,1,1],[0,0,1]]]}"#
        );
        assert_eq!(
            geojson("GEOMETRYCOLLECTION (POLYGON EMPTY, MULTIPOINT ((1e300 -1.5e-8)))"),
            r#"{"type":"GeometryCollection","geometries":[{"type":"Polygon","coordinates":[]},{"type":"MultiPoint","coordinates":[[1e300,-1.5e-8]]}]}"#
        );
        assert_eq!(
            geojson("POINT EMPTY"),
            r#"{"type":"Point","coordinates":[]}"#
        );
        // A multi point has positions, which cannot be empty.
        for value in ["MULTIPOINT ((1 2), EMPTY)", "POINT M (1 2 3)"] {
            assert!(
                write_geojson(&mut String::new(), &wkt(value)).is_err(),
                "{value}"
            );
        }
    }

    #[test]
    fn reads_written_geojson() {
        for value in [
            "POINT Z (1 2 3)",
            "POINT EMPTY",
            "GEOMETRYCOLLECTION (POINT EMPTY, POINT (1 2))",
            "LINESTRING (0 0, 1 1)",
            "LINESTRING EMPTY",
            "POLYGON ((0 0, 1 0, 1 1, 0 0), (0 0, 1 0, 1 1, 0 0))",
            "POLYGON EMPTY",
            "MULTIPOINT EMPTY",
            "MULTILINESTRING ((0 0, 1 1), EMPTY)",
            "MULTIPOLYGON (((0 0, 1 0, 1 1, 0 0)), EMPTY)",
            "GEOMETRYCOLLECTION (POINT (1 2), GEOMETRYCOLLECTION EMPTY)",
        ] {
            assert_eq!(parse_geojson(&geojson(value)), Some(wkt(value)), "{value}");
        }
    }
}
