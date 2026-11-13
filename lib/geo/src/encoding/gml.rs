//! Parsing and writing of `geo:gmlLiteral` values.
//!
//! The parser supports the geometries of the GML 3.2 simple features profile:
//! - `Point`, `LineString`, `Polygon`, `MultiPoint`, `MultiCurve`, `MultiSurface`, and
//!   `MultiGeometry`.
//! - `Curve` with `LineStringSegment`, `Arc`, `ArcString`, `Circle`, and `CircleByCenterPoint`
//!   segments. Arcs are linearized, see [`MAX_ARC_STEP`] and [`MAX_ARC_POINTS`].
//! - `Surface` with `PolygonPatch` patches. A surface with several patches becomes a multi
//!   polygon, as the patches are not merged.
//! - `Ring` boundaries of polygons, which are composed of curves.
//!
//! It also accepts the GML 2 counterparts (`coordinates`, `outerBoundaryIs`, `MultiLineString`,
//! and `MultiPolygon`). Elements are matched by their local name, so any namespace is accepted.

use super::{is_crs84, write_number};
use geo_traits::{
    CoordTrait, Dimensions, GeometryCollectionTrait, GeometryTrait, GeometryType,
    LineStringTrait, MultiLineStringTrait, MultiPointTrait, MultiPolygonTrait,
    PointTrait, PolygonTrait,
};
use quick_xml::Reader;
use quick_xml::escape::{escape, resolve_xml_entity};
use quick_xml::events::{BytesStart, Event};
use std::f64::consts::{FRAC_PI_2, PI, TAU};
use std::fmt::{self, Write};
use wkt::Wkt;
use wkt::types::{
    Coord, Dimension, GeometryCollection, LineString, MultiLineString, MultiPoint,
    MultiPolygon, Point, Polygon,
};

/// The namespace of the written GML.
const GML_NAMESPACE: &str = "http://www.opengis.net/gml/3.2";

/// The maximum nesting depth of elements. Deeper literals are rejected, which bounds the
/// recursion when the element tree is traversed (and dropped).
const MAX_DEPTH: usize = 64;

/// The maximal angle between two consecutive points of a linearized arc, i.e., 32 segments per
/// quarter circle like the default of PostGIS' `ST_CurveToLine`.
const MAX_ARC_STEP: f64 = FRAC_PI_2 / 32.0;

/// The maximum number of points that the arcs of a literal are linearized into (about 48 MB).
/// Literals with more are rejected, as an arc becomes up to 129 points regardless of its size, so
/// many small arcs would otherwise take hundreds of times the size of the literal.
const MAX_ARC_POINTS: usize = 1_000_000;

/// The radius in metres of the sphere on which a nautical mile is an arc minute.
const EARTH_RADIUS: f64 = 360.0 * 60.0 * 1852.0 / TAU;

/// Properties that any GML object may have. They do not describe the geometry and are skipped.
const GML_OBJECT_PROPERTIES: [&str; 5] = [
    "metaDataProperty",
    "description",
    "descriptionReference",
    "identifier",
    "name",
];

/// Parses the lexical form of a `geo:gmlLiteral`. An empty literal is an empty geometry.
///
/// Literals whose arcs would be linearized into more than [`MAX_ARC_POINTS`] points are rejected.
///
/// TODO: Only accepts the CRS84 coordinate reference system (need fix to support other coordinate
/// systems). A missing `srsName` defaults to CRS84.
pub fn parse_gml(lexical: &str) -> Option<Wkt<f64>> {
    let lexical = lexical.trim();
    if lexical.is_empty() {
        return Some(Wkt::GeometryCollection(GeometryCollection::empty(
            Dimension::XY,
        )));
    }

    let root = Element::parse(lexical)?;
    if !root.uses_only_crs84() {
        return None;
    }
    let mut budget = MAX_ARC_POINTS;
    parse_geometry(&root, None, &mut budget)
}

/// Writes the geometry as a GML 3.2 element in the given coordinate reference system.
///
/// As GML 3.2 requires them, the geometry elements get the `gml:id`s `g0`, `g1`, ... in document
/// order. Fails for geometries with M values, which GML cannot represent, and for non-finite
/// coordinates.
pub(super) fn write_gml(
    out: &mut impl Write,
    geometry: &impl GeometryTrait<T = f64>,
    srs_name: &str,
) -> fmt::Result {
    let dimension = match geometry.dim() {
        Dimensions::Xy => 2,
        Dimensions::Xyz => 3,
        _ => return Err(fmt::Error),
    };
    GmlWriter {
        out,
        srs_name: Some(srs_name),
        dimension,
        next_id: 0,
    }
    .geometry(geometry)
}

/// A minimal XML element tree.
struct Element {
    /// The local name of the element (namespace prefixes are ignored).
    name: String,
    /// The attributes, keyed by their qualified name. The GML attributes (e.g., `srsName`) are
    /// unprefixed, so namespace declarations and attributes of other namespaces never match them.
    attributes: Vec<(String, String)>,
    /// The character data, with references resolved. Comments do not separate it.
    text: String,
    children: Vec<Element>,
}

impl Element {
    /// Parses a document with a single root element.
    fn parse(input: &str) -> Option<Element> {
        // The text is not trimmed, as trimming each piece would join the values around a comment.
        let mut reader = Reader::from_str(input);

        let mut stack: Vec<Element> = Vec::new();
        let mut root = None;
        loop {
            let element = match reader.read_event().ok()? {
                Event::Start(start) => {
                    if stack.len() >= MAX_DEPTH {
                        return None;
                    }
                    stack.push(Element::from_start(&reader, &start)?);
                    continue;
                }
                Event::Empty(start) => Element::from_start(&reader, &start)?,
                Event::End(_) => stack.pop()?,
                Event::Text(text) => {
                    let text = text.decode().ok()?;
                    match stack.last_mut() {
                        Some(parent) => parent.text.push_str(&text),
                        // Only whitespace may surround the root element.
                        None if text.trim().is_empty() => {}
                        None => return None,
                    }
                    continue;
                }
                Event::CData(data) => {
                    stack.last_mut()?.text.push_str(&data.decode().ok()?);
                    continue;
                }
                Event::GeneralRef(reference) => {
                    // Character references and the predefined entities. Entities declared in a
                    // DTD are not supported.
                    let parent = stack.last_mut()?;
                    match reference.resolve_char_ref().ok()? {
                        Some(char) => parent.text.push(char),
                        None => parent
                            .text
                            .push_str(resolve_xml_entity(&reference.decode().ok()?)?),
                    }
                    continue;
                }
                Event::Eof => break,
                _ => continue,
            };

            match stack.last_mut() {
                Some(parent) => parent.children.push(element),
                None if root.is_none() => root = Some(element),
                None => return None,
            }
        }

        if !stack.is_empty() {
            return None;
        }
        root
    }

    fn from_start(reader: &Reader<&[u8]>, start: &BytesStart<'_>) -> Option<Element> {
        let name = std::str::from_utf8(start.local_name().as_ref())
            .ok()?
            .to_owned();
        let attributes = start
            .attributes()
            .map(|attribute| {
                let attribute = attribute.ok()?;
                let key = std::str::from_utf8(attribute.key.as_ref()).ok()?.to_owned();
                let value = attribute
                    .decode_and_unescape_value(reader.decoder())
                    .ok()?
                    .into_owned();
                Some((key, value))
            })
            .collect::<Option<Vec<_>>>()?;

        Some(Element {
            name,
            attributes,
            text: String::new(),
            children: Vec::new(),
        })
    }

    fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    /// Returns false if the element or one of its descendants references a CRS other than CRS84.
    fn uses_only_crs84(&self) -> bool {
        // Surrounding whitespace is not part of a URI attribute.
        self.attribute("srsName")
            .is_none_or(|srs_name| is_crs84(srs_name.trim()))
            && self.children.iter().all(Element::uses_only_crs84)
    }

    /// Returns the declared `srsDimension` of the element, or the `inherited` one if it has none.
    /// `None` is returned for an invalid `srsDimension` and `Some(None)` if no dimension is
    /// declared.
    fn srs_dimension(&self, inherited: Option<usize>) -> Option<Option<usize>> {
        match self.attribute("srsDimension") {
            Some(value) => value
                .trim()
                .parse()
                .ok()
                .filter(|d| matches!(d, 2 | 3))
                .map(Some),
            None => Some(inherited),
        }
    }

    /// Returns the child elements, or `None` if the element also contains text.
    fn element_content(&self) -> Option<&[Element]> {
        self.text
            .trim()
            .is_empty()
            .then_some(self.children.as_slice())
    }

    /// Returns the text, or `None` if the element also contains child elements.
    fn text_content(&self) -> Option<&str> {
        self.children.is_empty().then_some(self.text.as_str())
    }

    /// Returns the children, skipping the GML object properties (e.g., `gml:name`), or `None` if
    /// the element also contains text.
    fn geometry_children(&self) -> Option<impl Iterator<Item = &Element>> {
        let children = self.element_content()?.iter();
        Some(
            children
                .filter(|child| !GML_OBJECT_PROPERTIES.contains(&child.name.as_str())),
        )
    }
}

/// Parses a geometry. The `dimension` is the inherited `srsDimension`, or `None` if no dimension
/// is declared. The `budget` is the number of points that arcs may still be linearized into.
fn parse_geometry(
    element: &Element,
    dimension: Option<usize>,
    budget: &mut usize,
) -> Option<Wkt<f64>> {
    let dimension = element.srs_dimension(dimension)?;
    let geometry = match element.name.as_str() {
        "Point" => Wkt::Point(parse_point(element, dimension)?),
        "LineString" | "Curve" => {
            Wkt::LineString(parse_curve(element, dimension, budget)?)
        }
        "Polygon" => Wkt::Polygon(parse_polygon(element, dimension, budget)?),
        "Surface" => {
            let mut polygons = parse_surface(element, dimension, budget)?;
            match polygons.len() {
                0 => Wkt::Polygon(Polygon::empty(wkt_dimension(dimension))),
                1 => Wkt::Polygon(polygons.pop()?),
                _ => {
                    let dim = common_dimension(
                        polygons.iter().map(Polygon::dimension),
                        dimension,
                    )?;
                    Wkt::MultiPolygon(MultiPolygon::new(polygons, dim))
                }
            }
        }
        "MultiPoint" => {
            let points =
                parse_members(element, &["pointMember", "pointMembers"], |member| {
                    parse_point(named(member, "Point")?, dimension)
                })?;
            let dim = common_dimension(points.iter().map(Point::dimension), dimension)?;
            Wkt::MultiPoint(MultiPoint::new(points, dim))
        }
        "MultiCurve" | "MultiLineString" => {
            let line_strings = parse_members(
                element,
                &["curveMember", "curveMembers", "lineStringMember"],
                |member| parse_curve(member, dimension, budget),
            )?;
            let dim = common_dimension(
                line_strings.iter().map(LineString::dimension),
                dimension,
            )?;
            Wkt::MultiLineString(MultiLineString::new(line_strings, dim))
        }
        "MultiSurface" | "MultiPolygon" => {
            let polygons = parse_members(
                element,
                &["surfaceMember", "surfaceMembers", "polygonMember"],
                |member| match member.name.as_str() {
                    "Polygon" => Some(vec![parse_polygon(member, dimension, budget)?]),
                    "Surface" => parse_surface(member, dimension, budget),
                    _ => None,
                },
            )?
            .into_iter()
            .flatten()
            .collect::<Vec<_>>();
            let dim =
                common_dimension(polygons.iter().map(Polygon::dimension), dimension)?;
            Wkt::MultiPolygon(MultiPolygon::new(polygons, dim))
        }
        "MultiGeometry" => {
            let geometries = parse_members(
                element,
                &["geometryMember", "geometryMembers"],
                |member| parse_geometry(member, dimension, budget),
            )?;
            let dim = common_dimension(geometries.iter().map(Wkt::dimension), dimension)?;
            Wkt::GeometryCollection(GeometryCollection::new(geometries, dim))
        }
        _ => return None,
    };
    Some(geometry)
}

fn parse_point(element: &Element, dimension: Option<usize>) -> Option<Point<f64>> {
    let dimension = element.srs_dimension(dimension)?;
    match parse_positions(element, dimension)?.as_slice() {
        [] => Some(Point::empty(wkt_dimension(dimension))),
        [coord] => Some(Point::from_coord(*coord)),
        _ => None,
    }
}

/// Parses a `LineString` or a `LinearRing`.
fn parse_line_string(
    element: &Element,
    dimension: Option<usize>,
) -> Option<LineString<f64>> {
    let dimension = element.srs_dimension(dimension)?;
    let coords = parse_positions(element, dimension)?;
    let dim = common_dimension(coords.iter().map(Coord::dimension), dimension)?;
    Some(LineString::new(coords, dim))
}

/// Parses a `Polygon`. A polygon without an exterior ring is empty.
fn parse_polygon(
    element: &Element,
    dimension: Option<usize>,
    budget: &mut usize,
) -> Option<Polygon<f64>> {
    let dimension = element.srs_dimension(dimension)?;
    let mut rings = Vec::new();
    for child in element.geometry_children()? {
        let is_exterior = matches!(child.name.as_str(), "exterior" | "outerBoundaryIs");
        let is_interior = matches!(child.name.as_str(), "interior" | "innerBoundaryIs");
        // The exterior ring must come first, followed by the interior rings.
        if !(is_exterior && rings.is_empty() || is_interior && !rings.is_empty()) {
            return None;
        }

        let [ring] = child.element_content()? else {
            return None;
        };
        rings.push(match ring.name.as_str() {
            "LinearRing" => parse_line_string(ring, dimension)?,
            "Ring" => parse_ring(ring, dimension, budget)?,
            _ => return None,
        });
    }

    let dim = common_dimension(rings.iter().map(LineString::dimension), dimension)?;
    Some(Polygon::new(rings, dim))
}

/// Parses a `Ring`, i.e., a closed sequence of connected curves.
fn parse_ring(
    element: &Element,
    dimension: Option<usize>,
    budget: &mut usize,
) -> Option<LineString<f64>> {
    let dimension = element.srs_dimension(dimension)?;
    let mut coords = Vec::new();
    for child in element.geometry_children()? {
        let [curve] = named(child, "curveMember")?.element_content()? else {
            return None;
        };
        let (curve, _) = parse_curve(curve, dimension, budget)?.into_inner();
        append_connected(&mut coords, curve)?;
    }
    if coords.is_empty() || coords.first() != coords.last() {
        return None;
    }

    let dim = common_dimension(coords.iter().map(Coord::dimension), dimension)?;
    Some(LineString::new(coords, dim))
}

