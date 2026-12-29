use datafusion::arrow::array::{
    Array, ArrayRef, AsArray, BinaryArray, BooleanArray, BooleanBuilder,
    GenericBinaryBuilder, StringArray, StringBuilder, StringViewArray, StringViewBuilder,
    StructArray, UInt8Array, UInt8Builder,
};
use datafusion::arrow::buffer::NullBuffer;
use datafusion::arrow::datatypes::{DataType, Field, Fields, UInt8Type};
use datafusion::arrow::error::ArrowError;
use datafusion::common::exec_err;
use geo::Geometry;
use geo_traits::to_geo::ToGeoGeometry;
use geo_traits::{
    CoordTrait, Dimensions, GeometryCollectionTrait, GeometryTrait, GeometryType as Kind,
    LineStringTrait, MultiLineStringTrait, MultiPointTrait, MultiPolygonTrait,
    PointTrait, PolygonTrait,
};
use geoarrow::array::{
    GeoArrowArray, GeoArrowArrayAccessor, GeometryArray, GeometryBuilder,
};
use geoarrow::datatypes::{CoordType, GeometryType};
use rdf_fusion_common::{AResult, DFResult, Iri, NamedNode};
use rdf_fusion_encoding::plain_term::{PlainTermArray, PlainTermType};
use rdf_fusion_encoding::typed_family::{FamilyArray, TypeClaim, TypedFamily};
use rdf_fusion_encoding::typed_family::{
    FamilyComparator, TypedFamilyId, make_null_aware_comparator,
};
use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::fmt::{self, Debug, Formatter};
use std::str::FromStr;
use std::sync::{Arc, LazyLock};
use wkt::Wkt;
use wkt::types::{
    Coord, Dimension, GeometryCollection, LineString, MultiLineString, MultiPoint,
    MultiPolygon, Point, Polygon,
};

use crate::constants::crs::CRS84;
use crate::constants::{
    GEO_GEOJSON_LITERAL, GEO_GML_LITERAL, GEO_KML_LITERAL, GEO_WKT_LITERAL,
};

mod geo_json;
mod gml;
mod kml;
mod wkt_writer;
mod xml;

pub use geo_json::parse_geojson;
pub use gml::parse_gml;
pub use kml::parse_kml;

/// The identifiers of CRS84 that are accepted in WKT and GML literals.
const CRS84_NAMES: [&str; 3] = [
    CRS84,
    "urn:ogc:def:crs:OGC:1.3:CRS84",
    "urn:ogc:def:crs:OGC::CRS84",
];

/// Returns whether the IRI identifies CRS84.
fn is_crs84(iri: &str) -> bool {
    CRS84_NAMES.contains(&iri)
}

/// Returns the IRI that a literal gives for its coordinate reference system, without surrounding
/// whitespace. The identifiers of CRS84 become [`CRS84`]. Returns `None` if it is not an IRI.
fn crs_iri(iri: &str) -> Option<&str> {
    let iri = Iri::parse(iri.trim()).ok()?.into_inner();
    Some(if is_crs84(iri) { CRS84 } else { iri })
}

/// Reprojects a two-dimensional geometry from the coordinate reference system with the given IRI
/// to CRS84, see [`GeometryFamilyArray::to_format_reprojected`]. Returns `None` if it cannot.
pub type ReprojectToCrs84<'a> = dyn Fn(Geometry<f64>, &str) -> Option<Geometry<f64>> + 'a;

/// The serialization of a geometry literal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GeometryFormat {
    /// `geo:wktLiteral`
    Wkt,
    /// `geo:gmlLiteral`
    Gml,
    /// `geo:geoJSONLiteral`
    GeoJson,
    /// `geo:kmlLiteral`
    Kml,
}

impl GeometryFormat {
    /// Returns the format of literals with the given datatype.
    pub fn from_datatype(datatype: &str) -> Option<Self> {
        match datatype {
            GEO_WKT_LITERAL => Some(Self::Wkt),
            GEO_GML_LITERAL => Some(Self::Gml),
            GEO_GEOJSON_LITERAL => Some(Self::GeoJson),
            GEO_KML_LITERAL => Some(Self::Kml),
            _ => None,
        }
    }

    /// Returns the datatype of literals in this format.
    pub fn datatype(self) -> &'static str {
        match self {
            Self::Wkt => GEO_WKT_LITERAL,
            Self::Gml => GEO_GML_LITERAL,
            Self::GeoJson => GEO_GEOJSON_LITERAL,
            Self::Kml => GEO_KML_LITERAL,
        }
    }

    /// Parses the lexical form of a literal in this format. The geometry is normalized: e.g.,
    /// `GEOMETRYCOLLECTION (POINT Z (1 2 3))` is three-dimensional, while collections whose
    /// members have different dimensions and geometries with non-finite coordinates are rejected.
    ///
    /// The literals that are accepted are exactly the valid rows of a [`GeometryFamilyArray`].
    pub fn parse(self, lexical: &str) -> Option<Wkt<f64>> {
        self.parse_with_crs(lexical).map(|(geometry, _)| geometry)
    }

    /// Parses the lexical form like [`Self::parse`], and returns the coordinate reference system
    /// of the literal, or `None` for the default (CRS84). Only WKT literals may have other ones.
    fn parse_with_crs(self, lexical: &str) -> Option<(Wkt<f64>, Option<String>)> {
        let (geometry, crs) = match self {
            Self::Wkt => {
                let literal = read_wkt(lexical)?;
                (literal.geometry, literal.crs)
            }
            Self::Gml => gml::parse(lexical)?,
            Self::GeoJson => (geo_json::parse(lexical)?, None),
            Self::Kml => (kml::parse(lexical)?, None),
        };
        Some((normalize(geometry)?, crs))
    }

    /// Returns whether a lexical form that [`Self::parse`] accepts conforms to the current
    /// standard of the format (e.g., GML 3.2 rather than GML 2), so that it can be returned as it
    /// is when the literal is converted to its own format. Empty literals do not conform, as they
    /// are written as empty collections.
    ///
    /// Only these conversions need it, so it is not checked when literals are parsed.
    fn conforms(self, lexical: &str) -> bool {
        match self {
            Self::Wkt => !lexical.trim().is_empty(),
            Self::Gml => gml::conforms(lexical),
            Self::GeoJson => geo_json::conforms(lexical),
            Self::Kml => kml::conforms(lexical),
        }
    }

    /// Writes the geometry, which is in the given coordinate reference system (`None` for CRS84),
    /// as the lexical form of a literal in this format.
    ///
    /// Fails if the format cannot represent the geometry: only WKT has M values, and GeoJSON has
    /// no empty points in multi points. GeoJSON and KML are always in CRS84, so they fail for
    /// other coordinate reference systems.
    fn write(
        self,
        out: &mut impl fmt::Write,
        geometry: &impl GeometryTrait<T = f64>,
        crs: Option<&str>,
    ) -> fmt::Result {
        match self {
            Self::Wkt => {
                if let Some(crs) = crs {
                    write!(out, "<{crs}> ")?;
                }
                wkt_writer::write_wkt(out, geometry)
            }
            Self::Gml => gml::write_gml(out, geometry, crs.unwrap_or(CRS84)),
            Self::GeoJson | Self::Kml if !crs.is_none_or(is_crs84) => Err(fmt::Error),
            Self::GeoJson => geo_json::write_geojson(out, geometry),
            Self::Kml => kml::write_kml(out, geometry),
        }
    }

    /// Returns whether the literals of this format are always in CRS84.
    fn is_in_crs84_only(self) -> bool {
        matches!(self, Self::GeoJson | Self::Kml)
    }

    /// Returns the id that is stored in the `format` field of the [`GeometryFamily`].
    fn id(self) -> u8 {
        match self {
            Self::Wkt => 0,
            Self::Gml => 1,
            Self::GeoJson => 2,
            Self::Kml => 3,
        }
    }

    fn from_id(id: u8) -> Self {
        match id {
            1 => Self::Gml,
            2 => Self::GeoJson,
            3 => Self::Kml,
            _ => Self::Wkt,
        }
    }
}

/// The type of a geometry as given by its literal, e.g., a geometry collection with a single
/// member is a collection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GeometryKind {
    Point,
    LineString,
    Polygon,
    MultiPoint,
    MultiLineString,
    MultiPolygon,
    GeometryCollection,
}

impl GeometryKind {
    /// Returns the type of the geometry. Rectangles and triangles, which the parsers and GeoArrow
    /// do not produce, are polygons, and lines are line strings.
    pub fn of(geometry: &impl GeometryTrait<T = f64>) -> Self {
        match geometry.as_type() {
            Kind::Point(_) => Self::Point,
            Kind::LineString(_) | Kind::Line(_) => Self::LineString,
            Kind::Polygon(_) | Kind::Rect(_) | Kind::Triangle(_) => Self::Polygon,
            Kind::MultiPoint(_) => Self::MultiPoint,
            Kind::MultiLineString(_) => Self::MultiLineString,
            Kind::MultiPolygon(_) => Self::MultiPolygon,
            Kind::GeometryCollection(_) => Self::GeometryCollection,
        }
    }

    /// Returns the type that the geometry has once it is written in the format. KML has no multi
    /// geometries, so they are written as collections.
    fn in_format(self, format: GeometryFormat) -> Self {
        match (format, self) {
            (
                GeometryFormat::Kml,
                Self::MultiPoint | Self::MultiLineString | Self::MultiPolygon,
            ) => Self::GeometryCollection,
            _ => self,
        }
    }

    /// Returns the id that is stored in the `kind` field of the [`GeometryFamily`]. Null rows have
    /// the id 0.
    fn id(self) -> u8 {
        match self {
            Self::Point => 1,
            Self::LineString => 2,
            Self::Polygon => 3,
            Self::MultiPoint => 4,
            Self::MultiLineString => 5,
            Self::MultiPolygon => 6,
            Self::GeometryCollection => 7,
        }
    }

    fn from_id(id: u8) -> Option<Self> {
        match id {
            1 => Some(Self::Point),
            2 => Some(Self::LineString),
            3 => Some(Self::Polygon),
            4 => Some(Self::MultiPoint),
            5 => Some(Self::MultiLineString),
            6 => Some(Self::MultiPolygon),
            7 => Some(Self::GeometryCollection),
            _ => None,
        }
    }
}

/// Writes a coordinate value in its shortest form that round-trips. Like JavaScript, exponent
/// notation is used for magnitudes from 1e21 and below 1e-7, as `1e300` would otherwise be written
/// with 301 digits. The output is also a valid JSON number.
///
/// Fails for non-finite values, which none of the formats can hold.
fn write_number(out: &mut impl fmt::Write, value: f64) -> fmt::Result {
    if !value.is_finite() {
        return Err(fmt::Error);
    }
    let magnitude = value.abs();
    if magnitude != 0.0 && !(1e-7..1e21).contains(&magnitude) {
        write!(out, "{value:e}")
    } else {
        write!(out, "{value}")
    }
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

/// Family for GeoSPARQL geometries of any type.
///
/// # Layout
///
/// The layout of the geometry family is stored as a struct array with six fields:
/// - `geometry`: the parsed geometry, in the coordinate reference system of the literal. Rows
///   whose literal cannot be parsed are null.
/// - `crs`: the IRI of the coordinate reference system, or null for CRS84 if the literal does not
///   declare one.
/// - `format`: the id of the [`GeometryFormat`] of the literal
/// - `lexical`: the lexical form of the literal. Writing the geometry would not reproduce it, as
///   it may contain whitespace, namespaces, or GML properties that the geometry does not keep.
/// - `kind`: the id of the [`GeometryKind`] of the literal, or 0 for null rows.
/// - `exact`: whether `geometry` is exactly the parsed geometry. GeoArrow cannot represent some
///   geometries (e.g., a collection with a single member becomes the member), whose literals are
///   parsed again when they are converted to other formats.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum GeometryFamily {}

/// The GeoArrow type of the family array.
static GEOMETRY_TYPE: LazyLock<GeometryType> =
    LazyLock::new(|| GeometryType::default().with_coord_type(CoordType::Separated));

/// The fields of the geometry family.
static FIELDS: LazyLock<Fields> = LazyLock::new(|| {
    Fields::from(vec![
        Field::new("geometry", GEOMETRY_TYPE.data_type(), true),
        Field::new("crs", DataType::Utf8, true),
        Field::new("format", DataType::UInt8, false),
        Field::new("lexical", DataType::Utf8View, false),
        Field::new("kind", DataType::UInt8, false),
        Field::new("exact", DataType::Boolean, false),
    ])
});

static DATA_TYPE: LazyLock<DataType> = LazyLock::new(|| DataType::Struct(FIELDS.clone()));

static CLAIM: LazyLock<TypeClaim> = LazyLock::new(|| {
    let mut types = BTreeSet::new();
    types.insert(NamedNode::new_unchecked(GEO_WKT_LITERAL));
    types.insert(NamedNode::new_unchecked(GEO_GML_LITERAL));
    types.insert(NamedNode::new_unchecked(GEO_GEOJSON_LITERAL));
    types.insert(NamedNode::new_unchecked(GEO_KML_LITERAL));
    TypeClaim::Literal(types)
});

impl GeometryFamily {
    /// The GeoArrow type used for this family.
    pub fn geometry_type() -> &'static GeometryType {
        &GEOMETRY_TYPE
    }

    pub fn fields() -> &'static Fields {
        &FIELDS
    }
}

