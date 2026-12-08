//! Parsing and writing of `geo:kmlLiteral` values.
//!
//! The parser supports the KML geometries `Point`, `LineString`, `LinearRing`, `Polygon`, and
//! `MultiGeometry`. Altitudes become Z values. Leniently, the containers `kml`, `Document`,
//! `Folder`, and `Placemark` are accepted as well: their geometries become a geometry collection,
//! or the geometry itself if there is only one. Elements are matched by their local name, so any
//! namespace is accepted. The other KML geometries (`Model`, `gx:Track`, and `gx:MultiTrack`) are
//! rejected.

use super::xml::Element;
use super::{GeometryFormat, coord, with_common_altitude, write_number};
use geo_traits::{
    CoordTrait, Dimensions, GeometryCollectionTrait, GeometryTrait, GeometryType,
    LineStringTrait, MultiLineStringTrait, MultiPointTrait, MultiPolygonTrait,
    PointTrait, PolygonTrait,
};
use std::fmt::{self, Write};
use wkt::Wkt;
use wkt::types::{Coord, Dimension, GeometryCollection, LineString, Point, Polygon};

/// The namespace of KML 2.2, in which KML is written.
const KML_NAMESPACE: &str = "http://www.opengis.net/kml/2.2";

/// The namespace of Google's KML extensions, e.g., `gx:altitudeMode`.
const GX_NAMESPACE: &str = "http://www.google.com/kml/ext/2.2";

/// The elements of KML geometries that do not describe their shape and are skipped. Some of them
/// are extensions, e.g., `gx:drawOrder`.
const GEOMETRY_PROPERTIES: [&str; 5] = [
    "extrude",
    "tessellate",
    "altitudeMode",
    "altitudeOffset",
    "drawOrder",
];

/// The KML geometries that are not supported.
const UNSUPPORTED_GEOMETRIES: [&str; 3] = ["Model", "Track", "MultiTrack"];

/// Parses the lexical form of a `geo:kmlLiteral`. An empty literal is an empty geometry. Literals
/// that are not well-formed XML or contain no geometry are rejected.
///
/// The positions of a literal may differ in whether they have an altitude (e.g., `0,0 1,1,5`). If
/// any has one, a missing altitude is 0, the default of KML.
pub fn parse_kml(lexical: &str) -> Option<Wkt<f64>> {
    GeometryFormat::Kml.parse(lexical)
}

/// Parses the lexical form of a `geo:kmlLiteral` like [`parse_kml`], without normalizing the
/// geometry.
pub(super) fn parse(lexical: &str) -> Option<Wkt<f64>> {
    let lexical = lexical.trim();
    if lexical.is_empty() {
        return Some(Wkt::GeometryCollection(GeometryCollection::empty(
            Dimension::XY,
        )));
    }

    let root = Element::parse(lexical)?;
    let geometry = match parse_geometry(&root) {
        Some(geometry) => geometry?,
        None => parse_container(&root)?,
    };
    Some(with_common_altitude(geometry))
}

/// Returns whether a KML literal that the parser accepts conforms to KML 2.2 as it is. It must be
/// a geometry (rather than, e.g., a placemark) that the KML 2.2 schema accepts: its elements must
/// be in the KML namespace, apart from Google's extensions (e.g., `gx:altitudeMode`), appear in
/// the order of the schema, and have valid values. Also, the coordinate tuples must not contain
/// whitespace.
pub(super) fn conforms(lexical: &str) -> bool {
    Element::parse(lexical.trim()).is_some_and(|root| is_kml22_geometry(&root))
}

fn is_kml22_geometry(element: &Element) -> bool {
    let is_valid = element.namespace.as_deref() == Some(KML_NAMESPACE)
        && has_only_attributes(element, &["id", "targetId"]);
    if !is_valid {
        return false;
    }
    if element.name == "MultiGeometry" {
        return element.children.iter().all(is_kml22_geometry);
    }

    let mut previous = None;
    element.children.iter().all(|child| {
        let Some((position, repeats)) = schema_position(&element.name, &child.name)
        else {
            return false;
        };
        let is_in_order = previous.is_none_or(|(previous, previous_repeats)| {
            position > previous || position == previous && previous_repeats
        });
        previous = Some((position, repeats));
        is_in_order && is_kml22_child(child)
    })
}