/// Parses the `PolygonPatch`es of a `Surface` as polygons.
fn parse_surface(
    element: &Element,
    dimension: Option<usize>,
    budget: &mut usize,
) -> Option<Vec<Polygon<f64>>> {
    let dimension = element.srs_dimension(dimension)?;
    let mut children = element.geometry_children()?;
    let Some(patches) = children.next() else {
        return Some(Vec::new());
    };
    if children.next().is_some() {
        return None;
    }

    named(patches, "patches")?
        .element_content()?
        .iter()
        .map(|patch| parse_polygon(named(patch, "PolygonPatch")?, dimension, budget))
        .collect()
}

/// Parses a `LineString` or a `Curve`. The segments of a curve must be connected.
fn parse_curve(
    element: &Element,
    dimension: Option<usize>,
    budget: &mut usize,
) -> Option<LineString<f64>> {
    if element.name == "LineString" {
        return parse_line_string(element, dimension);
    }

    let dimension = named(element, "Curve")?.srs_dimension(dimension)?;
    let mut coords = Vec::new();
    let mut children = element.geometry_children()?;
    if let Some(segments) = children.next() {
        if children.next().is_some() {
            return None;
        }
        for segment in named(segments, "segments")?.element_content()? {
            append_connected(&mut coords, parse_segment(segment, dimension, budget)?)?;
        }
    }

    let dim = common_dimension(coords.iter().map(Coord::dimension), dimension)?;
    Some(LineString::new(coords, dim))
}

/// Parses the positions of a curve segment. Arcs are linearized.
fn parse_segment(
    element: &Element,
    dimension: Option<usize>,
    budget: &mut usize,
) -> Option<Vec<Coord<f64>>> {
    let dimension = element.srs_dimension(dimension)?;
    match element.name.as_str() {
        "LineStringSegment" => {
            let coords = parse_positions(element, dimension)?;
            (coords.len() >= 2).then_some(coords)
        }
        "Arc" | "ArcString" => {
            // An arc string consists of arcs that share their end points.
            let points = parse_control_points(element, dimension)?;
            let num_arcs = points.len().saturating_sub(1) / 2;
            if num_arcs == 0
                || points.len() != 2 * num_arcs + 1
                || element.name == "Arc" && num_arcs != 1
            {
                return None;
            }

            let mut coords = vec![points[0]];
            for arc in points.windows(3).step_by(2) {
                let arc = linearize_arc(arc[0], arc[1], arc[2], budget)?;
                coords.extend(arc.into_iter().skip(1));
            }
            Some(coords)
        }
        "Circle" => {
            let points = parse_control_points(element, dimension)?;
            let [start, mid, end] = points[..] else {
                return None;
            };
            linearize_circle(start, mid, end, budget)
        }
        "CircleByCenterPoint" => parse_circle_by_center_point(element, dimension, budget),
        _ => None,
    }
}

/// Parses the control points of an arc or a circle. The linearized curve does not contain all of
/// them, so their dimension is checked here.
fn parse_control_points(
    element: &Element,
    dimension: Option<usize>,
) -> Option<Vec<Coord<f64>>> {
    let points = parse_positions(element, dimension)?;
    common_dimension(points.iter().map(Coord::dimension), dimension)?;
    Some(points)
}

/// Appends the positions of the next part of a curve, which must start where the curve ends.
fn append_connected(coords: &mut Vec<Coord<f64>>, next: Vec<Coord<f64>>) -> Option<()> {
    let mut next = next.into_iter();
    if let Some(last) = coords.last()
        && next.next()? != *last
    {
        return None;
    }
    coords.extend(next);
    Some(())
}

/// Linearizes the arc from `start` through `mid` to `end`. The arc lies in the coordinate space,
/// and Z values are interpolated linearly along the arc. Collinear points form a straight line.
/// Returns `None` if the arc exceeds the `budget`.
fn linearize_arc(
    start: Coord<f64>,
    mid: Coord<f64>,
    end: Coord<f64>,
    budget: &mut usize,
) -> Option<Vec<Coord<f64>>> {
    if start == end && start != mid {
        // An arc that ends at its start is the circle whose diameter is the chord to `mid`.
        let center = ((start.x + mid.x) / 2.0, (start.y + mid.y) / 2.0);
        let controls = [(0.0, start.z), (PI, mid.z), (TAU, end.z)];
        return linearize(center, start, end, TAU, &controls, budget);
    }

    let Some((center, counterclockwise)) = circumcircle(&start, &mid, &end) else {
        return Some(vec![start, mid, end]);
    };
    let (to_mid, to_end) = angles_along(center, counterclockwise, &start, &mid, &end);
    let sweep = if counterclockwise { to_end } else { -to_end };
    let controls = [(0.0, start.z), (to_mid, mid.z), (to_end, end.z)];
    linearize(center, start, end, sweep, &controls, budget)
}

/// Linearizes the circle through the three points, which starts and ends at `start`. Returns
/// `None` if the points are collinear or the circle exceeds the `budget`.
fn linearize_circle(
    start: Coord<f64>,
    mid: Coord<f64>,
    end: Coord<f64>,
    budget: &mut usize,
) -> Option<Vec<Coord<f64>>> {
    let (center, counterclockwise) = circumcircle(&start, &mid, &end)?;
    let (to_mid, to_end) = angles_along(center, counterclockwise, &start, &mid, &end);
    let sweep = if counterclockwise { TAU } else { -TAU };
    let controls = [
        (0.0, start.z),
        (to_mid, mid.z),
        (to_end, end.z),
        (TAU, start.z),
    ];
    linearize(center, start, start, sweep, &controls, budget)
}

/// Returns the center of the circle through the three points and whether the points are ordered
/// counterclockwise on it, or `None` if the points are (nearly) collinear.
fn circumcircle(
    p0: &Coord<f64>,
    p1: &Coord<f64>,
    p2: &Coord<f64>,
) -> Option<((f64, f64), bool)> {
    let (bx, by) = (p1.x - p0.x, p1.y - p0.y);
    let (cx, cy) = (p2.x - p0.x, p2.y - p0.y);
    let cross = bx * cy - by * cx;
    // The circle through nearly collinear points is huge and numerically unstable, while the arc
    // barely deviates from a straight line.
    if !cross.is_finite() || cross.abs() <= 1e-9 * bx.hypot(by) * cx.hypot(cy) {
        return None;
    }

    let (b2, c2) = (bx * bx + by * by, cx * cx + cy * cy);
    let d = 2.0 * cross;
    let center = (
        p0.x + (cy * b2 - by * c2) / d,
        p0.y + (bx * c2 - cx * b2) / d,
    );
    Some((center, cross > 0.0))
}

/// Returns the angles from `start` to `mid` and to `end` around the `center`, measured in the
/// direction of the arc.
fn angles_along(
    center: (f64, f64),
    counterclockwise: bool,
    start: &Coord<f64>,
    mid: &Coord<f64>,
    end: &Coord<f64>,
) -> (f64, f64) {
    let start_angle = angle(center, start);
    let along = |point: &Coord<f64>| {
        let delta = angle(center, point) - start_angle;
        (if counterclockwise { delta } else { -delta }).rem_euclid(TAU)
    };
    (along(mid), along(end))
}