impl TypedFamily for GeometryFamily {
    type Array = GeometryFamilyArray;

    const FAMILY_ID: TypedFamilyId = TypedFamilyId::Extension("rdf-fusion.geometry");

    fn data_type() -> &'static DataType {
        &DATA_TYPE
    }

    fn claim() -> &'static TypeClaim {
        &CLAIM
    }

    fn create_array_from_plain_term(array: &PlainTermArray) -> AResult<Self::Array> {
        validate_input(array)?;

        let parts = array.as_parts();
        let len = parts.struct_array.len();
        let mut formats = UInt8Builder::with_capacity(len);
        let mut builder = GeometryBuilder::new(GEOMETRY_TYPE.clone());
        let mut crss = StringBuilder::with_capacity(len, 0);
        let mut kinds = UInt8Builder::with_capacity(len);
        let mut exact = BooleanBuilder::with_capacity(len);

        for i in 0..len {
            let format = GeometryFormat::from_datatype(parts.data_type.value(i))
                .expect("Datatype is validated");
            formats.append_value(format.id());

            let Some((geometry, crs)) = format.parse_with_crs(parts.value.value(i))
            else {
                crss.append_null();
                kinds.append_value(0);
                exact.append_value(false);
                builder.push_null();
                continue;
            };
            crss.append_option(crs);
            kinds.append_value(GeometryKind::of(&geometry).id());
            // GeoArrow replaces a collection with a single member by the member.
            let is_single_member_collection = matches!(
                &geometry,
                Wkt::GeometryCollection(collection) if collection.geometries().len() == 1
            );
            let geometry = if needs_preparation(&geometry) {
                exact.append_value(false);
                prepare(geometry)
            } else {
                exact.append_value(!is_single_member_collection);
                geometry
            };
            // A failed push may leave a partial row behind, so it cannot be replaced by a null.
            // Prepared geometries only fail if the array becomes too large.
            builder.push_geometry(Some(&geometry))?;
        }

        GeometryFamilyArray::from_columns(
            builder.finish(),
            crss.finish(),
            formats.finish(),
            StringViewArray::from_iter(parts.value),
            kinds.finish(),
            exact.finish(),
        )
    }
}

/// Error handing for input with terms not claimed by this family.
fn validate_input(array: &PlainTermArray) -> Result<(), ArrowError> {
    let parts = array.as_parts();
    for i in 0..parts.struct_array.len() {
        if parts.struct_array.is_null(i) {
            return Err(ArrowError::InvalidArgumentError(
                "Null value in PlainTermArray".to_string(),
            ));
        }
        let term_type = PlainTermType::try_from(parts.term_type.value(i))
            .map_err(|_| ArrowError::InvalidArgumentError("Invalid term type".into()))?;
        if term_type != PlainTermType::Literal {
            return Err(ArrowError::InvalidArgumentError(
                "Not a literal".to_string(),
            ));
        }
        let datatype = parts.data_type.value(i);
        if !CLAIM.is_responsible_for_datatype(datatype) {
            return Err(ArrowError::InvalidArgumentError(format!(
                "Wrong datatype: {datatype}"
            )));
        }
    }
    Ok(())
}

/// Parses the lexical form of a `geo:wktLiteral`, see [`GeometryFormat::parse`]. The coordinate
/// reference system of the literal is not returned, see [`parse_wkt_literal`].
pub fn parse_wkt(lexical: &str) -> Option<Wkt<f64>> {
    GeometryFormat::Wkt.parse(lexical)
}

/// A parsed `geo:wktLiteral`.
#[derive(Debug)]
pub struct WktLiteral {
    /// The IRI of the coordinate reference system, or `None` if the literal does not declare one
    /// (i.e., CRS84). The identifiers of CRS84 that are accepted in GML are written as [`CRS84`].
    pub crs: Option<String>,
    pub geometry: Wkt<f64>,
}

/// Parses the lexical form of a `geo:wktLiteral`, and returns its coordinate reference system.
/// The geometry is normalized like by [`GeometryFormat::parse`].
pub fn parse_wkt_literal(lexical: &str) -> DFResult<WktLiteral> {
    let (geometry, crs) = GeometryFormat::Wkt
        .parse_with_crs(lexical)
        .map_or_else(|| exec_err!("Invalid WKT literal: {lexical}"), Ok)?;
    Ok(WktLiteral { crs, geometry })
}

/// Reads a WKT literal. An empty literal is an empty geometry, as for the other formats.
fn read_wkt(lexical: &str) -> Option<WktLiteral> {
    let mut s = lexical.trim();
    if s.is_empty() {
        let empty = GeometryCollection::empty(Dimension::XY);
        return Some(WktLiteral {
            crs: None,
            geometry: Wkt::GeometryCollection(empty),
        });
    }

    let mut crs = None;
    if let Some(rest) = s.strip_prefix('<') {
        let (iri, rest) = rest.split_once('>')?;
        crs = Some(crs_iri(iri)?.to_owned());
        s = rest.trim_start();
    }

    let geometry = Wkt::from_str(s).ok()?;
    Some(WktLiteral { crs, geometry })
}

/// Normalizes a parsed geometry, as GeoArrow and the writers rely on it. Returns `None` for
/// geometries that are rejected:
/// - All coordinates must be finite.
/// - A polygon whose exterior ring is empty is empty, and must not have non-empty interior rings.
///   Empty interior rings are removed.
/// - The non-empty members of a multi geometry or collection must have the same dimension. A
///   geometry that is not tagged (i.e., XY) takes it, e.g., `GEOMETRYCOLLECTION (POINT Z (1 2 3))`
///   is three-dimensional, while other tags must match it. Empty members take the dimension of
///   the geometry, e.g., in `GEOMETRYCOLLECTION (POINT EMPTY, POINT Z (1 2 3))`.
fn normalize(geometry: Wkt<f64>) -> Option<Wkt<f64>> {
    if any_coord(&geometry, &|coord| !is_finite(coord)) {
        return None;
    }
    normalize_parts(geometry)
}

fn is_finite(coord: &Coord<f64>) -> bool {
    coord.x.is_finite()
        && coord.y.is_finite()
        && coord.z.is_none_or(f64::is_finite)
        && coord.m.is_none_or(f64::is_finite)
}

fn normalize_parts(geometry: Wkt<f64>) -> Option<Wkt<f64>> {
    let geometry = match geometry {
        Wkt::Point(_) | Wkt::LineString(_) => return Some(geometry),
        Wkt::Polygon(polygon) => return normalize_polygon(polygon).map(Wkt::Polygon),
        Wkt::MultiPolygon(multi_polygon) => {
            let (polygons, dim) = multi_polygon.into_inner();
            let polygons = polygons
                .into_iter()
                .map(normalize_polygon)
                .collect::<Option<_>>()?;
            Wkt::MultiPolygon(MultiPolygon::new(polygons, dim))
        }
        Wkt::GeometryCollection(collection) => {
            let (members, dim) = collection.into_inner();
            let members = members
                .into_iter()
                .map(normalize_parts)
                .collect::<Option<_>>()?;
            Wkt::GeometryCollection(GeometryCollection::new(members, dim))
        }
        multi => multi,
    };

    let declared = geometry.dimension();
    let members = member_dimensions(&geometry);
    let mut non_empty = members
        .iter()
        .filter(|(_, is_empty)| !is_empty)
        .map(|(dim, _)| *dim);
    let dim = match non_empty.next() {
        Some(dim) => {
            let is_consistent = non_empty.all(|other| other == dim)
                && (declared == Dimension::XY || declared == dim);
            if !is_consistent {
                return None;
            }
            dim
        }
        None => declared,
    };
    if dim == declared && members.iter().all(|(member, _)| *member == dim) {
        return Some(geometry);
    }
    // Only the empty members (and the geometry itself) change.
    Some(map_coords(geometry, dim, &|coord| coord))
}

/// Normalizes a polygon, see [`normalize`].
fn normalize_polygon(polygon: Polygon<f64>) -> Option<Polygon<f64>> {
    let (rings, dim) = polygon.into_inner();
    let mut rings = rings.into_iter();
    match rings.next() {
        Some(exterior) if !exterior.coords().is_empty() => {
            let interiors = rings.filter(|ring| !ring.coords().is_empty());
            let rings = std::iter::once(exterior).chain(interiors).collect();
            Some(Polygon::new(rings, dim))
        }
        _ => rings
            .all(|ring| ring.coords().is_empty())
            .then(|| Polygon::empty(dim)),
    }
}

/// Returns the dimensions of the members of a multi geometry or collection, and whether they are
/// empty. Other geometries have no members.
fn member_dimensions(geometry: &Wkt<f64>) -> Vec<(Dimension, bool)> {
    match geometry {
        Wkt::MultiPoint(multi_point) => multi_point
            .points()
            .iter()
            .map(|point| (point.dimension(), point.coord().is_none()))
            .collect(),
        Wkt::MultiLineString(multi_line_string) => multi_line_string
            .line_strings()
            .iter()
            .map(|line| (line.dimension(), line.coords().is_empty()))
            .collect(),
        Wkt::MultiPolygon(multi_polygon) => multi_polygon
            .polygons()
            .iter()
            .map(|polygon| (polygon.dimension(), polygon.rings().is_empty()))
            .collect(),
        Wkt::GeometryCollection(collection) => collection
            .geometries()
            .iter()
            .map(|member| (member.dimension(), !any_coord(member, &|_| true)))
            .collect(),
        Wkt::Point(_) | Wkt::LineString(_) | Wkt::Polygon(_) => Vec::new(),
    }
}

/// Returns whether any coordinate of the geometry satisfies the predicate.
fn any_coord(geometry: &Wkt<f64>, predicate: &impl Fn(&Coord<f64>) -> bool) -> bool {
    let line = |line: &LineString<f64>| line.coords().iter().any(predicate);
    let polygon = |polygon: &Polygon<f64>| polygon.rings().iter().any(line);
    match geometry {
        Wkt::Point(point) => point.coord().is_some_and(predicate),
        Wkt::LineString(line_string) => line(line_string),
        Wkt::Polygon(p) => polygon(p),
        Wkt::MultiPoint(multi_point) => multi_point
            .points()
            .iter()
            .any(|point| point.coord().is_some_and(predicate)),
        Wkt::MultiLineString(multi_line_string) => {
            multi_line_string.line_strings().iter().any(line)
        }
        Wkt::MultiPolygon(multi_polygon) => multi_polygon.polygons().iter().any(polygon),
        Wkt::GeometryCollection(collection) => collection
            .geometries()
            .iter()
            .any(|member| any_coord(member, predicate)),
    }
}

/// Maps the coordinates of the geometry, and gives the geometry and all its parts the dimension.
fn map_coords(
    geometry: Wkt<f64>,
    dim: Dimension,
    map: &impl Fn(Coord<f64>) -> Coord<f64>,
) -> Wkt<f64> {
    let point = |point: Point<f64>| Point::new(point.into_inner().0.map(map), dim);
    let line = |line: LineString<f64>| {
        LineString::new(line.into_inner().0.into_iter().map(map).collect(), dim)
    };
    let polygon = |polygon: Polygon<f64>| {
        Polygon::new(polygon.into_inner().0.into_iter().map(line).collect(), dim)
    };
    match geometry {
        Wkt::Point(p) => Wkt::Point(point(p)),
        Wkt::LineString(l) => Wkt::LineString(line(l)),
        Wkt::Polygon(p) => Wkt::Polygon(polygon(p)),
        Wkt::MultiPoint(multi_point) => {
            let points = multi_point.into_inner().0.into_iter().map(point);
            Wkt::MultiPoint(MultiPoint::new(points.collect(), dim))
        }
        Wkt::MultiLineString(multi_line_string) => {
            let lines = multi_line_string.into_inner().0.into_iter().map(line);
            Wkt::MultiLineString(MultiLineString::new(lines.collect(), dim))
        }
        Wkt::MultiPolygon(multi_polygon) => {
            let polygons = multi_polygon.into_inner().0.into_iter().map(polygon);
            Wkt::MultiPolygon(MultiPolygon::new(polygons.collect(), dim))
        }
        Wkt::GeometryCollection(collection) => {
            let members = collection.into_inner().0.into_iter();
            let members = members.map(|member| map_coords(member, dim, map));
            Wkt::GeometryCollection(GeometryCollection::new(members.collect(), dim))
        }
    }
}