/// Returns the position of a child in the content of a geometry in the KML 2.2 schema, and whether
/// it may repeat. Children with the same position may appear in any order. Returns `None` for the
/// children that the geometry may not have.
fn schema_position(geometry: &str, child: &str) -> Option<(u8, bool)> {
    let position = match (geometry, child) {
        (_, "extrude") => 0,
        ("LineString" | "LinearRing" | "Polygon", "tessellate") => 1,
        (_, "altitudeMode") => 2,
        ("Point" | "LineString" | "LinearRing", "coordinates") => 3,
        ("Polygon", "outerBoundaryIs") => 3,
        ("Polygon", "innerBoundaryIs") => return Some((4, true)),
        // The extensions of Google
        ("LineString" | "LinearRing", "altitudeOffset") | ("LineString", "drawOrder") => {
            return Some((5, true));
        }
        _ => return None,
    };
    Some((position, false))
}

/// Returns whether a child of a geometry is valid in KML 2.2. Its position is checked by
/// [`schema_position`].
fn is_kml22_child(element: &Element) -> bool {
    if !has_only_attributes(element, &[]) {
        return false;
    }
    let namespace = element.namespace.as_deref();
    let text = element.text.trim();
    match (namespace, element.name.as_str()) {
        (Some(KML_NAMESPACE), "outerBoundaryIs" | "innerBoundaryIs") => {
            match element.children.as_slice() {
                [] => true,
                [ring] => ring.name == "LinearRing" && is_kml22_geometry(ring),
                _ => false,
            }
        }
        // The tuples must not contain whitespace, e.g., `1, 2`.
        (Some(KML_NAMESPACE), "coordinates") => text.split_whitespace().all(|tuple| {
            let values = tuple.split(',');
            matches!(values.clone().count(), 2 | 3)
                && values.clone().all(|value| !value.is_empty())
        }),
        _ if !element.children.is_empty() => false,
        (Some(KML_NAMESPACE), "extrude" | "tessellate") => {
            matches!(text, "0" | "1" | "true" | "false")
        }
        (Some(KML_NAMESPACE), "altitudeMode") => {
            matches!(text, "clampToGround" | "relativeToGround" | "absolute")
        }
        (Some(GX_NAMESPACE), "altitudeMode") => {
            matches!(text, "clampToSeaFloor" | "relativeToSeaFloor")
        }
        (Some(GX_NAMESPACE), "altitudeOffset") => {
            text.parse::<f64>().is_ok_and(f64::is_finite)
        }
        (Some(GX_NAMESPACE), "drawOrder") => text.parse::<i32>().is_ok(),
        _ => false,
    }
}

/// Returns whether the unprefixed attributes of the element are among the given ones. Attributes
/// with a prefix (e.g., `xsi:schemaLocation`) are not checked.
fn has_only_attributes(element: &Element, names: &[&str]) -> bool {
    element.attributes.iter().all(|attribute| {
        attribute.is_prefixed || names.contains(&attribute.name.as_str())
    })
}

/// Parses a geometry element. Returns `None` if the element is no geometry, and `Some(None)` if it
/// is an invalid geometry.
///
/// The parts of the geometry are two-dimensional until [`with_common_altitude`] gives them the
/// dimension of the coordinates.
fn parse_geometry(element: &Element) -> Option<Option<Wkt<f64>>> {
    let geometry = match element.name.as_str() {
        "Point" => parse_point(element).map(Wkt::Point),
        "LineString" | "LinearRing" => parse_line_string(element).map(Wkt::LineString),
        "Polygon" => parse_polygon(element).map(Wkt::Polygon),
        "MultiGeometry" => parse_multi_geometry(element),
        _ => return None,
    };
    Some(geometry)
}