/// Returns the angle of the `point` around the `center`.
fn angle(center: (f64, f64), point: &Coord<f64>) -> f64 {
    (point.y - center.1).atan2(point.x - center.0)
}

/// Returns the positions of the arc around the `center` from `start` to `end`, which sweeps the
/// given angle (counterclockwise if positive). The Z values are interpolated between the
/// `controls`, which are pairs of an angle along the arc and a Z value. Returns `None` if the
/// positions exceed the `budget`, which is reduced by their number otherwise.
fn linearize(
    center: (f64, f64),
    start: Coord<f64>,
    end: Coord<f64>,
    sweep: f64,
    controls: &[(f64, Option<f64>)],
    budget: &mut usize,
) -> Option<Vec<Coord<f64>>> {
    let radius = (start.x - center.0).hypot(start.y - center.1);
    let start_angle = angle(center, &start);
    // The tolerance prevents an extra step due to rounding errors.
    let steps = (sweep.abs() / MAX_ARC_STEP - 1e-9).ceil().max(1.0) as usize;
    *budget = budget.checked_sub(steps + 1)?;

    let mut coords = Vec::with_capacity(steps + 1);
    coords.push(start);
    for step in 1..steps {
        let fraction = step as f64 / steps as f64;
        let point_angle = start_angle + sweep * fraction;
        coords.push(Coord {
            x: center.0 + radius * point_angle.cos(),
            y: center.1 + radius * point_angle.sin(),
            z: interpolate_z(sweep.abs() * fraction, controls),
            m: None,
        });
    }
    coords.push(end);
    Some(coords)
}

/// Interpolates linearly between the Z values of the `controls`, which are pairs of an angle along
/// the arc and a Z value. Returns `None` for two-dimensional arcs.
fn interpolate_z(progress: f64, controls: &[(f64, Option<f64>)]) -> Option<f64> {
    let index = controls[1..controls.len() - 1]
        .iter()
        .take_while(|(control_angle, _)| *control_angle < progress)
        .count();
    let ((a0, z0), (a1, z1)) = (controls[index], controls[index + 1]);
    let (z0, z1) = (z0?, z1?);
    let fraction = if a1 > a0 {
        ((progress - a0) / (a1 - a0)).clamp(0.0, 1.0)
    } else {
        0.0
    };
    Some(z0 + (z1 - z0) * fraction)
}

/// The radius of a `CircleByCenterPoint`.
enum Radius {
    /// A radius in degrees, the unit of the coordinates.
    Degrees(f64),
    /// A radius in metres along the surface of the Earth.
    Metres(f64),
}

/// Parses a `CircleByCenterPoint`. A radius in an angular unit describes a circle in the
/// coordinate space. A radius in a unit of length describes a geodesic circle on the sphere with
/// the [`EARTH_RADIUS`], which relies on the coordinates being CRS84 longitudes and latitudes. The
/// optional `startAngle` and `endAngle` only move the start of a full circle, so they are ignored.
fn parse_circle_by_center_point(
    element: &Element,
    dimension: Option<usize>,
    budget: &mut usize,
) -> Option<Vec<Coord<f64>>> {
    let mut positions = Vec::new();
    let mut radius = None;
    for child in element.element_content()? {
        match child.name.as_str() {
            "radius" if radius.is_none() => radius = Some(parse_radius(child)?),
            "startAngle" | "endAngle" => {}
            _ => append_positions(&mut positions, child, dimension)?,
        }
    }
    let (&[center], Some(radius)) = (positions.as_slice(), radius) else {
        return None;
    };

    let steps = (TAU / MAX_ARC_STEP).ceil() as usize;
    *budget = budget.checked_sub(steps + 1)?;
    let mut coords = (0..steps)
        .map(|step| {
            let point_angle = TAU * step as f64 / steps as f64;
            let (x, y) = match radius {
                Radius::Degrees(radius) => (
                    center.x + radius * point_angle.cos(),
                    center.y + radius * point_angle.sin(),
                ),
                // Bearings are measured clockwise from north.
                Radius::Metres(radius) => {
                    destination(center.x, center.y, radius, FRAC_PI_2 - point_angle)
                }
            };
            Coord {
                x,
                y,
                z: center.z,
                m: None,
            }
        })
        .collect::<Vec<_>>();
    coords.push(coords[0]);
    Some(coords)
}

/// Parses the `radius` of a circle, whose unit is given by the `uom` attribute.
fn parse_radius(element: &Element) -> Option<Radius> {
    let value = element
        .text_content()?
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite() && *value > 0.0)?;
    let radius = match unit_size(element.attribute("uom")?.trim())? {
        Radius::Degrees(degrees) => Radius::Degrees(value * degrees),
        Radius::Metres(metres) => Radius::Metres(value * metres),
    };
    Some(radius)
}

/// Returns the size of one `uom` in degrees or metres.
fn unit_size(uom: &str) -> Option<Radius> {
    let size = match unit_name(uom)? {
        "metre" | "meter" => Radius::Metres(1.0),
        "kilometre" | "kilometer" => Radius::Metres(1000.0),
        "centimetre" | "centimeter" => Radius::Metres(0.01),
        "millimetre" | "millimeter" => Radius::Metres(0.001),
        "mile" | "statuteMile" => Radius::Metres(1609.344),
        "yard" => Radius::Metres(0.9144),
        "foot" => Radius::Metres(0.3048),
        "inch" => Radius::Metres(0.0254),
        "surveyFootUS" => Radius::Metres(1200.0 / 3937.0),
        "nauticalMile" => Radius::Metres(1852.0),
        "degree" => Radius::Degrees(1.0),
        "minute" => Radius::Degrees(1.0 / 60.0),
        "second" => Radius::Degrees(1.0 / 3600.0),
        "grad" => Radius::Degrees(0.9),
        "radian" => Radius::Degrees(180.0 / PI),
        "microRadian" => Radius::Degrees(180.0 / PI * 1e-6),
        _ => return None,
    };
    Some(size)
}

/// Returns the name of the OGC unit that `uom` identifies. The identifiers are those of Apache
/// Jena's GeoSPARQL implementation (the OGC units of GeoSPARQL and the EPSG units) and the
/// abbreviations of GDAL, which are case-insensitive. Like in GDAL and aviation data, `nm` is a
/// nautical mile, although it is a nanometre in UCUM.
fn unit_name(uom: &str) -> Option<&str> {
    if let Some(name) = uom.strip_prefix("http://www.opengis.net/def/uom/OGC/1.0/") {
        return Some(name);
    }

    let epsg_code = uom
        .strip_prefix("urn:ogc:def:uom:EPSG::")
        .or_else(|| uom.strip_prefix("http://www.opengis.net/def/uom/EPSG/0/"));
    let name = match epsg_code {
        Some("9001") => "metre",
        Some("9036") => "kilometre",
        Some("1033") => "centimetre",
        Some("1025") => "millimetre",
        Some("9093") => "statuteMile",
        Some("9096") => "yard",
        Some("9002") => "foot",
        Some("9003") => "surveyFootUS",
        Some("9030") => "nauticalMile",
        Some("9102") => "degree",
        Some("9103") => "minute",
        Some("9104") => "second",
        Some("9105") => "grad",
        Some("9101") => "radian",
        Some("9109") => "microRadian",
        Some(_) => return None,
        None => match uom.to_ascii_lowercase().as_str() {
            "m" => "metre",
            "km" => "kilometre",
            "mi" => "statuteMile",
            "ft" => "foot",
            "nm" | "[nmi_i]" => "nauticalMile",
            "deg" => "degree",
            _ => return None,
        },
    };
    Some(name)
}