/// Gives all coordinates the same dimension, as the positions of GeoJSON and KML may differ in
/// their number of values (e.g., `0,0 1,1,5` in KML). If any position has a Z value, all get one,
/// which is 0 if it is missing: the default altitude of KML. GeoJSON has no default, so it is used
/// there as well, rather than dropping the Z values. The geometry and its parts get the dimension
/// of the coordinates.
fn with_common_altitude(geometry: Wkt<f64>) -> Wkt<f64> {
    // The parsers of these formats give all parts the dimension XY, which fits without Z values.
    if !any_coord(&geometry, &|coord| coord.z.is_some()) {
        return geometry;
    }
    map_coords(geometry, Dimension::XYZ, &|coord| Coord {
        z: Some(coord.z.unwrap_or(0.0)),
        ..coord
    })
}

/// Converts a two-dimensional geometry to a `geo` geometry, e.g., to reproject it. Returns `None`
/// for geometries with Z or M values, which `geo` drops, and for geometries with empty points,
/// which `geo` cannot represent.
fn two_dimensional_geo(geometry: &impl GeometryTrait<T = f64>) -> Option<Geometry<f64>> {
    match geometry.dim() {
        Dimensions::Xy => geometry.try_to_geometry(),
        _ => None,
    }
}

/// Converts a two-dimensional geometry (e.g., a reprojected `geo` geometry) to a WKT geometry.
/// Returns `None` for rectangles, triangles, and lines, which the parsers do not produce.
fn two_dimensional_wkt(geometry: &impl GeometryTrait<T = f64>) -> Option<Wkt<f64>> {
    let dim = Dimension::XY;
    Some(match geometry.as_type() {
        Kind::Point(point) => Wkt::Point(xy_point(point)),
        Kind::LineString(line_string) => Wkt::LineString(xy_line_string(line_string)),
        Kind::Polygon(polygon) => Wkt::Polygon(xy_polygon(polygon)),
        Kind::MultiPoint(multi_point) => {
            let points = multi_point.points().map(|point| xy_point(&point));
            Wkt::MultiPoint(MultiPoint::new(points.collect(), dim))
        }
        Kind::MultiLineString(multi_line_string) => {
            let lines = multi_line_string.line_strings();
            let lines = lines.map(|line_string| xy_line_string(&line_string));
            Wkt::MultiLineString(MultiLineString::new(lines.collect(), dim))
        }
        Kind::MultiPolygon(multi_polygon) => {
            let polygons = multi_polygon.polygons().map(|polygon| xy_polygon(&polygon));
            Wkt::MultiPolygon(MultiPolygon::new(polygons.collect(), dim))
        }
        Kind::GeometryCollection(collection) => {
            let members = collection.geometries();
            let members = members.map(|member| two_dimensional_wkt(&member));
            Wkt::GeometryCollection(GeometryCollection::new(
                members.collect::<Option<_>>()?,
                dim,
            ))
        }
        Kind::Rect(_) | Kind::Triangle(_) | Kind::Line(_) => return None,
    })
}

fn xy_coord(coord: &impl CoordTrait<T = f64>) -> Coord<f64> {
    Coord {
        x: coord.x(),
        y: coord.y(),
        z: None,
        m: None,
    }
}

fn xy_point(point: &impl PointTrait<T = f64>) -> Point<f64> {
    Point::new(point.coord().map(|coord| xy_coord(&coord)), Dimension::XY)
}

fn xy_line_string(line_string: &impl LineStringTrait<T = f64>) -> LineString<f64> {
    let coords = line_string.coords().map(|coord| xy_coord(&coord));
    LineString::new(coords.collect(), Dimension::XY)
}

fn xy_polygon(polygon: &impl PolygonTrait<T = f64>) -> Polygon<f64> {
    let rings = polygon.exterior().into_iter().chain(polygon.interiors());
    let rings = rings.map(|ring| xy_line_string(&ring));
    Polygon::new(rings.collect(), Dimension::XY)
}

/// Returns whether GeoArrow panics on or cannot represent the normalized geometry, which
/// [`prepare`] then changes.
fn needs_preparation(geometry: &Wkt<f64>) -> bool {
    match geometry {
        Wkt::MultiPolygon(multi_polygon) => multi_polygon
            .polygons()
            .iter()
            .any(|polygon| polygon.rings().is_empty()),
        Wkt::GeometryCollection(collection) => {
            collection.geometries().iter().any(|member| {
                matches!(member, Wkt::GeometryCollection(_)) || needs_preparation(member)
            })
        }
        _ => false,
    }
}

/// Prepares a geometry for GeoArrow, see [`needs_preparation`]. The changes keep the point set of
/// the geometry:
/// - Empty polygons are removed from multi polygons.
/// - Nested geometry collections are flattened.
fn prepare(geometry: Wkt<f64>) -> Wkt<f64> {
    match geometry {
        Wkt::MultiPolygon(multi_polygon) => {
            let (polygons, dim) = multi_polygon.into_inner();
            let polygons = polygons.into_iter().filter(|p| !p.rings().is_empty());
            Wkt::MultiPolygon(MultiPolygon::new(polygons.collect(), dim))
        }
        Wkt::GeometryCollection(collection) => {
            let (geometries, dim) = collection.into_inner();
            let mut members = Vec::with_capacity(geometries.len());
            for geometry in geometries {
                match prepare(geometry) {
                    // Already prepared, i.e., without nested collections.
                    Wkt::GeometryCollection(nested) => {
                        members.extend(nested.into_inner().0);
                    }
                    member => members.push(member),
                }
            }
            Wkt::GeometryCollection(GeometryCollection::new(members, dim))
        }
        geometry => geometry,
    }
}

impl Debug for GeometryFamily {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(Self::FAMILY_ID.as_str())
    }
}

#[derive(Debug, Clone)]
pub struct GeometryFamilyArray {
    array: ArrayRef,
    geometries: GeometryArray,
    crss: StringArray,
    formats: UInt8Array,
    lexicals: StringViewArray,
    kinds: UInt8Array,
    exact: BooleanArray,
}

impl GeometryFamilyArray {
    /// Creates `geo:wktLiteral`s for the geometries, which are in the given coordinate reference
    /// systems (null for CRS84). Rows that are null in `nulls` are null, like rows whose geometry
    /// cannot be written as WKT (e.g., with non-finite coordinates).
    pub fn try_new(
        geometries: GeometryArray,
        crss: StringArray,
        nulls: NullBuffer,
    ) -> AResult<Self> {
        Self::from_computed(geometries, crss, |index| nulls.is_valid(index))
    }

    /// Creates a new [`GeometryFamilyArray`] from the fields of the family. Rows whose lexical form
    /// or geometry is null are null.
    fn from_columns(
        geometries: GeometryArray,
        crss: StringArray,
        formats: UInt8Array,
        lexicals: StringViewArray,
        kinds: UInt8Array,
        exact: BooleanArray,
    ) -> AResult<Self> {
        let nulls = (0..geometries.len())
            .map(|i| lexicals.is_valid(i) && !geometries.is_null(i))
            .collect::<NullBuffer>();
        let nulls = (nulls.null_count() > 0).then_some(nulls);
        let array = StructArray::try_new(
            FIELDS.clone(),
            vec![
                geometries.to_array_ref(),
                Arc::new(crss.clone()),
                Arc::new(formats.clone()),
                Arc::new(lexicals.clone()),
                Arc::new(kinds.clone()),
                Arc::new(exact.clone()),
            ],
            nulls,
        )?;
        Ok(Self {
            array: Arc::new(array),
            geometries,
            crss,
            formats,
            lexicals,
            kinds,
            exact,
        })
    }

    /// Creates `geo:wktLiteral`s for computed geometries in the given coordinate reference systems
    /// (null for CRS84), which the literals declare. Only the rows for which `is_valid` holds are
    /// written, and rows whose geometry cannot be written as WKT are null.
    fn from_computed(
        geometries: GeometryArray,
        crss: StringArray,
        is_valid: impl Fn(usize) -> bool,
    ) -> AResult<Self> {
        let len = geometries.len();
        let mut kinds = UInt8Builder::with_capacity(len);
        let lexicals = write_lexicals(len, |index, out| {
            let geometry = match geometries.get(index) {
                Ok(Some(geometry)) if is_valid(index) => geometry,
                _ => {
                    kinds.append_value(0);
                    return Err(fmt::Error);
                }
            };
            let crs = crss.is_valid(index).then(|| crss.value(index));
            let mut written = String::new();

            match GeometryFormat::Wkt.write(&mut written, &geometry, crs) {
                Ok(()) => {
                    out.append_value(written);
                    let kind = GeometryKind::of(&geometry).id();
                    kinds.append_value(kind);
                    Ok(())
                }
                e => {
                    kinds.append_value(0);
                    e
                }
            }
        });
        Self::from_columns(
            geometries,
            crss,
            UInt8Array::from(vec![GeometryFormat::Wkt.id(); len]),
            lexicals,
            kinds.finish(),
            // The literals are written from the geometries.
            BooleanArray::from(vec![true; len]),
        )
    }

    /// Returns the IRIs of the coordinate reference systems, which are null for CRS84.
    pub fn crs_array(&self) -> &StringArray {
        &self.crss
    }

    /// Iterates over the coordinate reference systems, returning [`CRS84`] if no CRS is specified
    /// for a given index.
    pub fn crs_iter(&self) -> impl Iterator<Item = &str> {
        self.crss.iter().map(|crs| crs.unwrap_or(CRS84))
    }

    /// Returns the coordinate reference system of the row, or `None` for CRS84 if the literal does
    /// not declare one.
    fn crs(&self, index: usize) -> Option<&str> {
        self.crss.is_valid(index).then(|| self.crss.value(index))
    }

    /// Returns whether the row is not null.
    pub fn is_valid(&self, index: usize) -> bool {
        self.array.is_valid(index)
    }

    /// Returns the geometries. A row that is null may still have a geometry.
    pub fn geometries(&self) -> &GeometryArray {
        &self.geometries
    }

    /// Returns the format of the literal at `index`.
    pub fn format(&self, index: usize) -> GeometryFormat {
        GeometryFormat::from_id(self.formats.value(index))
    }

    /// Returns the type of the geometry as given by its literal, or `None` if the row is null.
    /// Unlike the type of the GeoArrow geometry, a collection with a single member is a
    /// collection.
    pub fn kind(&self, index: usize) -> Option<GeometryKind> {
        self.array
            .is_valid(index)
            .then(|| GeometryKind::from_id(self.kinds.value(index)))
            .flatten()
    }

    /// Returns the lexical form of the literal, or `None` if the row is null.
    pub fn lexical(&self, index: usize) -> Option<&str> {
        self.array
            .is_valid(index)
            .then(|| self.lexicals.value(index))
    }

    /// Converts the literals to the given format, preserving the coordinate reference system.
    ///
    /// Literals that already have the format are kept as they are if they conform to its current
    /// standard. Others are written anew, e.g., GML literals that do not conform to GML 3.2 (such
    /// as GML 2 literals or literals without `gml:id`s), GeoJSON features, or KML placemarks.
    /// Null rows stay null, and rows whose geometry the format cannot represent (e.g., GML has no
    /// M values) become null. As GeoJSON and KML are always in CRS84, rows in other coordinate
    /// reference systems become null as well, unless they are reprojected, see
    /// [`Self::to_format_reprojected`].
    pub fn to_format(&self, format: GeometryFormat) -> AResult<Self> {
        self.to_format_reprojected(format, &|_, _| None)
    }