/// Parses the geometries in a container. Returns `None` if the element is no container, holds an
/// invalid or unsupported geometry, or holds no geometry at all (e.g., a placemark of a photo).
fn parse_container(element: &Element) -> Option<Wkt<f64>> {
    let mut geometries = Vec::new();
    collect_geometries(element, &mut geometries)?;
    match geometries.len() {
        0 => None,
        1 => geometries.pop(),
        _ => Some(Wkt::GeometryCollection(GeometryCollection::new(
            geometries,
            Dimension::XY,
        ))),
    }
}

/// Collects the geometries of a container and of the containers in it.
fn collect_geometries(element: &Element, geometries: &mut Vec<Wkt<f64>>) -> Option<()> {
    let is_placemark = element.name == "Placemark";
    if !is_placemark && !matches!(element.name.as_str(), "kml" | "Document" | "Folder") {
        return None;
    }

    let mut found = 0;
    for child in element.element_content()? {
        let name = child.name.as_str();
        if let Some(geometry) = parse_geometry(child) {
            geometries.push(geometry?);
            found += 1;
        } else if UNSUPPORTED_GEOMETRIES.contains(&name) {
            return None;
        } else if !is_placemark && matches!(name, "Document" | "Folder" | "Placemark") {
            collect_geometries(child, geometries)?;
        }
        // Other elements, e.g., names or styles, do not describe a geometry.
    }
    // A placemark has at most one geometry.
    (!is_placemark || found <= 1).then_some(())
}

fn parse_point(element: &Element) -> Option<Point<f64>> {
    match parse_shape_coordinates(element)?.as_slice() {
        [] => Some(Point::empty(Dimension::XY)),
        [coord] => Some(Point::new(Some(*coord), Dimension::XY)),
        _ => None,
    }
}

/// Parses a `LineString` or a `LinearRing`.
fn parse_line_string(element: &Element) -> Option<LineString<f64>> {
    let coords = parse_shape_coordinates(element)?;
    Some(LineString::new(coords, Dimension::XY))
}

/// Parses a `Polygon`. The outer boundary must come first, followed by the inner boundaries. A
/// polygon without boundaries is empty.
fn parse_polygon(element: &Element) -> Option<Polygon<f64>> {
    let mut rings = Vec::new();
    for child in element.element_content()? {
        match child.name.as_str() {
            "outerBoundaryIs" if rings.is_empty() => {
                let [ring] = child.element_content()? else {
                    return None;
                };
                rings.push(parse_linear_ring(ring)?);
            }
            // Some producers put several rings into one inner boundary.
            "innerBoundaryIs" if !rings.is_empty() => {
                for ring in child.element_content()? {
                    rings.push(parse_linear_ring(ring)?);
                }
            }
            name if GEOMETRY_PROPERTIES.contains(&name) => {}
            _ => return None,
        }
    }
    Some(Polygon::new(rings, Dimension::XY))
}

fn parse_linear_ring(element: &Element) -> Option<LineString<f64>> {
    (element.name == "LinearRing")
        .then(|| parse_line_string(element))
        .flatten()
}

fn parse_multi_geometry(element: &Element) -> Option<Wkt<f64>> {
    let mut geometries = Vec::new();
    for child in element.element_content()? {
        geometries.push(parse_geometry(child)??);
    }
    // A multi geometry stays a collection, even with a single member.
    Some(Wkt::GeometryCollection(GeometryCollection::new(
        geometries,
        Dimension::XY,
    )))
}

/// Parses the `coordinates` of a `Point`, `LineString`, or `LinearRing`, and skips the elements
/// that do not describe the shape (e.g., `altitudeMode`). Without `coordinates`, or if they are
/// empty, the geometry is empty.
fn parse_shape_coordinates(element: &Element) -> Option<Vec<Coord<f64>>> {
    let mut coords = None;
    for child in element.element_content()? {
        match child.name.as_str() {
            "coordinates" if coords.is_none() => {
                coords = Some(parse_coordinates(child.text_content()?)?);
            }
            name if GEOMETRY_PROPERTIES.contains(&name) => {}
            _ => return None,
        }
    }
    Some(coords.unwrap_or_default())
}