/// Returns the longitude and latitude (in degrees) that are reached by travelling the `distance`
/// (in metres) from the given longitude and latitude along a great circle with the given `bearing`
/// (in radians, clockwise from north).
fn destination(longitude: f64, latitude: f64, distance: f64, bearing: f64) -> (f64, f64) {
    let (longitude, latitude) = (longitude.to_radians(), latitude.to_radians());
    let delta = distance / EARTH_RADIUS;
    let sin_latitude = (latitude.sin() * delta.cos()
        + latitude.cos() * delta.sin() * bearing.cos())
    .clamp(-1.0, 1.0);
    let longitude = longitude
        + (bearing.sin() * delta.sin() * latitude.cos())
            .atan2(delta.cos() - latitude.sin() * sin_latitude);
    (longitude.to_degrees(), sin_latitude.asin().to_degrees())
}

/// Parses the members of a multi geometry, which are wrapped in one of the `member_names`
/// properties.
fn parse_members<T>(
    element: &Element,
    member_names: &[&str],
    mut parse_member: impl FnMut(&Element) -> Option<T>,
) -> Option<Vec<T>> {
    let mut members = Vec::new();
    for child in element.geometry_children()? {
        let content = child.element_content()?;
        // Members referenced via xlink:href (i.e., without children) are not supported.
        if !member_names.contains(&child.name.as_str()) || content.is_empty() {
            return None;
        }
        for member in content {
            members.push(parse_member(member)?);
        }
    }
    Some(members)
}

/// Parses the positions of a `Point`, a `LineString`, a `LinearRing`, or a curve segment.
fn parse_positions(
    element: &Element,
    dimension: Option<usize>,
) -> Option<Vec<Coord<f64>>> {
    let mut coords = Vec::new();
    for child in element.geometry_children()? {
        append_positions(&mut coords, child, dimension)?;
    }
    Some(coords)
}

/// Appends the positions of a `pos`, `posList`, or `coordinates` element. Returns `None` for other
/// elements.
fn append_positions(
    coords: &mut Vec<Coord<f64>>,
    element: &Element,
    dimension: Option<usize>,
) -> Option<()> {
    match element.name.as_str() {
        "posList" => coords.extend(parse_pos_list(element, dimension)?),
        "pos" => coords.extend(parse_pos(element, dimension)?),
        "coordinates" => coords.extend(parse_coordinates(element, dimension)?),
        _ => return None,
    }
    Some(())
}

/// Parses a `pos` element. Without a declared dimension, the dimension is given by its number of
/// values.
fn parse_pos(element: &Element, dimension: Option<usize>) -> Option<Option<Coord<f64>>> {
    let dimension = element.srs_dimension(dimension)?;
    let values = parse_numbers(element.text_content()?)?;
    if values.is_empty() {
        return Some(None);
    }
    if dimension.is_some_and(|dimension| values.len() != dimension) {
        return None;
    }
    coord(&values).map(Some)
}

/// Parses a `posList` element. Without a declared dimension, the positions are two-dimensional.
fn parse_pos_list(
    element: &Element,
    dimension: Option<usize>,
) -> Option<Vec<Coord<f64>>> {
    let dimension = element.srs_dimension(dimension)?.unwrap_or(2);
    let values = parse_numbers(element.text_content()?)?;
    if values.len() % dimension != 0 {
        return None;
    }
    values.chunks(dimension).map(coord).collect()
}

/// Parses a GML 2 `coordinates` element. Only the default separators are supported. Without a
/// declared dimension, the dimension of a tuple is given by its number of values.
fn parse_coordinates(
    element: &Element,
    dimension: Option<usize>,
) -> Option<Vec<Coord<f64>>> {
    let uses_default_separators = element.attribute("cs").is_none_or(|cs| cs == ",")
        && element
            .attribute("ts")
            .is_none_or(|ts| ts.trim().is_empty())
        && element
            .attribute("decimal")
            .is_none_or(|decimal| decimal == ".");
    if !uses_default_separators {
        return None;
    }

    element
        .text_content()?
        .split_whitespace()
        .map(|tuple| {
            let values = tuple
                .split(',')
                .map(|value| value.parse().ok())
                .collect::<Option<Vec<f64>>>()?;
            if dimension.is_some_and(|dimension| values.len() != dimension) {
                return None;
            }
            coord(&values)
        })
        .collect()
}

fn parse_numbers(text: &str) -> Option<Vec<f64>> {
    text.split_whitespace()
        .map(|value| value.parse().ok())
        .collect()
}

/// Creates a coordinate from two (XY) or three (XYZ) values.
fn coord(values: &[f64]) -> Option<Coord<f64>> {
    match *values {
        [x, y] => Some(Coord {
            x,
            y,
            z: None,
            m: None,
        }),
        [x, y, z] => Some(Coord {
            x,
            y,
            z: Some(z),
            m: None,
        }),
        _ => None,
    }
}

/// Returns the element if it has the given local name.
fn named<'a>(element: &'a Element, name: &str) -> Option<&'a Element> {
    (element.name == name).then_some(element)
}

/// Returns the dimension shared by all `parts`, or the one given by `dimension` if there are none.
fn common_dimension(
    parts: impl IntoIterator<Item = Dimension>,
    dimension: Option<usize>,
) -> Option<Dimension> {
    let mut parts = parts.into_iter();
    match parts.next() {
        None => Some(wkt_dimension(dimension)),
        Some(first) => parts.all(|d| d == first).then_some(first),
    }
}

/// Returns the WKT dimension of an empty geometry. Without a declared dimension, it is XY.
fn wkt_dimension(dimension: Option<usize>) -> Dimension {
    match dimension {
        Some(3) => Dimension::XYZ,
        _ => Dimension::XY,
    }
}

/// Writes geometries as GML elements.
struct GmlWriter<'a, W> {
    out: &'a mut W,
    /// The `srsName` of the root element, which is taken when the root element is written.
    srs_name: Option<&'a str>,
    /// The number of values per position (2 or 3).
    dimension: usize,
    /// The number of the next `gml:id`.
    next_id: usize,
}