    /// Converts the literals to the given format like [`Self::to_format`]. If the format is always
    /// in CRS84 (GeoJSON and KML), geometries in other coordinate reference systems are reprojected
    /// to CRS84 by `reproject`. Rows that cannot be reprojected become null: the reprojection is
    /// two-dimensional, so geometries with Z or M values are not reprojected, like geometries that
    /// `geo` cannot represent (with empty points).
    pub fn to_format_reprojected(
        &self,
        format: GeometryFormat,
        reproject: &ReprojectToCrs84<'_>,
    ) -> AResult<Self> {
        let len = self.geometries.len();
        let mut kinds = UInt8Builder::with_capacity(len);
        let mut exact = BooleanBuilder::with_capacity(len);
        let mut reprojected = Vec::new();
        let lexicals = write_lexicals(len, |index, out| {
            let Some(lexical) = self.lexical(index) else {
                kinds.append_value(0);
                exact.append_value(false);
                return Err(fmt::Error);
            };
            if self.format(index) == format && format.conforms(lexical) {
                kinds.append_value(self.kinds.value(index));
                exact.append_value(self.exact.value(index));
                let mut written = String::new();
                fmt::Write::write_str(&mut written, lexical)?;
                out.append_value(written);
                return Ok(());
            }

            let kind = GeometryKind::from_id(self.kinds.value(index));
            kinds.append_value(kind.map_or(0, |kind| kind.in_format(format).id()));
            // GeoJSON and KML lose details, e.g., the dimension of empty geometries, and KML has
            // no multi geometries. The written literal is parsed again if it is converted
            // further, so that it gives the same geometry as if it was stored.
            exact.append_value(self.exact.value(index) && !format.is_in_crs84_only());

            let crs = self.crs(index).filter(|crs| !is_crs84(crs));
            match crs.filter(|_| format.is_in_crs84_only()) {
                Some(crs) => {
                    let geometry = self
                        .reprojected(index, lexical, crs, reproject)
                        .ok_or(fmt::Error)?;
                    let mut written = String::new();
                    format.write(&mut written, &geometry, None)?;
                    out.append_value(written);
                    reprojected.push((index, geometry));
                    Ok(())
                }
                None => {
                    let mut written = String::new();
                    self.write_anew(index, lexical, format, &mut written)?;
                    out.append_value(written);
                    Ok(())
                }
            }
        });

        let (geometries, crss) = if reprojected.is_empty() {
            (self.geometries.clone(), self.crss.clone())
        } else {
            self.with_reprojected(reprojected)?
        };
        Self::from_columns(
            geometries,
            crss,
            UInt8Array::from(vec![format.id(); len]),
            lexicals,
            kinds.finish(),
            exact.finish(),
        )
    }

    /// Returns the geometry of the row reprojected to CRS84 from `crs`, see
    /// [`Self::to_format_reprojected`].
    fn reprojected(
        &self,
        index: usize,
        lexical: &str,
        crs: &str,
        reproject: &ReprojectToCrs84<'_>,
    ) -> Option<Wkt<f64>> {
        let geometry = if self.exact.value(index) {
            two_dimensional_geo(&self.geometries.value(index).ok()?)
        } else {
            two_dimensional_geo(&self.format(index).parse(lexical)?)
        }?;
        // For example, coordinates outside of the area of the coordinate reference system may
        // become infinite.
        normalize(two_dimensional_wkt(&reproject(geometry, crs)?)?)
    }

    /// Returns the geometries and the coordinate reference systems with the reprojected geometries
    /// (which are in CRS84) in their rows.
    fn with_reprojected(
        &self,
        reprojected: Vec<(usize, Wkt<f64>)>,
    ) -> AResult<(GeometryArray, StringArray)> {
        let len = self.geometries.len();
        let mut builder = GeometryBuilder::new(GEOMETRY_TYPE.clone());
        let mut crss = StringBuilder::with_capacity(len, 0);
        let mut reprojected = reprojected.into_iter().peekable();
        for index in 0..len {
            if let Some((_, geometry)) = reprojected.next_if(|(row, _)| *row == index) {
                let geometry = if needs_preparation(&geometry) {
                    prepare(geometry)
                } else {
                    geometry
                };
                builder.push_geometry(Some(&geometry))?;
                crss.append_null();
                continue;
            }
            match self.geometries.get(index) {
                Ok(Some(geometry)) => builder.push_geometry(Some(&geometry))?,
                _ => builder.push_null(),
            }
            crss.append_option(self.crs(index));
        }
        Ok((builder.finish(), crss.finish()))
    }

    /// Writes the literal at `index`, whose lexical form is given, anew in the format.
    fn write_anew(
        &self,
        index: usize,
        lexical: &str,
        format: GeometryFormat,
        out: &mut impl fmt::Write,
    ) -> fmt::Result {
        let crs = self.crs(index);
        if self.exact.value(index) {
            let geometry = self.geometries.value(index).map_err(|_| fmt::Error)?;
            return format.write(out, &geometry, crs);
        }
        // The GeoArrow geometry lacks details, so the literal is parsed again. The literals that
        // `to_format` writes can be parsed as well.
        let geometry = self.format(index).parse(lexical).ok_or(fmt::Error)?;
        format.write(out, &geometry, crs)
    }
}

/// Writes the lexical forms of `len` rows directly into a [`StringBuilder`]. Rows for which
/// `write` fails, e.g., because they are null or cannot be represented, are null.
fn write_lexicals(
    len: usize,
    mut write: impl FnMut(usize, &mut StringViewBuilder) -> fmt::Result,
) -> StringViewArray {
    let mut lexicals = StringViewBuilder::with_capacity(len);
    for index in 0..len {
        match write(index, &mut lexicals) {
            Ok(()) => {}
            // A partially written value becomes the content of the null slot.
            Err(fmt::Error) => lexicals.append_null(),
        }
    }
    lexicals.finish()
}

impl FamilyArray for GeometryFamilyArray {
    type Family = GeometryFamily;

    fn from_array_unchecked(array: ArrayRef) -> Self {
        let struct_array = array.as_struct();
        let geometries = GeometryArray::try_from((
            struct_array.column(0).as_ref(),
            GEOMETRY_TYPE.clone(),
        ))
        .expect("Array of the geometry family must contain a GeoArrow geometry array");
        let crss = struct_array.column(1).as_string::<i32>().clone();
        let formats = struct_array.column(2).as_primitive::<UInt8Type>().clone();
        let lexicals = struct_array.column(3).as_string_view().clone();
        let kinds = struct_array.column(4).as_primitive::<UInt8Type>().clone();
        let exact = struct_array.column(5).as_boolean().clone();
        Self {
            array,
            geometries,
            crss,
            formats,
            lexicals,
            kinds,
            exact,
        }
    }

    fn inner_ref(&self) -> &ArrayRef {
        &self.array
    }

    fn into_array_ref(self) -> ArrayRef {
        self.array
    }

    fn pretty_print(&self) -> Result<StringArray, ArrowError> {
        Ok((0..self.array.len()).map(|i| self.lexical(i)).collect())
    }

    fn effective_boolean_value(&self) -> Result<BooleanArray, ArrowError> {
        Ok(BooleanArray::new_null(self.array.len()))
    }

    fn literal_data_types(&self) -> Result<StringArray, ArrowError> {
        Ok((0..self.array.len())
            .map(|i| self.array.is_valid(i).then(|| self.format(i).datatype()))
            .collect())
    }

    fn cast_to_plain_term_array(&self) -> Result<PlainTermArray, ArrowError> {
        let values = self.pretty_print()?;
        let datatypes = self.literal_data_types()?;
        let nulls = values.nulls().cloned();
        PlainTermArray::try_new_literals(
            values,
            datatypes,
            StringArray::new_null(self.array.len()),
            nulls,
        )
    }

    fn cast_to_sortable_bytes(&self) -> Result<BinaryArray, ArrowError> {
        let len = self.array.len();
        let mut builder = GenericBinaryBuilder::<i32>::with_capacity(len, len * 16);
        for i in 0..len {
            match self.lexical(i) {
                // Prefixed with the format, such that each literal has distinct bytes.
                Some(lexical) => builder.append_value(
                    [&[self.formats.value(i)], lexical.as_bytes()].concat(),
                ),
                None => builder.append_null(),
            }
        }
        Ok(builder.finish())
    }

    fn comparator(&self, other: &Self) -> Option<FamilyComparator> {
        let lhs_values = self.geometries().clone();
        let lhs_nulls = self.null_buffer();

        let rhs_values = other.geometries().clone();
        let rhs_nulls = other.null_buffer();

        let inner = Box::new(move |i, j| {
            if lhs_values
                .value(i)
                .is_ok_and(|lhs| rhs_values.value(j).is_ok_and(|rhs| lhs == rhs))
            {
                Some(Ordering::Equal)
            } else {
                None
            }
        });

        if lhs_nulls.null_count() > 0 || rhs_nulls.null_count() > 0 {
            Some(make_null_aware_comparator(lhs_nulls, rhs_nulls, inner))
        } else {
            Some(inner)
        }
    }
}

impl From<GeometryArray> for GeometryFamilyArray {
    /// Creates `geo:wktLiteral`s for computed geometries in CRS84. Rows whose geometry cannot be
    /// written as WKT (e.g., with non-finite coordinates) are null.
    fn from(geometries: GeometryArray) -> Self {
        let crss = StringArray::new_null(geometries.len());
        Self::from_computed(geometries, crss, |_| true)
            .expect("The fields have the same length")
    }
}