/// Parses KML coordinates, which are whitespace-separated tuples of comma-separated longitude,
/// latitude, and optional altitude. Whitespace around the commas is tolerated.
fn parse_coordinates(text: &str) -> Option<Vec<Coord<f64>>> {
    let mut tuples = String::with_capacity(text.len());
    let mut after_comma = false;
    for c in text.chars() {
        if c == ',' {
            tuples.truncate(tuples.trim_end().len());
            after_comma = true;
            tuples.push(c);
        } else if c.is_whitespace() && after_comma {
            continue;
        } else {
            after_comma = false;
            tuples.push(c);
        }
    }

    tuples
        .split_whitespace()
        .map(|tuple| {
            let values = tuple
                .split(',')
                .map(|value| value.parse().ok())
                .collect::<Option<Vec<f64>>>()?;
            coord(&values)
        })
        .collect()
}

/// Writes the geometry as a KML 2.2 geometry element. Z values become altitudes, without an
/// `altitudeMode`. As KML has no multi geometries, they are written as `MultiGeometry` elements,
/// like collections. Empty geometries are elements without coordinates, e.g., `<Point/>`.
///
/// Fails for geometries with M values, which KML cannot represent, and for non-finite coordinates.
pub(super) fn write_kml(
    out: &mut impl Write,
    geometry: &impl GeometryTrait<T = f64>,
) -> fmt::Result {
    let has_z = match geometry.dim() {
        Dimensions::Xy => false,
        Dimensions::Xyz => true,
        _ => return Err(fmt::Error),
    };
    KmlWriter {
        out,
        has_z,
        is_root: true,
    }
    .geometry(geometry)
}

/// Writes geometries as KML elements.
struct KmlWriter<'a, W> {
    out: &'a mut W,
    /// Whether the coordinates have altitudes.
    has_z: bool,
    /// Whether the next element is the root element, which declares the namespace.
    is_root: bool,
}