impl<W: Write> GmlWriter<'_, W> {
    fn geometry(&mut self, geometry: &impl GeometryTrait<T = f64>) -> fmt::Result {
        match geometry.as_type() {
            GeometryType::Point(point) => self.point(point),
            GeometryType::LineString(line_string) => self.line_string(line_string),
            GeometryType::Polygon(polygon) => self.polygon(polygon),
            GeometryType::MultiPoint(multi_point) => {
                self.start("MultiPoint")?;
                for point in multi_point.points() {
                    self.member("pointMember", |writer| writer.point(&point))?;
                }
                self.end("MultiPoint")
            }
            GeometryType::MultiLineString(multi_line_string) => {
                self.start("MultiCurve")?;
                for line_string in multi_line_string.line_strings() {
                    self.member("curveMember", |writer| {
                        writer.line_string(&line_string)
                    })?;
                }
                self.end("MultiCurve")
            }
            GeometryType::MultiPolygon(multi_polygon) => {
                self.start("MultiSurface")?;
                for polygon in multi_polygon.polygons() {
                    self.member("surfaceMember", |writer| writer.polygon(&polygon))?;
                }
                self.end("MultiSurface")
            }
            GeometryType::GeometryCollection(collection) => {
                self.start("MultiGeometry")?;
                for geometry in collection.geometries() {
                    self.member("geometryMember", |writer| writer.geometry(&geometry))?;
                }
                self.end("MultiGeometry")
            }
            // Not produced by the parsers or GeoArrow geometry arrays.
            GeometryType::Rect(_) | GeometryType::Triangle(_) | GeometryType::Line(_) => {
                Err(fmt::Error)
            }
        }
    }

    fn point(&mut self, point: &impl PointTrait<T = f64>) -> fmt::Result {
        self.start("Point")?;
        self.out.write_str("<gml:pos>")?;
        if let Some(coord) = point.coord() {
            self.coord(&coord)?;
        }
        self.out.write_str("</gml:pos>")?;
        self.end("Point")
    }

    fn line_string(
        &mut self,
        line_string: &impl LineStringTrait<T = f64>,
    ) -> fmt::Result {
        self.start("LineString")?;
        self.pos_list(line_string)?;
        self.end("LineString")
    }

    fn polygon(&mut self, polygon: &impl PolygonTrait<T = f64>) -> fmt::Result {
        self.start("Polygon")?;
        if let Some(exterior) = polygon.exterior() {
            self.out.write_str("<gml:exterior><gml:LinearRing>")?;
            self.pos_list(&exterior)?;
            self.out.write_str("</gml:LinearRing></gml:exterior>")?;
        }
        for interior in polygon.interiors() {
            self.out.write_str("<gml:interior><gml:LinearRing>")?;
            self.pos_list(&interior)?;
            self.out.write_str("</gml:LinearRing></gml:interior>")?;
        }
        self.end("Polygon")
    }

    /// Writes the start tag of a geometry element with a new `gml:id`. The root element also
    /// declares the namespace and the coordinate reference system.
    fn start(&mut self, name: &str) -> fmt::Result {
        write!(self.out, r#"<gml:{name} gml:id="g{}""#, self.next_id)?;
        self.next_id += 1;
        if let Some(srs_name) = self.srs_name.take() {
            write!(
                self.out,
                r#" xmlns:gml="{GML_NAMESPACE}" srsName="{}""#,
                escape(srs_name)
            )?;
            if self.dimension == 3 {
                self.out.write_str(r#" srsDimension="3""#)?;
            }
        }
        self.out.write_char('>')
    }

    fn end(&mut self, name: &str) -> fmt::Result {
        write!(self.out, "</gml:{name}>")
    }

    /// Writes a member property, e.g., `gml:pointMember`, around the member that `write` writes.
    fn member(
        &mut self,
        name: &str,
        write: impl FnOnce(&mut Self) -> fmt::Result,
    ) -> fmt::Result {
        write!(self.out, "<gml:{name}>")?;
        write(self)?;
        write!(self.out, "</gml:{name}>")
    }

    fn pos_list(&mut self, line_string: &impl LineStringTrait<T = f64>) -> fmt::Result {
        self.out.write_str("<gml:posList>")?;
        for (i, coord) in line_string.coords().enumerate() {
            if i > 0 {
                self.out.write_char(' ')?;
            }
            self.coord(&coord)?;
        }
        self.out.write_str("</gml:posList>")
    }

    fn coord(&mut self, coord: &impl CoordTrait<T = f64>) -> fmt::Result {
        write_number(self.out, coord.x())?;
        self.out.write_char(' ')?;
        write_number(self.out, coord.y())?;
        if self.dimension == 3 {
            self.out.write_char(' ')?;
            write_number(self.out, coord.nth(2).ok_or(fmt::Error)?)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::CRS84;
    use super::*;
    use std::str::FromStr;

    fn wkt(value: &str) -> Wkt<f64> {
        Wkt::from_str(value).unwrap()
    }

    fn gml(value: &str) -> String {
        let mut out = String::new();
        write_gml(&mut out, &wkt(value), CRS84).unwrap();
        out
    }

    fn parse_line(value: &str) -> LineString<f64> {
        match parse_gml(value) {
            Some(Wkt::LineString(line)) => line,
            other => panic!("Expected a line string, got {other:?}"),
        }
    }

    /// Asserts that all positions of the line lie on the circle around `center`.
    fn assert_on_circle(line: &LineString<f64>, center: (f64, f64), radius: f64) {
        for coord in line.coords() {
            let distance = (coord.x - center.0).hypot(coord.y - center.1);
            assert!((distance - radius).abs() < 1e-12, "{coord:?}");
        }
    }

    #[test]
    fn parses_point() {
        let point = r#"<gml:Point xmlns:gml="http://www.opengis.net/ont/gml" srsName="http://www.opengis.net/def/crs/OGC/1.3/CRS84"><gml:pos>-83.4 34.3</gml:pos></gml:Point>"#;
        assert_eq!(parse_gml(point), Some(wkt("POINT (-83.4 34.3)")));
    }

    #[test]
    fn parses_polygon_with_interior() {
        let polygon = r#"
            <gml:Polygon xmlns:gml="http://www.opengis.net/gml/3.2">
                <gml:name>Park</gml:name>
                <gml:exterior><gml:LinearRing>
                    <gml:posList>0 0 10 0 10 10 0 10 0 0</gml:posList>
                </gml:LinearRing></gml:exterior>
                <gml:interior><gml:LinearRing>
                    <gml:pos>1 1</gml:pos><gml:pos>2 1</gml:pos><gml:pos>2 2</gml:pos><gml:pos>1 1</gml:pos>
                </gml:LinearRing></gml:interior>
            </gml:Polygon>"#;
        assert_eq!(
            parse_gml(polygon),
            Some(wkt(
                "POLYGON ((0 0, 10 0, 10 10, 0 10, 0 0), (1 1, 2 1, 2 2, 1 1))"
            ))
        );
    }

    #[test]
    fn parses_gml2_coordinates() {
        let polygon = r#"<gml:Polygon xmlns:gml="http://www.opengis.net/gml"><gml:outerBoundaryIs><gml:LinearRing><gml:coordinates>-83.6,34.1 -83.2,34.1 -83.2,34.5 -83.6,34.1</gml:coordinates></gml:LinearRing></gml:outerBoundaryIs></gml:Polygon>"#;
        assert_eq!(
            parse_gml(polygon),
            Some(wkt(
                "POLYGON ((-83.6 34.1, -83.2 34.1, -83.2 34.5, -83.6 34.1))"
            ))
        );
    }

    #[test]
    fn parses_three_dimensional_geometries() {
        let line =
            r#"<LineString srsDimension="3"><posList>0 0 1 2 2 3</posList></LineString>"#;
        assert_eq!(parse_gml(line), Some(wkt("LINESTRING Z (0 0 1, 2 2 3)")));
        assert_eq!(
            parse_gml("<Point><pos>1 2 3</pos></Point>"),
            Some(wkt("POINT Z (1 2 3)"))
        );
    }

    #[test]
    fn parses_multi_geometries() {
        let multi_point = "<MultiPoint><pointMember><Point><pos>1 2</pos></Point></pointMember><pointMembers><Point><pos>3 4</pos></Point><Point><pos>5 6</pos></Point></pointMembers></MultiPoint>";
        assert_eq!(
            parse_gml(multi_point),
            Some(wkt("MULTIPOINT ((1 2), (3 4), (5 6))"))
        );

        let multi_curve = "<MultiCurve><curveMember><LineString><posList>0 0 1 1</posList></LineString></curveMember></MultiCurve>";
        assert_eq!(
            parse_gml(multi_curve),
            Some(wkt("MULTILINESTRING ((0 0, 1 1))"))
        );

        let multi_surface = "<MultiSurface><surfaceMember><Polygon><exterior><LinearRing><posList>0 0 1 0 1 1 0 0</posList></LinearRing></exterior></Polygon></surfaceMember></MultiSurface>";
        assert_eq!(
            parse_gml(multi_surface),
            Some(wkt("MULTIPOLYGON (((0 0, 1 0, 1 1, 0 0)))"))
        );

        let collection = "<MultiGeometry><geometryMember><Point><pos>1 2</pos></Point></geometryMember><geometryMember><LineString><posList>0 0 1 1</posList></LineString></geometryMember></MultiGeometry>";
        assert_eq!(
            parse_gml(collection),
            Some(wkt(
                "GEOMETRYCOLLECTION (POINT (1 2), LINESTRING (0 0, 1 1))"
            ))
        );
    }

    #[test]
    fn parses_empty_geometries() {
        assert_eq!(parse_gml(""), Some(wkt("GEOMETRYCOLLECTION EMPTY")));
        assert_eq!(parse_gml("   "), Some(wkt("GEOMETRYCOLLECTION EMPTY")));
        assert_eq!(
            parse_gml(
                r#"<LineString xmlns="https://www.opengis.net/gml"><posList></posList></LineString>"#
            ),
            Some(wkt("LINESTRING EMPTY"))
        );
        assert_eq!(
            parse_gml(
                r#"<Point xmlns="https://www.opengis.net/gml"><posList></posList></Point>"#
            ),
            Some(wkt("POINT EMPTY"))
        );
        assert_eq!(parse_gml("<Polygon/>"), Some(wkt("POLYGON EMPTY")));
        assert_eq!(
            parse_gml("<Curve><segments/></Curve>"),
            Some(wkt("LINESTRING EMPTY"))
        );
        assert_eq!(parse_gml("<Surface/>"), Some(wkt("POLYGON EMPTY")));
    }

    #[test]
    fn rejects_unsupported() {
        // Other coordinate reference systems
        assert!(
            parse_gml(r#"<Point srsName="http://www.opengis.net/def/crs/EPSG/0/4326"><pos>31.95 -88.38</pos></Point>"#)
                .is_none()
        );
        // Unsupported or unknown elements
        assert!(parse_gml("<Solid><exterior/></Solid>").is_none());
        assert!(parse_gml("<OrientableCurve/>").is_none());
        assert!(parse_gml("<Point><pos>1 2</pos><foo/></Point>").is_none());
        // Malformed content
        assert!(parse_gml("<Point><pos>1 2</pos>").is_none());
        assert!(parse_gml("<Point><pos>1 2</pos></Point><Point/>").is_none());
        assert!(parse_gml("<Point><pos>1 a</pos></Point>").is_none());
        assert!(parse_gml("<LineString><posList>0 0 1</posList></LineString>").is_none());
        assert!(parse_gml("<Point><pos>1 2</pos><pos>3 4</pos></Point>").is_none());
        assert!(parse_gml("POINT (1 2)").is_none());
        // Interior ring without an exterior ring
        assert!(
            parse_gml("<Polygon><interior><LinearRing><posList>0 0 1 0 1 1 0 0</posList></LinearRing></interior></Polygon>")
                .is_none()
        );
    }

    #[test]
    fn parses_text_as_xml_character_data() {
        // A comment does not separate the values around it.
        assert_eq!(
            parse_gml("<Point><pos>1 2 <!-- c --> 3</pos></Point>"),
            Some(wkt("POINT Z (1 2 3)"))
        );
        assert_eq!(
            parse_gml("<Point><pos>1<!-- c -->2 3</pos></Point>"),
            Some(wkt("POINT (12 3)"))
        );
        // References and CDATA sections are resolved.
        assert_eq!(
            parse_gml("<Point><pos>1&#32;2&#x20;3</pos></Point>"),
            Some(wkt("POINT Z (1 2 3)"))
        );
        assert_eq!(
            parse_gml("<Point><pos><![CDATA[1 2]]></pos></Point>"),
            Some(wkt("POINT (1 2)"))
        );
        assert!(parse_gml("<Point><pos>1&amp;2</pos></Point>").is_none());
        assert!(parse_gml("<Point><pos>1&foo;2</pos></Point>").is_none());
        // Only whitespace may surround the root element.
        assert_eq!(
            parse_gml(
                "<?xml version=\"1.0\"?>\n<Point><pos>1 2</pos></Point>\n<!-- c -->"
            ),
            Some(wkt("POINT (1 2)"))
        );
        assert!(parse_gml("<Point><pos>1 2</pos></Point> 3").is_none());
    }

    #[test]
    fn rejects_text_outside_of_positions() {
        assert!(parse_gml("<Point>5 6<pos>1 2</pos></Point>").is_none());
        assert!(parse_gml("<Point><pos>1 2<foo/></pos></Point>").is_none());
        assert!(
            parse_gml("<MultiPoint><pointMember>5 6<Point><pos>1 2</pos></Point></pointMember></MultiPoint>")
                .is_none()
        );
        assert!(
            parse_gml("<Polygon><exterior>5 6<LinearRing><posList>0 0 1 0 1 1 0 0</posList></LinearRing></exterior></Polygon>")
                .is_none()
        );
    }

    #[test]
    fn accepts_crs84_identifiers() {
        for srs_name in [
            CRS84,
            "urn:ogc:def:crs:OGC:1.3:CRS84",
            "urn:ogc:def:crs:OGC::CRS84",
            " http://www.opengis.net/def/crs/OGC/1.3/CRS84 ",
        ] {
            let point = format!(r#"<Point srsName="{srs_name}"><pos>1 2</pos></Point>"#);
            assert_eq!(parse_gml(&point), Some(wkt("POINT (1 2)")), "{srs_name}");
        }
        // EPSG:4326 orders the axes latitude, longitude.
        assert!(
            parse_gml(r#"<Point srsName="EPSG:4326"><pos>31.95 -88.38</pos></Point>"#)
                .is_none()
        );
    }

    #[test]
    fn parses_curves_with_line_string_segments() {
        let curve = r#"<gml:Curve xmlns:gml="http://www.opengis.net/gml/3.2" srsName="urn:ogc:def:crs:OGC:1.3:CRS84"><gml:segments><gml:LineStringSegment interpolation="linear"><gml:posList srsDimension="2">0 0 1 1</gml:posList></gml:LineStringSegment><gml:LineStringSegment><gml:pos>1 1</gml:pos><gml:pos>2 0</gml:pos></gml:LineStringSegment></gml:segments></gml:Curve>"#;
        assert_eq!(parse_gml(curve), Some(wkt("LINESTRING (0 0, 1 1, 2 0)")));

        // Segments must be connected and have at least two positions.
        assert!(
            parse_gml("<Curve><segments><LineStringSegment><posList>0 0 1 1</posList></LineStringSegment><LineStringSegment><posList>2 2 3 3</posList></LineStringSegment></segments></Curve>")
                .is_none()
        );
        assert!(
            parse_gml("<Curve><segments><LineStringSegment><posList>0 0</posList></LineStringSegment></segments></Curve>")
                .is_none()
        );
        assert!(parse_gml("<Curve><segments/><segments/></Curve>").is_none());
    }

    #[test]
    fn linearizes_arcs() {
        // Both arcs pass through (0 1), so they cover the upper half of the unit circle in
        // opposite directions.
        for (start, end) in [((1.0, 0.0), (-1.0, 0.0)), ((-1.0, 0.0), (1.0, 0.0))] {
            let line = parse_line(&format!(
                "<Curve><segments><Arc><posList>{} {} 0 1 {} {}</posList></Arc></segments></Curve>",
                start.0, start.1, end.0, end.1
            ));
            let coords = line.coords();
            assert_eq!((coords[0].x, coords[0].y), start);
            assert_eq!((coords[64].x, coords[64].y), end);
            assert_eq!(coords.len(), 65);
            assert_on_circle(&line, (0.0, 0.0), 1.0);
            assert!(coords.iter().all(|coord| coord.y >= 0.0));
        }

        let lower_half = parse_line(
            "<Curve><segments><Arc><posList>1 0 0 -1 -1 0</posList></Arc></segments></Curve>",
        );
        assert!(lower_half.coords().iter().all(|coord| coord.y <= 0.0));

        // Collinear positions form a straight line.
        assert_eq!(
            parse_gml(
                "<Curve><segments><Arc><posList>0 0 1 1 2 2</posList></Arc></segments></Curve>"
            ),
            Some(wkt("LINESTRING (0 0, 1 1, 2 2)"))
        );
        // An arc has exactly three positions.
        assert!(
            parse_gml("<Curve><segments><Arc><posList>0 0 1 1</posList></Arc></segments></Curve>")
                .is_none()
        );
        assert!(
            parse_gml("<Curve><segments><Arc><posList>1 0 0 1 -1 0 0 -1 1 0</posList></Arc></segments></Curve>")
                .is_none()
        );
        // The positions share their dimension, although the middle one is not part of the line.
        assert!(
            parse_gml("<Curve><segments><Arc><pos>1 0</pos><pos>0 1 5</pos><pos>-1 0</pos></Arc></segments></Curve>")
                .is_none()
        );
    }

    #[test]
    fn interpolates_z_along_arcs() {
        let line = parse_line(
            r#"<Curve srsDimension="3"><segments><Arc><posList>1 0 0 0 1 10 -1 0 20</posList></Arc></segments></Curve>"#,
        );
        let coords = line.coords();
        assert_eq!(coords[0].z, Some(0.0));
        // The middle position lies at a quarter circle.
        assert_eq!(coords[32].z, Some(10.0));
        assert_eq!(coords[64].z, Some(20.0));
        assert!(coords.windows(2).all(|pair| pair[0].z < pair[1].z));
    }

    #[test]
    fn writes_gml() {
        assert_eq!(
            gml("POINT (1 2)"),
            format!(
                r#"<gml:Point gml:id="g0" xmlns:gml="{GML_NAMESPACE}" srsName="{CRS84}"><gml:pos>1 2</gml:pos></gml:Point>"#
            )
        );
        assert_eq!(
            gml("LINESTRING Z (0 0 1, 2 2 3)"),
            format!(
                r#"<gml:LineString gml:id="g0" xmlns:gml="{GML_NAMESPACE}" srsName="{CRS84}" srsDimension="3"><gml:posList>0 0 1 2 2 3</gml:posList></gml:LineString>"#
            )
        );
    }

    #[test]
    fn writes_a_gml_id_for_each_geometry() {
        assert_eq!(
            gml("GEOMETRYCOLLECTION (POINT (1 2), MULTIPOINT ((3 4), (5 6)))"),
            format!(
                concat!(
                    r#"<gml:MultiGeometry gml:id="g0" xmlns:gml="{}" srsName="{}">"#,
                    r#"<gml:geometryMember><gml:Point gml:id="g1"><gml:pos>1 2</gml:pos></gml:Point></gml:geometryMember>"#,
                    r#"<gml:geometryMember><gml:MultiPoint gml:id="g2">"#,
                    r#"<gml:pointMember><gml:Point gml:id="g3"><gml:pos>3 4</gml:pos></gml:Point></gml:pointMember>"#,
                    r#"<gml:pointMember><gml:Point gml:id="g4"><gml:pos>5 6</gml:pos></gml:Point></gml:pointMember>"#,
                    r#"</gml:MultiPoint></gml:geometryMember></gml:MultiGeometry>"#,
                ),
                GML_NAMESPACE, CRS84
            )
        );
    }

    #[test]
    fn rejects_unrepresentable_geometries() {
        // GML has no M values, which must not be dropped silently.
        for value in [
            "POINT M (1 2 3)",
            "POINT ZM (1 2 3 4)",
            "LINESTRING M (0 0 1, 1 1 2)",
        ] {
            assert!(
                write_gml(&mut String::new(), &wkt(value), CRS84).is_err(),
                "{value}"
            );
        }
        let infinite = Point::from_coord(Coord {
            x: f64::NAN,
            y: 1.0,
            z: None,
            m: None,
        });
        assert!(write_gml(&mut String::new(), &Wkt::Point(infinite), CRS84).is_err());
    }

    #[test]
    fn writes_short_numbers() {
        assert!(
            gml("POINT (1e300 -0.000000015)")
                .contains("<gml:pos>1e300 -1.5e-8</gml:pos>")
        );
        assert_eq!(
            parse_gml(&gml("POINT (1e300 -0.000000015)")),
            Some(wkt("POINT (1e300 -0.000000015)"))
        );
    }

    #[test]
    fn roundtrips() {
        for value in [
            "POINT (1 2)",
            "POINT EMPTY",
            "POINT Z (1 2 3)",
            "LINESTRING (0 0, 1 1)",
            "LINESTRING EMPTY",
            "POLYGON ((0 0, 10 0, 10 10, 0 0), (1 1, 2 1, 2 2, 1 1))",
            "POLYGON EMPTY",
            "MULTIPOINT ((1 2), (3 4))",
            "MULTILINESTRING ((0 0, 1 1), (2 2, 3 3))",
            "MULTIPOLYGON (((0 0, 1 0, 1 1, 0 0)))",
            "GEOMETRYCOLLECTION (POINT (1 2), LINESTRING (0 0, 1 1))",
            "GEOMETRYCOLLECTION EMPTY",
            // Empty members and nested collections
            "MULTIPOLYGON (((0 0, 1 0, 1 1, 0 0)), EMPTY)",
            "GEOMETRYCOLLECTION (POINT (0 0), GEOMETRYCOLLECTION (POINT (1 2), POINT (3 4)))",
        ] {
            assert_eq!(parse_gml(&gml(value)), Some(wkt(value)), "{value}");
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
        let multi_point = Wkt::MultiPoint(MultiPoint::new(points, Dimension::XY));
        let mut out = String::new();
        write_gml(&mut out, &multi_point, CRS84).unwrap();
        assert_eq!(parse_gml(&out), Some(multi_point));
    }
}