impl From<(GeometryArray, StringArray)> for GeometryFamilyArray {
    /// Creates `geo:wktLiteral`s for computed geometries in the given coordinate reference systems,
    /// which the literals declare (e.g., `<http://www.opengis.net/def/crs/EPSG/0/3857> POINT(1 2)`).
    /// Null coordinate reference systems are CRS84, which is not declared.
    fn from((geometries, crss): (GeometryArray, StringArray)) -> Self {
        Self::from_computed(geometries, crss, |_| true)
            .expect("The fields have the same length")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use datafusion::arrow::compute::nullif;
    use geo_traits::{CoordTrait, MultiPointTrait, PointTrait};

    const EPSG_4326: &str = "http://www.opengis.net/def/crs/EPSG/0/4326";
    const EPSG_25832: &str = "http://www.opengis.net/def/crs/EPSG/0/25832";

    /// A GML 3.2 curve, which `geof:asGML` returns as it is.
    const GML32_ARC: &str = r#"<gml:Curve gml:id="c" xmlns:gml="http://www.opengis.net/gml/3.2" srsName="http://www.opengis.net/def/crs/OGC/1.3/CRS84"><gml:segments><gml:Arc><gml:posList>1 0 0 1 -1 0</gml:posList></gml:Arc></gml:segments></gml:Curve>"#;

    const GML_POINT: &str = r#"<gml:Point xmlns:gml="http://www.opengis.net/ont/gml" srsName="http://www.opengis.net/def/crs/OGC/1.3/CRS84"><gml:pos>-83.4 34.3</gml:pos></gml:Point>"#;

    fn literals(values: &[(&str, &str)]) -> PlainTermArray {
        PlainTermArray::try_new_literals(
            StringArray::from(values.iter().map(|(v, _)| *v).collect::<Vec<_>>()),
            StringArray::from(values.iter().map(|(_, d)| *d).collect::<Vec<_>>()),
            StringArray::new_null(values.len()),
            None,
        )
        .unwrap()
    }

    fn wkt_terms(values: &[&str]) -> PlainTermArray {
        literals(
            &values
                .iter()
                .map(|v| (*v, GEO_WKT_LITERAL))
                .collect::<Vec<_>>(),
        )
    }

    fn geojson_terms(values: &[&str]) -> PlainTermArray {
        PlainTermArray::try_new_literals(
            StringArray::from(values.to_vec()),
            StringArray::from(vec![GEO_GEOJSON_LITERAL; values.len()]),
            StringArray::new_null(values.len()),
            None,
        )
        .unwrap()
    }

    fn same_wkt(actual: &str, expected: &str) -> bool {
        let strip = |s: &str| s.split_whitespace().collect::<String>();
        strip(actual) == strip(expected)
    }

    fn stored_point(array: &GeometryFamilyArray, index: usize) -> (f64, f64) {
        let geometry = array.geometries().value(index).unwrap();
        let Kind::Point(point) = geometry.as_type() else {
            panic!("Expected a point");
        };
        let coord = point.coord().unwrap();
        (coord.x(), coord.y())
    }

    fn parse_point(lexical: &str) -> (Option<String>, f64, f64) {
        let literal = parse_wkt_literal(lexical).unwrap();
        let Kind::Point(point) = literal.geometry.as_type() else {
            panic!("Expected a point");
        };
        let coord = point.coord().unwrap();
        (literal.crs, coord.x(), coord.y())
    }

    fn assert_close(actual: (f64, f64), expected: (f64, f64), tolerance: f64) {
        assert!(
            (actual.0 - expected.0).abs() < tolerance
                && (actual.1 - expected.1).abs() < tolerance,
            "{actual:?} is not within {tolerance} of {expected:?}"
        );
    }

    #[test]
    fn parses_wkt() {
        assert!(parse_wkt("POINT(10 20)").is_some());
        assert!(parse_wkt("POLYGON ((0 0, 10 0, 10 10, 0 0))").is_some());
        assert!(parse_wkt(&format!("<{CRS84}> POINT(1 2)")).is_some());
        // The same identifiers of CRS84 as in GML literals are accepted.
        assert!(parse_wkt("<urn:ogc:def:crs:OGC:1.3:CRS84> POINT(1 2)").is_some());
        assert!(parse_wkt("<urn:ogc:def:crs:OGC::CRS84> POINT(1 2)").is_some());
    }

    #[test]
    fn rejects_unsupported() {
        assert!(parse_wkt("POINT(a b)").is_none());
        assert!(parse_wkt("NOT WKT").is_none());
    }

    #[test]
    fn parses_wkt_literals() {
        let plain = parse_wkt_literal("POINT(10 20)").unwrap();
        assert_eq!(plain.crs, None);

        let crs84 = parse_wkt_literal(&format!("<{CRS84}> POINT(1 2)")).unwrap();
        assert_eq!(crs84.crs.as_deref(), Some(CRS84));
        // The other identifiers of CRS84 are written as the IRI.
        let urn = parse_wkt_literal("<urn:ogc:def:crs:OGC::CRS84> POINT(1 2)").unwrap();
        assert_eq!(urn.crs.as_deref(), Some(CRS84));

        let epsg = parse_wkt_literal(&format!("<{EPSG_4326}> POINT(55.7 12.6)")).unwrap();
        assert_eq!(epsg.crs.as_deref(), Some(EPSG_4326));

        assert!(parse_wkt_literal("POLYGON ((0 0, 10 0, 10 10, 0 0))").is_ok());
    }

    #[test]
    fn rejects_invaid() {
        assert!(parse_wkt_literal("POINT(a b)").is_err());
        assert!(parse_wkt_literal("NOT WKT").is_err());
        assert!(parse_wkt_literal("<unterminated POINT(1 2)").is_err());
        assert!(parse_wkt_literal("<> POINT(1 2)").is_err());
        assert!(parse_wkt_literal(&format!("<{EPSG_4326}> NOT WKT")).is_err());
    }

    #[test]
    fn creates_mixed_geometry_array() {
        let array = GeometryFamily::create_array_from_plain_term(&wkt_terms(&[
            "POINT (10 20)",
            "POLYGON ((0 0, 10 0, 10 10, 0 0))",
            "LINESTRING (0 0, 1 1)",
            "garbage",
        ]))
        .unwrap();

        assert_eq!(array.inner_ref().data_type(), GeometryFamily::data_type());
        assert_eq!(array.geometries().len(), 4);

        let point = array.geometries().value(0).unwrap();
        let Kind::Point(point) = point.as_type() else {
            panic!("Expected a point");
        };
        let coord = point.coord().unwrap();
        assert_eq!((coord.x(), coord.y()), (10.0, 20.0));

        assert!(matches!(
            array.geometries().value(1).unwrap().as_type(),
            Kind::Polygon(_)
        ));
        assert!(matches!(
            array.geometries().value(2).unwrap().as_type(),
            Kind::LineString(_)
        ));
        assert!(array.geometries().is_null(3));
        assert_eq!(array.null_buffer().null_count(), 1);
    }

    #[test]
    fn survives_from_array_unchecked() {
        let array =
            GeometryFamily::create_array_from_plain_term(&wkt_terms(&["POINT (1 2)"]))
                .unwrap();

        let rebuilt = GeometryFamilyArray::from_array_unchecked(array.into_array_ref());
        assert_eq!(rebuilt.lexical(0), Some("POINT (1 2)"));

        let epsg = format!("<{EPSG_4326}> POINT(1 2)");
        let array = GeometryFamily::create_array_from_plain_term(&wkt_terms(&[&epsg]))
            .expect("Literal should be valid");
        let rebuilt = GeometryFamilyArray::from_array_unchecked(array.into_array_ref());
        assert_eq!(rebuilt.crs_array().value(0), EPSG_4326);
        assert_close(stored_point(&rebuilt, 0), (1., 2.), 1e-9);
        assert_eq!(rebuilt.lexical(0), Some(epsg.as_str()));
    }

    #[test]
    fn rejects_foreign_datatype() {
        let input = PlainTermArray::try_new_literals(
            StringArray::from(vec!["1"]),
            StringArray::from(vec!["http://www.w3.org/2001/XMLSchema#integer"]),
            StringArray::new_null(1),
            None,
        )
        .unwrap();
        assert!(GeometryFamily::create_array_from_plain_term(&input).is_err());
    }

    #[test]
    fn roundtrips_to_plain_terms() {
        let values = [
            "Point(10.0 20)".to_owned(),
            "POLYGON ((0 0, 10 0, 10 10, 0 0))".to_owned(),
            format!("<{CRS84}> POINT(1 2)"),
            format!("<{EPSG_4326}> POINT(55.7 12.6)"),
            format!("<{EPSG_25832}> POINT(724000 6176000)"),
            "garbage".to_owned(),
        ];
        let array = GeometryFamily::create_array_from_plain_term(&wkt_terms(
            &values.iter().map(String::as_str).collect::<Vec<_>>(),
        ))
        .unwrap();
        let plain = array.cast_to_plain_term_array().unwrap();
        let parts = plain.as_parts();

        // The lexical forms are kept as they are, including their coordinate reference system.
        for (index, value) in values.iter().take(5).enumerate() {
            assert_eq!(parts.value.value(index), value);
            assert_eq!(parts.data_type.value(index), GEO_WKT_LITERAL);
        }
        assert!(parts.struct_array.is_null(5));

        let (crs, x, y) = parse_point(parts.value.value(3));
        assert_eq!(crs.as_deref(), Some(EPSG_4326));
        assert_close((x, y), (55.7, 12.6), 1e-9);
        assert_eq!(array.crs_array().value(4), EPSG_25832);
        assert_close(stored_point(&array, 4), (724_000.0, 6_176_000.0), 1e-3);
        let crss = array.crs_iter().take(5).collect::<Vec<_>>();
        assert_eq!(crss, [CRS84, CRS84, CRS84, EPSG_4326, EPSG_25832]);
    }

    #[test]
    fn converts_literals_in_other_coordinate_reference_systems() {
        let epsg = format!("<{EPSG_25832}> POINT(724000 6176000)");
        let array = create(&[(&epsg, GEO_WKT_LITERAL), ("POINT(1 2)", GEO_WKT_LITERAL)]);

        // GML keeps the coordinate reference system as the srsName.
        let gml = array.to_format(GeometryFormat::Gml).unwrap();
        let gml_literal = gml.lexical(0).unwrap();
        assert!(
            gml_literal.contains(&format!(r#"srsName="{EPSG_25832}""#)),
            "{gml_literal}"
        );
        let reparsed = create(&[(gml_literal, GEO_GML_LITERAL)]);
        assert_eq!(reparsed.crs_array().value(0), EPSG_25832);
        assert_eq!(stored_point(&reparsed, 0), (724_000.0, 6_176_000.0));
        assert_eq!(
            reparsed.to_format(GeometryFormat::Wkt).unwrap().lexical(0),
            Some(format!("<{EPSG_25832}> POINT(724000 6176000)").as_str())
        );
        for format in [GeometryFormat::GeoJson, GeometryFormat::Kml] {
            // GeoJSON and KML are always in CRS84, so the geometries must be reprojected.
            let converted = array.to_format(format).unwrap();
            assert_eq!(converted.lexical(0), None, "{format:?}");
            assert!(converted.lexical(1).is_some(), "{format:?}");
        }

        // WKT literals written anew declare their coordinate reference system.
        let mut builder = GeometryBuilder::new(GEOMETRY_TYPE.clone());
        for value in ["POINT (1 2)", "POINT (3 4)"] {
            builder
                .push_geometry(Some(&parse_wkt(value).unwrap()))
                .unwrap();
        }
        let crss = StringArray::from(vec![Some(EPSG_25832), None]);
        let computed = GeometryFamilyArray::from((builder.finish(), crss));
        assert_eq!(
            computed.lexical(0),
            Some(format!("<{EPSG_25832}> POINT(1 2)").as_str())
        );
        assert_eq!(computed.lexical(1), Some("POINT(3 4)"));
        let gml = GeometryFamilyArray::from_array_unchecked(
            create(&[(GML_POINT, GEO_GML_LITERAL)]).into_array_ref(),
        );
        assert_eq!(
            gml.to_format(GeometryFormat::Wkt).unwrap().lexical(0),
            Some("POINT(-83.4 34.3)")
        );
    }

    #[test]
    fn creates_array_from_wkt_and_gml() {
        let array = GeometryFamily::create_array_from_plain_term(&literals(&[
            ("POINT (10 20)", GEO_WKT_LITERAL),
            (GML_POINT, GEO_GML_LITERAL),
            ("<gml:Point>", GEO_GML_LITERAL),
            ("", GEO_GML_LITERAL),
        ]))
        .unwrap();

        let point = array.geometries().value(1).unwrap();
        let Kind::Point(point) = point.as_type() else {
            panic!("Expected a point");
        };
        let coord = point.coord().unwrap();
        assert_eq!((coord.x(), coord.y()), (-83.4, 34.3));

        assert!(array.geometries().is_null(2));
        assert!(matches!(
            array.geometries().value(3).unwrap().as_type(),
            Kind::GeometryCollection(_)
        ));

        let datatypes = array.literal_data_types().unwrap();
        assert_eq!(datatypes.value(0), GEO_WKT_LITERAL);
        assert_eq!(datatypes.value(1), GEO_GML_LITERAL);
        assert!(datatypes.is_null(2));
        assert_eq!(datatypes.value(3), GEO_GML_LITERAL);
    }

    #[test]
    fn roundtrips_gml_to_plain_terms() {
        let array = GeometryFamily::create_array_from_plain_term(&literals(&[
            (GML_POINT, GEO_GML_LITERAL),
            ("POINT (1 2)", GEO_WKT_LITERAL),
        ]))
        .unwrap();
        let rebuilt = GeometryFamilyArray::from_array_unchecked(array.into_array_ref());
        let plain = rebuilt.cast_to_plain_term_array().unwrap();
        let parts = plain.as_parts();

        assert_eq!(parts.data_type.value(0), GEO_GML_LITERAL);
        assert_eq!(parts.value.value(0), GML_POINT);
        assert_eq!(parts.data_type.value(1), GEO_WKT_LITERAL);
        assert_eq!(parts.value.value(1), "POINT (1 2)");
    }

    #[test]
    fn sortable_bytes_distinguish_literals() {
        let array = GeometryFamily::create_array_from_plain_term(&literals(&[
            ("POINT (1 2)", GEO_WKT_LITERAL),
            ("POINT(1 2)", GEO_WKT_LITERAL),
            ("POINT (1 2)", GEO_WKT_LITERAL),
            ("", GEO_GML_LITERAL),
            ("garbage", GEO_WKT_LITERAL),
        ]))
        .unwrap();
        let bytes = array.cast_to_sortable_bytes().unwrap();

        assert_ne!(bytes.value(0), bytes.value(1));
        assert_eq!(bytes.value(0), bytes.value(2));
        assert_eq!(bytes.value(3), [GeometryFormat::Gml.id()]);
        assert!(bytes.is_null(4));
    }

    fn create(values: &[(&str, &str)]) -> GeometryFamilyArray {
        GeometryFamily::create_array_from_plain_term(&literals(values)).unwrap()
    }

    /// Converts the literals to `format` and returns the lexical forms (`None` for null rows).
    fn convert(values: &[(&str, &str)], format: GeometryFormat) -> Vec<Option<String>> {
        let converted = create(values).to_format(format).unwrap();
        (0..values.len())
            .map(|i| converted.lexical(i).map(str::to_owned))
            .collect()
    }

    #[test]
    fn converts_to_other_formats() {
        let array = create(&[
            ("POINT (1 2)", GEO_WKT_LITERAL),
            (GML_POINT, GEO_GML_LITERAL),
            ("garbage", GEO_WKT_LITERAL),
        ]);

        let gml = array.to_format(GeometryFormat::Gml).unwrap();
        let datatypes = gml.literal_data_types().unwrap();
        assert_eq!(datatypes.value(0), GEO_GML_LITERAL);
        assert_eq!(datatypes.value(1), GEO_GML_LITERAL);
        assert!(datatypes.is_null(2));
        assert_eq!(parse_gml(gml.lexical(0).unwrap()), parse_wkt("POINT (1 2)"));

        let wkt = gml.to_format(GeometryFormat::Wkt).unwrap();
        assert_eq!(wkt.literal_data_types().unwrap().value(1), GEO_WKT_LITERAL);
        assert_eq!(wkt.lexical(0), Some("POINT(1 2)"));
        assert_eq!(wkt.lexical(1), Some("POINT(-83.4 34.3)"));
        assert_eq!(wkt.lexical(2), None);
    }

    #[test]
    fn keeps_literals_that_have_the_format() {
        // The arc would be linearized if the literal was written anew.
        assert_eq!(
            convert(&[(GML32_ARC, GEO_GML_LITERAL)], GeometryFormat::Gml),
            [Some(GML32_ARC.to_owned())]
        );
        assert_eq!(
            convert(&[("Point(10.0 20)", GEO_WKT_LITERAL)], GeometryFormat::Wkt),
            [Some("Point(10.0 20)".to_owned())]
        );
        // The values after the third and the properties would be dropped.
        for (value, datatype, format) in [
            (
                r#"{"type":"Point","coordinates":[1,2,3,4]}"#,
                GEO_GEOJSON_LITERAL,
                GeometryFormat::GeoJson,
            ),
            (
                r#"<Point xmlns="http://www.opengis.net/kml/2.2"><extrude>1</extrude><coordinates>1,2</coordinates></Point>"#,
                GEO_KML_LITERAL,
                GeometryFormat::Kml,
            ),
        ] {
            assert_eq!(
                convert(&[(value, datatype)], format),
                [Some(value.to_owned())]
            );
        }
    }

    #[test]
    fn rewrites_geojson_and_kml_that_does_not_conform() {
        let converted = convert(
            &[
                (
                    r#"{"type":"Feature","properties":{},"geometry":{"type":"Point","coordinates":[1,2]}}"#,
                    GEO_GEOJSON_LITERAL,
                ),
                ("", GEO_GEOJSON_LITERAL),
            ],
            GeometryFormat::GeoJson,
        );
        assert_eq!(
            converted,
            [
                Some(r#"{"type":"Point","coordinates":[1,2]}"#.to_owned()),
                Some(r#"{"type":"GeometryCollection","geometries":[]}"#.to_owned()),
            ]
        );

        let point = r#"<Point xmlns="http://www.opengis.net/kml/2.2"><coordinates>1,2</coordinates></Point>"#;
        let converted = convert(
            &[
                (
                    "<Placemark><Point><coordinates>1,2</coordinates></Point></Placemark>",
                    GEO_KML_LITERAL,
                ),
                (
                    "<Point><coordinates>1,2</coordinates></Point>",
                    GEO_KML_LITERAL,
                ),
            ],
            GeometryFormat::Kml,
        );
        assert_eq!(converted, [Some(point.to_owned()), Some(point.to_owned())]);
    }

    #[test]
    fn keeps_collections_with_a_single_member() {
        let collection = "GEOMETRYCOLLECTION (POINT (1 2))";
        let gml = convert(&[(collection, GEO_WKT_LITERAL)], GeometryFormat::Gml);
        let gml = gml[0].as_deref().unwrap();
        assert!(gml.starts_with("<gml:MultiGeometry"), "{gml}");
        assert_eq!(parse_gml(gml), parse_wkt(collection));

        let multi_geometry = "<MultiGeometry><geometryMember><Point><pos>1 2</pos></Point></geometryMember></MultiGeometry>";
        assert_eq!(
            convert(&[(multi_geometry, GEO_GML_LITERAL)], GeometryFormat::Wkt),
            [Some("GEOMETRYCOLLECTION(POINT(1 2))".to_owned())]
        );
    }

    #[test]
    fn stores_geometries_that_geoarrow_cannot_represent() {
        // GeoArrow panics on these or cannot nest collections. The literals keep all details.
        for value in [
            "MULTIPOLYGON(((0 0,1 0,1 1,0 0)),EMPTY)",
            "MULTIPOLYGON(EMPTY)",
            "GEOMETRYCOLLECTION(POINT(0 0),GEOMETRYCOLLECTION(POINT(1 2),POINT(3 4)))",
        ] {
            // The second row reveals misaligned rows.
            let array =
                create(&[(value, GEO_WKT_LITERAL), ("POINT (9 9)", GEO_WKT_LITERAL)]);
            assert_eq!(array.lexical(0), Some(value));
            assert_eq!(array.lexical(1), Some("POINT (9 9)"));
            assert!(!array.geometries().is_null(1));

            let gml = array.to_format(GeometryFormat::Gml).unwrap();
            let wkt = gml.to_format(GeometryFormat::Wkt).unwrap();
            assert_eq!(wkt.lexical(0), Some(value));
        }

        let multi_surface = "<MultiSurface><surfaceMember><Polygon><exterior><LinearRing><posList>0 0 1 0 1 1 0 0</posList></LinearRing></exterior></Polygon></surfaceMember><surfaceMember><Polygon/></surfaceMember></MultiSurface>";
        assert_eq!(
            convert(&[(multi_surface, GEO_GML_LITERAL)], GeometryFormat::Wkt),
            [Some("MULTIPOLYGON(((0 0,1 0,1 1,0 0)),EMPTY)".to_owned())]
        );

        let multi_point = "<MultiPoint><pointMember><Point><pos>1 2</pos></Point></pointMember><pointMember><Point/></pointMember></MultiPoint>";
        assert_eq!(
            convert(&[(multi_point, GEO_GML_LITERAL)], GeometryFormat::Wkt),
            [Some("MULTIPOINT((1 2),EMPTY)".to_owned())]
        );
        // GeoArrow keeps the empty point.
        let array = create(&[(multi_point, GEO_GML_LITERAL)]);
        let geometry = array.geometries().value(0).unwrap();
        let Kind::MultiPoint(stored) = geometry.as_type() else {
            panic!("Expected a multi point");
        };
        let points = stored
            .points()
            .map(|p| p.coord().is_some())
            .collect::<Vec<_>>();
        assert_eq!(points, [true, false]);

        // The members of a collection must have the same dimension.
        let mixed = create(&[(
            "GEOMETRYCOLLECTION(POINT Z(1 2 3),POINT(1 2))",
            GEO_WKT_LITERAL,
        )]);
        assert_eq!(mixed.lexical(0), None);
    }

    #[test]
    fn nulls_only_the_rows_that_cannot_be_written() {
        // GML has no M values, which must not be dropped silently.
        let converted = convert(
            &[
                ("POINT M (1 2 3)", GEO_WKT_LITERAL),
                ("POINT ZM (1 2 3 4)", GEO_WKT_LITERAL),
                ("POINT Z (1 2 3)", GEO_WKT_LITERAL),
            ],
            GeometryFormat::Gml,
        );
        assert_eq!(converted[0], None);
        assert_eq!(converted[1], None);
        assert_eq!(
            parse_gml(converted[2].as_deref().unwrap()),
            parse_wkt("POINT Z (1 2 3)")
        );
    }

    #[test]
    fn keeps_null_rows_null() {
        let array = create(&[
            ("POINT (1 2)", GEO_WKT_LITERAL),
            ("POINT (3 4)", GEO_WKT_LITERAL),
        ]);
        // The struct is null, while the geometry is not.
        let mask = BooleanArray::from(vec![true, false]);
        let nulled = GeometryFamilyArray::from_array_unchecked(
            nullif(array.inner_ref().as_ref(), &mask).unwrap(),
        );

        let converted = nulled.to_format(GeometryFormat::Gml).unwrap();
        assert_eq!(converted.lexical(0), None);
        assert!(converted.lexical(1).is_some());
        assert_eq!(converted.null_buffer().null_count(), 1);
    }

    #[test]
    fn writes_computed_geometries_as_wkt() {
        let infinite = Point::from_coord(Coord {
            x: f64::INFINITY,
            y: 1.0,
            z: None,
            m: None,
        });
        let mut builder = GeometryBuilder::new(GEOMETRY_TYPE.clone());
        builder
            .push_geometry(Some(&parse_wkt("POINT (1e300 2)").unwrap()))
            .unwrap();
        builder.push_geometry(Some(&Wkt::Point(infinite))).unwrap();
        let array = GeometryFamilyArray::from(builder.finish());

        assert_eq!(array.lexical(0), Some("POINT(1e300 2)"));
        assert_eq!(
            array.literal_data_types().unwrap().value(0),
            GEO_WKT_LITERAL
        );
        // Non-finite coordinates cannot be written.
        assert_eq!(array.lexical(1), None);
    }

    #[test]
    fn writes_short_numbers() {
        for (value, expected) in [
            (0.0, "0"),
            (-1.5, "-1.5"),
            (123456.789, "123456.789"),
            (1e20, "100000000000000000000"),
            (1e21, "1e21"),
            (1e300, "1e300"),
            (1e-7, "0.0000001"),
            (-1.5e-8, "-1.5e-8"),
        ] {
            let mut out = String::new();
            write_number(&mut out, value).unwrap();
            assert_eq!(out, expected);
            assert_eq!(out.parse::<f64>().unwrap(), value);
        }
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(write_number(&mut String::new(), value).is_err());
        }
    }

    #[test]
    fn parses_geojson_point() {
        let geometry =
            parse_geojson(r#"{"type":"Point","coordinates":[10,20]}"#).unwrap();
        assert!(same_wkt(&geometry.to_string(), "POINT (10 20)"));
    }

    #[test]
    fn rejects_invalid_geojson() {
        assert!(parse_geojson("not JSON").is_none());
        assert!(parse_geojson(r#"{"type":"FeatureCollection","features":[]}"#).is_none());
    }

    #[test]
    fn converts_geojson_to_wkt_literal() {
        let geojson = r#"{"type":"Point","coordinates":[10,20]}"#;
        let array =
            GeometryFamily::create_array_from_plain_term(&geojson_terms(&[geojson]))
                .unwrap();

        // The literal keeps its lexical form and datatype.
        let plain = array.cast_to_plain_term_array().unwrap();
        assert_eq!(plain.as_parts().value.value(0), geojson);
        assert_eq!(plain.as_parts().data_type.value(0), GEO_GEOJSON_LITERAL);

        let wkt = array.to_format(GeometryFormat::Wkt).unwrap();
        let plain = wkt.cast_to_plain_term_array().unwrap();
        assert_eq!(plain.as_parts().value.value(0), "POINT(10 20)");
        assert_eq!(plain.as_parts().data_type.value(0), GEO_WKT_LITERAL);
    }

    #[test]
    fn parses_geojson_geometry_collection() {
        let geometry = parse_geojson(
            r#"{
                "type": "GeometryCollection",
                "geometries": [
                    {
                        "type": "Point",
                        "coordinates": [10, 20]
                    },
                    {
                        "type": "LineString",
                        "coordinates": [[0, 0], [1, 1]]
                    }
                ]
            }"#,
        )
        .unwrap();

        let wkt = geometry.to_string();
        assert!(wkt.starts_with("GEOMETRYCOLLECTION"));
        assert!(wkt.contains("POINT"));
        assert!(wkt.contains("LINESTRING"));
    }

    #[test]
    fn parses_kml_point() {
        let geometry = parse_kml(
            r#"
            <Point>
            <coordinates>10,20,0</coordinates>
            </Point>
            "#,
        )
        .unwrap();
        // The altitude is kept.
        assert!(same_wkt(&geometry.to_string(), "POINT Z (10 20 0)"));
    }

    #[test]
    fn parses_kml_polygon() {
        let geometry = parse_kml(
            r#"
            <Polygon>
            <outerBoundaryIs>
                <LinearRing>
                <coordinates>
                    0,0,0 10,0,0 10,10,0 0,0,0
                </coordinates>
                </LinearRing>
            </outerBoundaryIs>
            </Polygon>
            "#,
        )
        .unwrap();

        assert!(geometry.to_string().contains("POLYGON"));
    }

    #[test]
    fn parses_kml_document_as_geometry_collection() {
        let geometry = parse_kml(
            r#"
            <Document>
            <Placemark>
                <Point>
                <coordinates>10,20,0</coordinates>
                </Point>
            </Placemark>
            <Placemark>
                <Point>
                <coordinates>5,2,0</coordinates>
                </Point>
            </Placemark>
            </Document>
            "#,
        )
        .unwrap();

        assert!(geometry.to_string().contains("GEOMETRYCOLLECTION"));
    }

    #[test]
    fn parses_kml_folder_as_geometry_collection() {
        let geometry = parse_kml(
            r#"
            <Folder>
            <Point>
                <coordinates>10,20,0</coordinates>
            </Point>
            <Point>
                <coordinates>5,2,0</coordinates>
            </Point>
            </Folder>
            "#,
        )
        .unwrap();

        assert!(geometry.to_string().starts_with("GEOMETRYCOLLECTION"));
    }

    #[test]
    fn rewrites_gml_that_does_not_conform_to_gml32() {
        let rewritten = |gml: &str| {
            let converted = convert(&[(gml, GEO_GML_LITERAL)], GeometryFormat::Gml);
            let converted = converted[0].clone().unwrap();
            assert_ne!(converted, gml);
            assert!(gml::conforms(&converted), "{converted}");
            assert_eq!(parse_gml(&converted), parse_gml(gml));
        };
        // Without the GML 3.2 namespace
        rewritten(GML_POINT);
        rewritten(&GML32_ARC.replace("/gml/3.2", "/gml"));
        // GML 2
        rewritten(
            r#"<gml:Polygon gml:id="p" xmlns:gml="http://www.opengis.net/gml/3.2" srsName="http://www.opengis.net/def/crs/OGC/1.3/CRS84"><gml:outerBoundaryIs><gml:LinearRing gml:id="r"><gml:coordinates>0,0 1,0 1,1 0,0</gml:coordinates></gml:LinearRing></gml:outerBoundaryIs></gml:Polygon>"#,
        );
        // Missing, invalid, or duplicate ids, or a missing coordinate reference system
        rewritten(&GML32_ARC.replace(r#" gml:id="c""#, ""));
        rewritten(&GML32_ARC.replace(r#"gml:id="c""#, r#"gml:id="1c""#));
        rewritten(&GML32_ARC.replace(
            r#" srsName="http://www.opengis.net/def/crs/OGC/1.3/CRS84""#,
            "",
        ));
        rewritten(
            r#"<gml:MultiPoint gml:id="a" xmlns:gml="http://www.opengis.net/gml/3.2" srsName="http://www.opengis.net/def/crs/OGC/1.3/CRS84"><gml:pointMember><gml:Point gml:id="a"><gml:pos>1 2</gml:pos></gml:Point></gml:pointMember></gml:MultiPoint>"#,
        );
        // The arc is linearized.
        let converted = convert(
            &[(&GML32_ARC.replace(r#" gml:id="c""#, ""), GEO_GML_LITERAL)],
            GeometryFormat::Gml,
        );
        assert!(converted[0].as_deref().unwrap().contains("<gml:LineString"));
    }

    #[test]
    fn stores_the_kind_and_whether_the_geometry_is_exact() {
        let multi_point = "<MultiPoint><pointMember><Point><pos>1 2</pos></Point></pointMember><pointMember><Point/></pointMember></MultiPoint>";
        let array = create(&[
            ("POINT (1 2)", GEO_WKT_LITERAL),
            ("GEOMETRYCOLLECTION (POINT (1 2))", GEO_WKT_LITERAL),
            ("MULTIPOLYGON(((0 0,1 0,1 1,0 0)),EMPTY)", GEO_WKT_LITERAL),
            (multi_point, GEO_GML_LITERAL),
            ("garbage", GEO_WKT_LITERAL),
        ]);
        let kinds = (0..5).map(|i| array.kind(i)).collect::<Vec<_>>();
        assert_eq!(
            kinds,
            [
                Some(GeometryKind::Point),
                // GeoArrow stores the member, but the kind is the one of the literal.
                Some(GeometryKind::GeometryCollection),
                Some(GeometryKind::MultiPolygon),
                Some(GeometryKind::MultiPoint),
                None,
            ]
        );
        let exact = (0..5).map(|i| array.exact.value(i)).collect::<Vec<_>>();
        assert_eq!(exact, [true, false, false, true, false]);

        // The kind and the exactness survive a conversion.
        let converted = GeometryFamilyArray::from_array_unchecked(
            array
                .to_format(GeometryFormat::Gml)
                .unwrap()
                .into_array_ref(),
        );
        assert_eq!(converted.kind(1), Some(GeometryKind::GeometryCollection));
        assert!(converted.exact.value(0) && !converted.exact.value(1));
    }

    #[test]
    fn gives_collections_the_dimension_of_their_members() {
        // This literal used to be unbound, as the collection is not tagged as three dimensional.
        let collection = "GEOMETRYCOLLECTION (POINT Z (1 2 3))";
        let array = create(&[(collection, GEO_WKT_LITERAL)]);
        assert_eq!(array.lexical(0), Some(collection));
        assert_eq!(array.kind(0), Some(GeometryKind::GeometryCollection));

        let wkt = array.to_format(GeometryFormat::Wkt).unwrap();
        assert_eq!(wkt.lexical(0), Some(collection));
        let gml = array.to_format(GeometryFormat::Gml).unwrap();
        let gml = gml.lexical(0).unwrap();
        assert!(gml.contains(r#"srsDimension="3""#), "{gml}");
        assert_eq!(
            parse_gml(gml),
            parse_wkt("GEOMETRYCOLLECTION Z (POINT Z (1 2 3))")
        );
        assert_eq!(
            GeometryFormat::Wkt.parse(collection),
            parse_wkt("GEOMETRYCOLLECTION Z (POINT Z (1 2 3))")
        );
    }

    #[test]
    fn converts_converted_literals_again() {
        let multi_point = "<MultiPoint><pointMember><Point><pos>1 2</pos></Point></pointMember><pointMember><Point/></pointMember></MultiPoint>";
        // The collection with a single member is not exact, so its WKT literal is parsed again.
        let collection = format!(
            "<MultiGeometry><geometryMember>{multi_point}</geometryMember></MultiGeometry>"
        );
        let array = create(&[
            (multi_point, GEO_GML_LITERAL),
            (&collection, GEO_GML_LITERAL),
            ("MULTIPOINT((1 2),EMPTY)", GEO_WKT_LITERAL),
        ]);
        let wkt = array.to_format(GeometryFormat::Wkt).unwrap();
        assert_eq!(wkt.lexical(0), Some("MULTIPOINT((1 2),EMPTY)"));
        assert_eq!(
            wkt.lexical(1),
            Some("GEOMETRYCOLLECTION(MULTIPOINT((1 2),EMPTY))")
        );
        assert!(!wkt.exact.value(1));
        let gml = wkt.to_format(GeometryFormat::Gml).unwrap();
        assert_eq!(parse_gml(gml.lexical(0).unwrap()), parse_gml(multi_point));
        assert_eq!(parse_gml(gml.lexical(1).unwrap()), parse_gml(&collection));
        assert_eq!(parse_gml(gml.lexical(2).unwrap()), parse_gml(multi_point));

        // The same holds for GeoJSON and KML.
        let array = create(&[
            ("GEOMETRYCOLLECTION (POINT (1 2))", GEO_WKT_LITERAL),
            ("MULTIPOLYGON(((0 0,1 0,1 1,0 0)),EMPTY)", GEO_WKT_LITERAL),
        ]);
        for format in [GeometryFormat::GeoJson, GeometryFormat::Kml] {
            let converted = array.to_format(format).unwrap();
            let wkt = converted.to_format(GeometryFormat::Wkt).unwrap();
            assert_eq!(
                wkt.lexical(0),
                Some("GEOMETRYCOLLECTION(POINT(1 2))"),
                "{format:?}"
            );
            let expected = match format {
                // KML has no multi polygons.
                GeometryFormat::Kml => {
                    "GEOMETRYCOLLECTION(POLYGON((0 0,1 0,1 1,0 0)),POLYGON EMPTY)"
                }
                _ => "MULTIPOLYGON(((0 0,1 0,1 1,0 0)),EMPTY)",
            };
            assert_eq!(wkt.lexical(1), Some(expected), "{format:?}");
        }
    }

    #[test]
    fn writes_multi_geometries_as_kml_collections() {
        let array = create(&[
            ("MULTIPOINT ((1 2), (3 4))", GEO_WKT_LITERAL),
            ("POINT (1 2)", GEO_WKT_LITERAL),
        ]);
        let kml = array.to_format(GeometryFormat::Kml).unwrap();
        assert_eq!(
            kml.lexical(0),
            Some(
                r#"<MultiGeometry xmlns="http://www.opengis.net/kml/2.2"><Point><coordinates>1,2</coordinates></Point><Point><coordinates>3,4</coordinates></Point></MultiGeometry>"#
            )
        );
        // The kind is the one of the KML literal. Literals written as KML are parsed again when
        // they are converted further.
        assert_eq!(kml.kind(0), Some(GeometryKind::GeometryCollection));
        assert_eq!(kml.kind(1), Some(GeometryKind::Point));
        assert!(!kml.exact.value(0) && !kml.exact.value(1));
        // Literals that are kept as they are keep the flag.
        let kept = kml.to_format(GeometryFormat::Kml).unwrap();
        assert_eq!(kept.lexical(1), kml.lexical(1));
        assert!(!kept.exact.value(1));
        assert!(array.to_format(GeometryFormat::Wkt).unwrap().exact.value(1));
        let wkt = kml.to_format(GeometryFormat::Wkt).unwrap();
        assert_eq!(
            wkt.lexical(0),
            Some("GEOMETRYCOLLECTION(POINT(1 2),POINT(3 4))")
        );
    }

    #[test]
    fn rejects_deeply_nested_wkt_collections() {
        // This used to overflow the stack and abort the process.
        let depth = 100_000;
        let nested = format!(
            "{}POINT(1 2){}",
            "GEOMETRYCOLLECTION(".repeat(depth),
            ")".repeat(depth)
        );
        assert_eq!(GeometryFormat::Wkt.parse(&nested), None);
        let array = create(&[(&nested, GEO_WKT_LITERAL)]);
        assert_eq!(array.lexical(0), None);
    }

    #[test]
    fn keeps_z_values_of_geojson_and_kml() {
        let converted = convert(
            &[
                (
                    r#"{"type":"Point","coordinates":[1,2,3]}"#,
                    GEO_GEOJSON_LITERAL,
                ),
                (
                    "<Point><coordinates>1,2,3</coordinates></Point>",
                    GEO_KML_LITERAL,
                ),
                (
                    "<MultiGeometry><Point><coordinates>1,2</coordinates></Point></MultiGeometry>",
                    GEO_KML_LITERAL,
                ),
            ],
            GeometryFormat::Wkt,
        );
        assert_eq!(
            converted,
            [
                Some("POINT Z(1 2 3)".to_owned()),
                Some("POINT Z(1 2 3)".to_owned()),
                Some("GEOMETRYCOLLECTION(POINT(1 2))".to_owned()),
            ]
        );
    }

    #[test]
    fn rejects_invalid_geojson_and_kml_literals() {
        // These used to hang or panic in the parsing crates.
        let array = create(&[
            ("<Point><coordinates>1,2</coordinates>", GEO_KML_LITERAL),
            (
                "<Point><coordinates>1,2</coordinates><coordinates></coordinates></Point>",
                GEO_KML_LITERAL,
            ),
            ("<foo>bar</foo>", GEO_KML_LITERAL),
            (
                r#"{"type":"LineString","coordinates":[[1],[2,3]]}"#,
                GEO_GEOJSON_LITERAL,
            ),
            // An empty point, which used to panic in the KML crate
            ("<Point></Point>", GEO_KML_LITERAL),
        ]);
        let lexicals = (0..5).map(|i| array.lexical(i)).collect::<Vec<_>>();
        assert_eq!(lexicals, [None, None, None, None, Some("<Point></Point>")]);
        assert_eq!(array.kind(4), Some(GeometryKind::Point));
    }

    #[test]
    fn gives_empty_members_the_dimension_of_the_collection() {
        let collection = "GEOMETRYCOLLECTION(GEOMETRYCOLLECTION EMPTY,POINT Z(1 2 3))";
        assert_eq!(
            GeometryFormat::Wkt.parse(collection),
            parse_wkt(
                "GEOMETRYCOLLECTION Z (GEOMETRYCOLLECTION Z EMPTY, POINT Z (1 2 3))"
            )
        );
        assert_eq!(
            GeometryFormat::Wkt.parse("MULTIPOINT Z (EMPTY, (1 2 3))"),
            parse_wkt("MULTIPOINT Z (EMPTY, (1 2 3))")
        );
        let array = create(&[(collection, GEO_WKT_LITERAL)]);
        assert_eq!(array.kind(0), Some(GeometryKind::GeometryCollection));
        let gml = array.to_format(GeometryFormat::Gml).unwrap();
        assert_eq!(
            parse_gml(gml.lexical(0).unwrap()),
            GeometryFormat::Wkt.parse(collection)
        );

        // GML multi geometries without a declared dimension
        let multi_point = "<MultiPoint><pointMember><Point/></pointMember><pointMember><Point><pos>1 2 3</pos></Point></pointMember></MultiPoint>";
        assert_eq!(
            parse_gml(multi_point),
            parse_wkt("MULTIPOINT Z (EMPTY, (1 2 3))")
        );
    }

    #[test]
    fn rejects_tags_that_contradict_the_members() {
        for value in [
            "GEOMETRYCOLLECTION Z (POINT (1 2))",
            "GEOMETRYCOLLECTION M (POINT Z (1 2 3))",
            "GEOMETRYCOLLECTION (POINT Z (1 2 3), GEOMETRYCOLLECTION (POINT (1 2)))",
        ] {
            assert_eq!(GeometryFormat::Wkt.parse(value), None, "{value}");
        }
        // Tags that match the members, or no tags
        for value in [
            "GEOMETRYCOLLECTION Z (POINT Z (1 2 3))",
            "GEOMETRYCOLLECTION (POINT M (1 2 3))",
            "GEOMETRYCOLLECTION Z (POINT EMPTY)",
        ] {
            assert!(GeometryFormat::Wkt.parse(value).is_some(), "{value}");
        }
    }

    #[test]
    fn normalizes_polygons_with_empty_rings() {
        let empty_exterior =
            "<Polygon><exterior><LinearRing><posList/></LinearRing></exterior></Polygon>";
        assert_eq!(parse_gml(empty_exterior), parse_wkt("POLYGON EMPTY"));
        let gml = convert(&[(empty_exterior, GEO_GML_LITERAL)], GeometryFormat::Gml);
        // No LinearRing without positions is written.
        assert!(!gml[0].as_deref().unwrap().contains("LinearRing"));

        let empty_interior = "<Polygon><exterior><LinearRing><posList>0 0 1 0 1 1 0 0</posList></LinearRing></exterior><interior><LinearRing><posList/></LinearRing></interior></Polygon>";
        assert_eq!(
            parse_gml(empty_interior),
            parse_wkt("POLYGON ((0 0, 1 0, 1 1, 0 0))")
        );

        let interior_only = "<Polygon><exterior><LinearRing><posList/></LinearRing></exterior><interior><LinearRing><posList>0 0 1 0 1 1 0 0</posList></LinearRing></interior></Polygon>";
        assert_eq!(parse_gml(interior_only), None);
    }

    #[test]
    fn rejects_non_finite_coordinates() {
        for (value, datatype) in [
            ("POINT (1 inf)", GEO_WKT_LITERAL),
            ("POINT (NaN 1)", GEO_WKT_LITERAL),
            ("<Point><pos>NaN 1</pos></Point>", GEO_GML_LITERAL),
            ("<Point><pos>1 2 -INF</pos></Point>", GEO_GML_LITERAL),
            (
                "<Point><coordinates>nan,1</coordinates></Point>",
                GEO_KML_LITERAL,
            ),
            (
                "<Point><coordinates>1,2,inf</coordinates></Point>",
                GEO_KML_LITERAL,
            ),
        ] {
            assert_eq!(create(&[(value, datatype)]).lexical(0), None, "{value}");
        }
    }

    #[test]
    fn knows_whether_geoarrow_stores_the_geometry_exactly() {
        // Writing the geometries reveals any difference in their structure or coordinates.
        let as_wkt = |geometry: &dyn Fn(&mut String) -> fmt::Result| {
            let mut out = String::new();
            geometry(&mut out).map(|()| out)
        };
        let literals = [
            ("POINT (1 2)", GEO_WKT_LITERAL),
            ("POINT Z EMPTY", GEO_WKT_LITERAL),
            ("LINESTRING EMPTY", GEO_WKT_LITERAL),
            ("POLYGON EMPTY", GEO_WKT_LITERAL),
            (
                "POLYGON ((0 0, 1 0, 1 1, 0 0), (0 0, 1 0, 1 1, 0 0))",
                GEO_WKT_LITERAL,
            ),
            ("MULTIPOINT ((1 2), EMPTY)", GEO_WKT_LITERAL),
            ("MULTIPOINT EMPTY", GEO_WKT_LITERAL),
            ("MULTILINESTRING ((0 0, 1 1), EMPTY)", GEO_WKT_LITERAL),
            ("MULTIPOLYGON (((0 0, 1 0, 1 1, 0 0)))", GEO_WKT_LITERAL),
            (
                "MULTIPOLYGON (((0 0, 1 0, 1 1, 0 0)), EMPTY)",
                GEO_WKT_LITERAL,
            ),
            ("MULTIPOLYGON EMPTY", GEO_WKT_LITERAL),
            ("GEOMETRYCOLLECTION EMPTY", GEO_WKT_LITERAL),
            ("GEOMETRYCOLLECTION (POINT (1 2))", GEO_WKT_LITERAL),
            (
                "GEOMETRYCOLLECTION (POINT (1 2), LINESTRING (0 0, 1 1))",
                GEO_WKT_LITERAL,
            ),
            (
                "GEOMETRYCOLLECTION (POINT EMPTY, POINT Z (1 2 3))",
                GEO_WKT_LITERAL,
            ),
            (
                "GEOMETRYCOLLECTION (POINT (1 2), GEOMETRYCOLLECTION EMPTY)",
                GEO_WKT_LITERAL,
            ),
            (
                "GEOMETRYCOLLECTION (GEOMETRYCOLLECTION (POINT (1 2), POINT (3 4)))",
                GEO_WKT_LITERAL,
            ),
            (
                "GEOMETRYCOLLECTION (POINT (1 2), MULTIPOLYGON (EMPTY))",
                GEO_WKT_LITERAL,
            ),
            ("POINT ZM (1 2 3 4)", GEO_WKT_LITERAL),
            ("", GEO_GML_LITERAL),
            (
                "<MultiGeometry><Point><coordinates>1,2</coordinates></Point></MultiGeometry>",
                GEO_KML_LITERAL,
            ),
        ];
        let array = create(&literals);
        for (index, (value, datatype)) in literals.iter().enumerate() {
            let format = GeometryFormat::from_datatype(datatype).unwrap();
            let parsed = format.parse(value).unwrap();
            let stored = array.geometries().value(index).unwrap();
            let parsed = as_wkt(&|out| wkt_writer::write_wkt(out, &parsed));
            let stored = as_wkt(&|out| wkt_writer::write_wkt(out, &stored));
            assert_eq!(
                array.exact.value(index),
                parsed == stored,
                "{value}: {parsed:?} {stored:?}"
            );
        }
    }

    #[test]
    fn converts_literals_written_as_geojson_or_kml_like_stored_ones() {
        let values = [
            "GEOMETRYCOLLECTION(MULTIPOINT((1 2),(3 4)),POINT(5 6))",
            "LINESTRING Z EMPTY",
        ];
        let array = create(&values.map(|value| (value, GEO_WKT_LITERAL)));
        for format in [GeometryFormat::GeoJson, GeometryFormat::Kml] {
            let converted = array.to_format(format).unwrap();
            let datatype = format.datatype();
            let stored = create(&[
                (converted.lexical(0).unwrap(), datatype),
                (converted.lexical(1).unwrap(), datatype),
            ]);
            let from_converted = converted.to_format(GeometryFormat::Wkt).unwrap();
            let from_stored = stored.to_format(GeometryFormat::Wkt).unwrap();
            for (index, value) in values.iter().enumerate() {
                assert_eq!(
                    from_converted.lexical(index),
                    from_stored.lexical(index),
                    "{format:?} {value}"
                );
            }
        }
    }

    #[test]
    fn parses_empty_wkt_literals_as_empty_geometries() {
        assert_eq!(
            GeometryFormat::Wkt.parse(" "),
            parse_wkt("GEOMETRYCOLLECTION EMPTY")
        );
        let converted = convert(&[("", GEO_WKT_LITERAL)], GeometryFormat::Wkt);
        assert_eq!(converted, [Some("GEOMETRYCOLLECTION EMPTY".to_owned())]);
        let array = create(&[("", GEO_WKT_LITERAL)]);
        assert_eq!(array.kind(0), Some(GeometryKind::GeometryCollection));
    }

    #[test]
    fn ignores_gml_attributes_with_undeclared_prefixes() {
        let line = r#"<gml:LineString x:srsDimension="3"><gml:posList>0 0 1 1 2 2</gml:posList></gml:LineString>"#;
        assert_eq!(parse_gml(line), parse_wkt("LINESTRING (0 0, 1 1, 2 2)"));
        let point = r#"<gml:Point x:srsName="http://www.opengis.net/def/crs/EPSG/0/4326" srsName="http://www.opengis.net/def/crs/OGC/1.3/CRS84"><gml:pos>1 2</gml:pos></gml:Point>"#;
        assert_eq!(parse_gml(point), parse_wkt("POINT (1 2)"));
    }

    /// Reprojects geometries in EPSG:25832 by dividing their coordinates by 1000.
    fn reproject_by_division(
        geometry: Geometry<f64>,
        crs: &str,
    ) -> Option<Geometry<f64>> {
        use geo::MapCoords;
        (crs == EPSG_25832).then(|| {
            geometry.map_coords(
                |coord| geo::coord! { x: coord.x / 1000.0, y: coord.y / 1000.0 },
            )
        })
    }

    #[test]
    fn reprojects_geometries_for_geojson_and_kml() {
        let epsg = |wkt: &str| format!("<{EPSG_25832}> {wkt}");
        let values = [
            epsg("POINT(724000 6176000)"),
            "POINT(1 2)".to_owned(),
            // Collections that GeoArrow does not store as they are
            epsg("GEOMETRYCOLLECTION(POINT(1000 2000))"),
            epsg("MULTIPOLYGON(((0 0,1000 0,1000 1000,0 0)),EMPTY)"),
            // The reprojection is two-dimensional, and `geo` has no empty points.
            epsg("POINT Z(1000 2000 3000)"),
            epsg("MULTIPOINT((1000 2000),EMPTY)"),
            // The coordinate reference system is not supported.
            format!("<{EPSG_4326}> POINT(1 2)"),
        ];
        let array = create(
            &values
                .iter()
                .map(|value| (value.as_str(), GEO_WKT_LITERAL))
                .collect::<Vec<_>>(),
        );

        let geojson = array
            .to_format_reprojected(GeometryFormat::GeoJson, &reproject_by_division)
            .unwrap();
        let lexicals = (0..values.len())
            .map(|i| geojson.lexical(i))
            .collect::<Vec<_>>();
        assert_eq!(
            lexicals,
            [
                Some(r#"{"type":"Point","coordinates":[724,6176]}"#),
                Some(r#"{"type":"Point","coordinates":[1,2]}"#),
                Some(
                    r#"{"type":"GeometryCollection","geometries":[{"type":"Point","coordinates":[1,2]}]}"#
                ),
                Some(
                    r#"{"type":"MultiPolygon","coordinates":[[[[0,0],[1,0],[1,1],[0,0]]],[]]}"#
                ),
                None,
                None,
                None,
            ]
        );
        // The reprojected geometries are stored in CRS84.
        assert_eq!(stored_point(&geojson, 0), (724.0, 6176.0));
        assert!(geojson.crs_array().is_null(0));
        assert_eq!(geojson.kind(2), Some(GeometryKind::GeometryCollection));
        let wkt = geojson.to_format(GeometryFormat::Wkt).unwrap();
        assert_eq!(wkt.lexical(0), Some("POINT(724 6176)"));
        assert_eq!(
            wkt.lexical(3),
            Some("MULTIPOLYGON(((0 0,1 0,1 1,0 0)),EMPTY)")
        );

        let kml = array
            .to_format_reprojected(GeometryFormat::Kml, &reproject_by_division)
            .unwrap();
        assert_eq!(
            kml.lexical(0),
            Some(
                r#"<Point xmlns="http://www.opengis.net/kml/2.2"><coordinates>724,6176</coordinates></Point>"#
            )
        );

        // Other formats keep the coordinate reference system.
        let wkt = array
            .to_format_reprojected(GeometryFormat::Wkt, &reproject_by_division)
            .unwrap();
        assert_eq!(wkt.lexical(0), Some(values[0].as_str()));
        assert_eq!(wkt.crs_array().value(0), EPSG_25832);
    }
}