impl<W: Write> KmlWriter<'_, W> {
    fn geometry(&mut self, geometry: &impl GeometryTrait<T = f64>) -> fmt::Result {
        match geometry.as_type() {
            GeometryType::Point(point) => self.point(point),
            GeometryType::LineString(line_string) => {
                self.line_string("LineString", line_string)
            }
            GeometryType::Polygon(polygon) => self.polygon(polygon),
            GeometryType::MultiPoint(multi_point) => self
                .multi_geometry(multi_point.points(), |writer, point| {
                    writer.point(point)
                }),
            GeometryType::MultiLineString(multi_line_string) => self.multi_geometry(
                multi_line_string.line_strings(),
                |writer, line_string| writer.line_string("LineString", line_string),
            ),
            GeometryType::MultiPolygon(multi_polygon) => self
                .multi_geometry(multi_polygon.polygons(), |writer, polygon| {
                    writer.polygon(polygon)
                }),
            GeometryType::GeometryCollection(collection) => self
                .multi_geometry(collection.geometries(), |writer, geometry| {
                    writer.geometry(geometry)
                }),
            // Not produced by the parsers or GeoArrow geometry arrays.
            GeometryType::Rect(_) | GeometryType::Triangle(_) | GeometryType::Line(_) => {
                Err(fmt::Error)
            }
        }
    }

    fn point(&mut self, point: &impl PointTrait<T = f64>) -> fmt::Result {
        let Some(coord) = point.coord() else {
            return self.empty("Point");
        };
        self.start("Point")?;
        self.coordinates(std::iter::once(coord))?;
        self.end("Point")
    }

    /// Writes a `LineString` or a `LinearRing`.
    fn line_string(
        &mut self,
        name: &str,
        line_string: &impl LineStringTrait<T = f64>,
    ) -> fmt::Result {
        if line_string.num_coords() == 0 {
            return self.empty(name);
        }
        self.start(name)?;
        self.coordinates(line_string.coords())?;
        self.end(name)
    }

    fn polygon(&mut self, polygon: &impl PolygonTrait<T = f64>) -> fmt::Result {
        let Some(exterior) = polygon.exterior().filter(|ring| ring.num_coords() > 0)
        else {
            return match polygon.num_interiors() {
                0 => self.empty("Polygon"),
                _ => Err(fmt::Error),
            };
        };
        self.start("Polygon")?;
        self.boundary("outerBoundaryIs", &exterior)?;
        for interior in polygon.interiors() {
            self.boundary("innerBoundaryIs", &interior)?;
        }
        self.end("Polygon")
    }

    fn boundary(
        &mut self,
        name: &str,
        ring: &impl LineStringTrait<T = f64>,
    ) -> fmt::Result {
        write!(self.out, "<{name}>")?;
        self.line_string("LinearRing", ring)?;
        write!(self.out, "</{name}>")
    }

    fn multi_geometry<T>(
        &mut self,
        members: impl Iterator<Item = T>,
        mut write_member: impl FnMut(&mut Self, &T) -> fmt::Result,
    ) -> fmt::Result {
        let mut members = members.peekable();
        if members.peek().is_none() {
            return self.empty("MultiGeometry");
        }
        self.start("MultiGeometry")?;
        for member in members {
            write_member(self, &member)?;
        }
        self.end("MultiGeometry")
    }

    fn start(&mut self, name: &str) -> fmt::Result {
        self.open(name)?;
        self.out.write_char('>')
    }

    fn empty(&mut self, name: &str) -> fmt::Result {
        self.open(name)?;
        self.out.write_str("/>")
    }

    /// Writes the beginning of a start tag. The root element declares the namespace.
    fn open(&mut self, name: &str) -> fmt::Result {
        write!(self.out, "<{name}")?;
        if std::mem::take(&mut self.is_root) {
            write!(self.out, r#" xmlns="{KML_NAMESPACE}""#)?;
        }
        Ok(())
    }

    fn end(&mut self, name: &str) -> fmt::Result {
        write!(self.out, "</{name}>")
    }

    fn coordinates<C: CoordTrait<T = f64>>(
        &mut self,
        coords: impl Iterator<Item = C>,
    ) -> fmt::Result {
        self.out.write_str("<coordinates>")?;
        for (i, coord) in coords.enumerate() {
            if i > 0 {
                self.out.write_char(' ')?;
            }
            write_number(self.out, coord.x())?;
            self.out.write_char(',')?;
            write_number(self.out, coord.y())?;
            if self.has_z {
                self.out.write_char(',')?;
                write_number(self.out, coord.nth(2).ok_or(fmt::Error)?)?;
            }
        }
        self.out.write_str("</coordinates>")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    fn wkt(value: &str) -> Wkt<f64> {
        Wkt::from_str(value).unwrap()
    }

    fn kml(value: &str) -> String {
        let mut out = String::new();
        write_kml(&mut out, &wkt(value)).unwrap();
        out
    }

    #[test]
    fn parses_geometries() {
        assert_eq!(
            parse_kml("<Point><coordinates>10,20</coordinates></Point>"),
            Some(wkt("POINT (10 20)"))
        );
        // Altitudes become Z values.
        assert_eq!(
            parse_kml(
                r#"<Point xmlns="http://www.opengis.net/kml/2.2"><extrude>1</extrude><altitudeMode>absolute</altitudeMode><coordinates>10,20,30</coordinates></Point>"#
            ),
            Some(wkt("POINT Z (10 20 30)"))
        );
        assert_eq!(
            parse_kml(
                "<LineString><tessellate>1</tessellate><coordinates>\n  0,0,1  1, 1, 2\n</coordinates></LineString>"
            ),
            Some(wkt("LINESTRING Z (0 0 1, 1 1 2)"))
        );
        let polygon = "<Polygon><outerBoundaryIs><LinearRing><coordinates>0,0 10,0 10,10 0,0</coordinates></LinearRing></outerBoundaryIs><innerBoundaryIs><LinearRing><coordinates>1,1 2,1 2,2 1,1</coordinates></LinearRing></innerBoundaryIs></Polygon>";
        assert_eq!(
            parse_kml(polygon),
            Some(wkt(
                "POLYGON ((0 0, 10 0, 10 10, 0 0), (1 1, 2 1, 2 2, 1 1))"
            ))
        );
        // Self-closing properties are skipped like others.
        assert_eq!(
            parse_kml(
                "<Polygon><extrude/><outerBoundaryIs><LinearRing><tessellate/><coordinates>0,0 1,0 1,1 0,0</coordinates></LinearRing></outerBoundaryIs></Polygon>"
            ),
            Some(wkt("POLYGON ((0 0, 1 0, 1 1, 0 0))"))
        );
    }

    #[test]
    fn gives_missing_altitudes_the_default() {
        assert_eq!(
            parse_kml("<LineString><coordinates>0,0 1,1,5</coordinates></LineString>"),
            Some(wkt("LINESTRING Z (0 0 0, 1 1 5)"))
        );
        assert_eq!(
            parse_kml(
                "<MultiGeometry><Point><coordinates>1,2</coordinates></Point><Point/><Point><coordinates>3,4,5</coordinates></Point></MultiGeometry>"
            ),
            Some(wkt(
                "GEOMETRYCOLLECTION Z (POINT Z (1 2 0), POINT Z EMPTY, POINT Z (3 4 5))"
            ))
        );
    }

    #[test]
    fn keeps_multi_geometries_with_a_single_member() {
        assert_eq!(
            parse_kml(
                "<MultiGeometry><Point><coordinates>1,2</coordinates></Point></MultiGeometry>"
            ),
            Some(wkt("GEOMETRYCOLLECTION (POINT (1 2))"))
        );
        assert_eq!(
            parse_kml("<MultiGeometry/>"),
            Some(wkt("GEOMETRYCOLLECTION EMPTY"))
        );
    }

    #[test]
    fn parses_containers() {
        let placemark = "<Placemark><name>A</name><Point><coordinates>1,2</coordinates></Point></Placemark>";
        assert_eq!(parse_kml(placemark), Some(wkt("POINT (1 2)")));
        let document = format!(
            r#"<kml xmlns="http://www.opengis.net/kml/2.2"><Document><Style id="s"/>{placemark}<Folder>{placemark}</Folder></Document></kml>"#
        );
        assert_eq!(
            parse_kml(&document),
            Some(wkt("GEOMETRYCOLLECTION (POINT (1 2), POINT (1 2))"))
        );
    }

    #[test]
    fn parses_empty_geometries() {
        assert_eq!(parse_kml(""), Some(wkt("GEOMETRYCOLLECTION EMPTY")));
        assert_eq!(parse_kml("<Point></Point>"), Some(wkt("POINT EMPTY")));
        assert_eq!(
            parse_kml("<Point><coordinates> \n </coordinates></Point>"),
            Some(wkt("POINT EMPTY"))
        );
        assert_eq!(
            parse_kml("<LineString><coordinates/></LineString>"),
            Some(wkt("LINESTRING EMPTY"))
        );
        assert_eq!(parse_kml("<Polygon/>"), Some(wkt("POLYGON EMPTY")));
    }

    #[test]
    fn rejects_invalid_literals() {
        let nested = format!(
            "{}{}",
            "<Folder>".repeat(100_000),
            "</Folder>".repeat(100_000)
        );
        for value in [
            // Not well-formed or nested too deeply
            "<Point><coordinates>1,2</coordinates>",
            "<Point><coordinates>1,2</coordinates></Point><Point/>",
            &nested,
            // No geometry
            "<foo>bar</foo>",
            "<Placemark><name>A</name></Placemark>",
            "<Document><Placemark/></Document>",
            // Unsupported geometries
            "<Placemark><Model/></Placemark>",
            "<Document><Placemark><Point><coordinates>1,2</coordinates></Point></Placemark><Placemark><Model/></Placemark></Document>",
            "<MultiGeometry><Model/></MultiGeometry>",
            // A placemark has at most one geometry.
            "<Placemark><Point><coordinates>1,2</coordinates></Point><Point><coordinates>3,4</coordinates></Point></Placemark>",
            // Invalid geometries
            "<Point><coordinates>1</coordinates></Point>",
            "<Point><coordinates>1,2,3,4</coordinates></Point>",
            "<Point><coordinates>1,a</coordinates></Point>",
            "<Point><coordinates>1,2 3,4</coordinates></Point>",
            "<Point><coordinates>1,2</coordinates><coordinates></coordinates></Point>",
            "<Point><coordinates>1,2</coordinates><foo/></Point>",
            "<Point><coordinates>NaN,2</coordinates></Point>",
            "<LineString><coordinates>0,0 inf,1</coordinates></LineString>",
            "<Polygon><innerBoundaryIs><LinearRing><coordinates>0,0 1,0 1,1 0,0</coordinates></LinearRing></innerBoundaryIs></Polygon>",
            "<Polygon><outerBoundaryIs><LineString><coordinates>0,0 1,0 1,1 0,0</coordinates></LineString></outerBoundaryIs></Polygon>",
            "<Polygon><outerBoundaryIs><LinearRing/></outerBoundaryIs><innerBoundaryIs><LinearRing><coordinates>0,0 1,0 1,1 0,0</coordinates></LinearRing></innerBoundaryIs></Polygon>",
            "<Document><Placemark><Point><coordinates>1</coordinates></Point></Placemark></Document>",
        ] {
            assert_eq!(parse_kml(value), None, "{value}");
        }
    }

    #[test]
    fn checks_whether_literals_conform_to_kml22() {
        let namespaces = r#"xmlns="http://www.opengis.net/kml/2.2" xmlns:gx="http://www.google.com/kml/ext/2.2""#;
        let point = |content: &str| format!("<Point {namespaces}>{content}</Point>");
        let line =
            |content: &str| format!("<LineString {namespaces}>{content}</LineString>");
        for value in [
            point(
                "<gx:altitudeMode>relativeToSeaFloor</gx:altitudeMode><coordinates>1,2,3</coordinates>",
            ),
            point(
                "<extrude> true </extrude><altitudeMode>absolute</altitudeMode><coordinates>1,2</coordinates>",
            ),
            line(
                "<tessellate>1</tessellate><coordinates>0,0 1,1,5</coordinates><gx:drawOrder>2</gx:drawOrder><gx:altitudeOffset>1.5</gx:altitudeOffset>",
            ),
            format!(
                r#"<Point id="p" xsi:schemaLocation="x" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" {namespaces}/>"#
            ),
            kml("POLYGON ((0 0, 1 0, 1 1, 0 0), (0 0, 1 0, 1 1, 0 0))"),
            kml("GEOMETRYCOLLECTION (POINT EMPTY, MULTIPOINT ((1 2)))"),
        ] {
            assert!(conforms(&value), "{value}");
        }
        for value in [
            // The order of the schema
            point("<coordinates>1,2</coordinates><extrude>1</extrude>").as_str(),
            point("<extrude>1</extrude><extrude>1</extrude><coordinates>1,2</coordinates>").as_str(),
            line("<gx:drawOrder>2</gx:drawOrder><coordinates>0,0 1,1</coordinates>").as_str(),
            // Properties that the geometry does not have
            point("<tessellate>1</tessellate><coordinates>1,2</coordinates>").as_str(),
            point("<coordinates>1,2</coordinates><gx:drawOrder>2</gx:drawOrder>").as_str(),
            // Invalid values
            point("<extrude>maybe</extrude><coordinates>1,2</coordinates>").as_str(),
            point("<altitudeMode>relativeToSeaFloor</altitudeMode><coordinates>1,2</coordinates>").as_str(),
            line("<coordinates>0,0 1,1</coordinates><gx:drawOrder>1.5</gx:drawOrder>").as_str(),
            // Whitespace in a tuple
            point("<coordinates>1, 2</coordinates>").as_str(),
            point("<coordinates>1 ,2</coordinates>").as_str(),
            // Extensions in the KML namespace
            line("<coordinates>0,0 1,1</coordinates><altitudeOffset>1</altitudeOffset>").as_str(),
            // Unknown attributes
            format!(r#"<Point foo="x" {namespaces}/>"#).as_str(),
            // Without the namespace
            "<Point><coordinates>1,2</coordinates></Point>",
            r#"<Point xmlns="http://www.opengis.net/kml/2.0"><coordinates>1,2</coordinates></Point>"#,
            // Containers
            r#"<Placemark xmlns="http://www.opengis.net/kml/2.2"><Point><coordinates>1,2</coordinates></Point></Placemark>"#,
            // Several rings in one inner boundary
            r#"<Polygon xmlns="http://www.opengis.net/kml/2.2"><outerBoundaryIs><LinearRing><coordinates>0,0 1,0 1,1 0,0</coordinates></LinearRing></outerBoundaryIs><innerBoundaryIs><LinearRing><coordinates>0,0 1,0 1,1 0,0</coordinates></LinearRing><LinearRing><coordinates>0,0 1,0 1,1 0,0</coordinates></LinearRing></innerBoundaryIs></Polygon>"#,
            "",
        ] {
            assert!(!conforms(value), "{value}");
        }
    }

    #[test]
    fn writes_kml() {
        assert_eq!(
            kml("POINT (1 2)"),
            r#"<Point xmlns="http://www.opengis.net/kml/2.2"><coordinates>1,2</coordinates></Point>"#
        );
        assert_eq!(
            kml("POLYGON Z ((0 0 1, 1 0 1, 1 1 1, 0 0 1), (0 0 2, 1 0 2, 1 1 2, 0 0 2))"),
            r#"<Polygon xmlns="http://www.opengis.net/kml/2.2"><outerBoundaryIs><LinearRing><coordinates>0,0,1 1,0,1 1,1,1 0,0,1</coordinates></LinearRing></outerBoundaryIs><innerBoundaryIs><LinearRing><coordinates>0,0,2 1,0,2 1,1,2 0,0,2</coordinates></LinearRing></innerBoundaryIs></Polygon>"#
        );
        assert_eq!(
            kml("MULTIPOINT ((1 2), EMPTY)"),
            r#"<MultiGeometry xmlns="http://www.opengis.net/kml/2.2"><Point><coordinates>1,2</coordinates></Point><Point/></MultiGeometry>"#
        );
        assert_eq!(
            kml("GEOMETRYCOLLECTION EMPTY"),
            r#"<MultiGeometry xmlns="http://www.opengis.net/kml/2.2"/>"#
        );
        // KML has no M values.
        assert!(write_kml(&mut String::new(), &wkt("POINT M (1 2 3)")).is_err());
    }

    #[test]
    fn reads_written_kml() {
        for value in [
            "POINT (1e300 -0.000000015)",
            "POINT EMPTY",
            "LINESTRING Z (0 0 1, 1 1 2)",
            "LINESTRING EMPTY",
            "POLYGON ((0 0, 1 0, 1 1, 0 0), (0 0, 1 0, 1 1, 0 0))",
            "POLYGON EMPTY",
            "GEOMETRYCOLLECTION (POINT (1 2), LINESTRING (0 0, 1 1), GEOMETRYCOLLECTION EMPTY)",
            "GEOMETRYCOLLECTION (POLYGON ((0 0, 1 0, 1 1, 0 0)))",
        ] {
            assert_eq!(parse_kml(&kml(value)), Some(wkt(value)), "{value}");
        }
        // Multi geometries become collections.
        assert_eq!(
            parse_kml(&kml("MULTILINESTRING ((0 0, 1 1), (2 2, 3 3))")),
            Some(wkt(
                "GEOMETRYCOLLECTION (LINESTRING (0 0, 1 1), LINESTRING (2 2, 3 3))"
            ))
        );
    }
}
