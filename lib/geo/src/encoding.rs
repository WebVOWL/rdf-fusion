use crate::plain_term::{PlainTermArray, PlainTermType};
use crate::typed_family::families::{FamilyArray, TypeClaim, TypedFamily};
use crate::typed_family::{FamilyComparator, TypedFamilyId, make_null_aware_comparator};
use datafusion::arrow::array::{
    Array, ArrayRef, AsArray, BinaryArray, BooleanArray, GenericBinaryBuilder,
    StringArray, StringBuilder, StructArray, UInt8Array, UInt8Builder,
};
use datafusion::arrow::buffer::NullBuffer;
use datafusion::arrow::datatypes::{DataType, Field, Fields, UInt8Type};
use datafusion::arrow::error::ArrowError;
use geo_traits::GeometryTrait;
use geoarrow::array::{
    GeoArrowArray, GeoArrowArrayAccessor, GeometryArray, GeometryBuilder,
};
use geoarrow::datatypes::{CoordType, GeometryType};
use geojson::GeoJson::{Feature, FeatureCollection, Geometry as GeoJsonGeometry};
use kml::Kml;
use rdf_fusion_common::{AResult, NamedNode};
use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::fmt::{self, Debug, Formatter};
use std::str::FromStr;
use std::sync::{Arc, LazyLock};
use wkt::types::{GeometryCollection, MultiPolygon};
use wkt::{ToWkt, Wkt};

mod gml;
mod wkt_writer;

pub use gml::parse_gml;

/// geo:wktLiteral
pub const GEO_WKT_LITERAL: &str = "http://www.opengis.net/ont/geosparql#wktLiteral";

/// geo:gmlLiteral
pub const GEO_GML_LITERAL: &str = "http://www.opengis.net/ont/geosparql#gmlLiteral";

/// geo:geoJSONLiteral
pub const GEO_GEOJSON_LITERAL: &str =
    "http://www.opengis.net/ont/geosparql#geoJSONLiteral";

/// geo:kmlLiteral
pub const GEO_KML_LITERAL: &str = "http://www.opengis.net/ont/geosparql#kmlLiteral";

/// The default coordinate reference system (CRS84)
pub const CRS84: &str = "http://www.opengis.net/def/crs/OGC/1.3/CRS84";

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

    /// Parses the lexical form of a literal in this format.
    pub fn parse(self, lexical: &str) -> Option<Wkt<f64>> {
        match self {
            Self::Wkt => parse_wkt(lexical),
            Self::Gml => parse_gml(lexical),
            Self::GeoJson => parse_geojson(lexical),
            Self::Kml => parse_kml(lexical),
        }
    }

    /// Writes the geometry as the lexical form of a literal in this format. As only CRS84 is
    /// supported, the coordinate reference system is preserved.
    ///
    /// Fails if the format cannot represent the geometry, e.g., GML has no M values. GeoJSON and
    /// KML cannot be written yet.
    fn write(
        self,
        out: &mut impl fmt::Write,
        geometry: &impl GeometryTrait<T = f64>,
    ) -> fmt::Result {
        match self {
            Self::Wkt => wkt_writer::write_wkt(out, geometry),
            Self::Gml => gml::write_gml(out, geometry, CRS84),
            Self::GeoJson | Self::Kml => Err(fmt::Error),
        }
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

/// Writes a coordinate value in its shortest form that round-trips. Like JavaScript, exponent
/// notation is used for magnitudes from 1e21 and below 1e-7, as `1e300` would otherwise be written
/// with 301 digits.
///
/// Fails for non-finite values, which neither WKT nor GML coordinates may hold.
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

/// Family for GeoSPARQL geometries of any type.
///
/// # Layout
///
/// The layout of the geometry family is stored as a struct array with three fields:
/// - `format`: the id of the [`GeometryFormat`] of the literal
/// - `lexical`: the lexical form of the literal. Writing the geometry would not reproduce it, as
///   it may contain whitespace, namespaces, or GML properties that the geometry does not keep.
/// - `geometry`: the parsed geometry. Rows whose literal cannot be parsed are null.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum GeometryFamily {}

/// The GeoArrow type of the family array.
static GEOMETRY_TYPE: LazyLock<GeometryType> =
    LazyLock::new(|| GeometryType::default().with_coord_type(CoordType::Separated));

/// The fields of the geometry family.
static FIELDS_GEOMETRY: LazyLock<Fields> = LazyLock::new(|| {
    Fields::from(vec![
        Field::new("format", DataType::UInt8, false),
        Field::new("lexical", DataType::Utf8, false),
        Field::new("geometry", GEOMETRY_TYPE.data_type(), true),
    ])
});

static DATA_TYPE: LazyLock<DataType> =
    LazyLock::new(|| DataType::Struct(FIELDS_GEOMETRY.clone()));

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
        &FIELDS_GEOMETRY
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

        for i in 0..len {
            let format = GeometryFormat::from_datatype(parts.data_type.value(i))
                .expect("Datatype is validated");
            formats.append_value(format.id());

            let geometry = format
                .parse(parts.value.value(i))
                .and_then(prepare_for_geoarrow);
            match geometry {
                // A failed push may leave a partial row behind, so it cannot be replaced by a
                // null. Prepared geometries only fail if the array becomes too large.
                Some(geometry) => builder.push_geometry(Some(&geometry))?,
                None => builder.push_null(),
            }
        }

        GeometryFamilyArray::try_new(
            formats.finish(),
            parts.value.clone(),
            builder.finish(),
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

/// Only accepts the CRS84 coordinate reference system (need fix to support other coordinate systems)
pub fn parse_wkt(lexical: &str) -> Option<Wkt<f64>> {
    let mut s = lexical.trim();

    if let Some(rest) = s.strip_prefix('<') {
        let (iri, rest) = rest.split_once('>')?;
        if !is_crs84(iri) {
            return None;
        }
        s = rest.trim_start();
    }

    Wkt::from_str(s).ok()
}

/// Prepares a parsed geometry for GeoArrow, which panics on or cannot represent some valid
/// geometries. The changes keep the point set of the geometry, and the literal is stored as it is:
/// - Empty polygons are removed from multi polygons.
/// - Nested geometry collections are flattened.
///
/// Returns `None` for collections whose members have different dimensions.
fn prepare_for_geoarrow(geometry: Wkt<f64>) -> Option<Wkt<f64>> {
    let geometry = match geometry {
        Wkt::MultiPolygon(multi_polygon) => {
            let (polygons, dim) = multi_polygon.into_inner();
            let polygons = polygons.into_iter().filter(|p| !p.rings().is_empty());
            Wkt::MultiPolygon(MultiPolygon::new(polygons.collect(), dim))
        }
        Wkt::GeometryCollection(collection) => {
            let (geometries, dim) = collection.into_inner();
            let mut members = Vec::with_capacity(geometries.len());
            for geometry in geometries {
                match prepare_for_geoarrow(geometry)? {
                    // Already prepared, i.e., without nested collections.
                    Wkt::GeometryCollection(nested) => {
                        members.extend(nested.into_inner().0);
                    }
                    member => members.push(member),
                }
            }
            if members.iter().any(|member| member.dimension() != dim) {
                return None;
            }
            Wkt::GeometryCollection(GeometryCollection::new(members, dim))
        }
        geometry => geometry,
    };
    Some(geometry)
}

/// Parses the lexical form of a `geo:geoJSONLiteral`.
///
/// GeoJSON geometries and single-feature geometries are converted to WKT.
/// Feature collections are not supported.
pub fn parse_geojson(lexical: &str) -> Option<Wkt<f64>> {
    let geojson = lexical.parse::<geojson::GeoJson>().ok()?;

    let geometry = match geojson {
        GeoJsonGeometry(geometry) => geometry,
        Feature(feature) => feature.geometry?,
        FeatureCollection(_) => return None,
    };

    let geometry: geo_types::Geometry<f64> = geometry.value.try_into().ok()?;

    Some(geometry.to_wkt())
}

impl Debug for GeometryFamily {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(Self::FAMILY_ID.as_str())
    }
}

/// Parses the lexical form of a `geo:kmlLiteral`.
///
/// A single KML geometry keeps its original geometry type. KML documents
/// containing multiple geometries are converted to a WKT geometry collection.
pub fn parse_kml(lexical: &str) -> Option<Wkt<f64>> {
    let kml: Kml<f64> = lexical.trim().parse().ok()?;
    let geometries: Vec<geo_types::Geometry<f64>> = kml.try_into().ok()?;

    match geometries.len() {
        0 => Some(geo_types::GeometryCollection(Vec::new()).to_wkt()),
        1 => geometries
            .into_iter()
            .next()
            .map(|geometry| geometry.to_wkt()),
        _ => Some(geo_types::GeometryCollection(geometries).to_wkt()),
    }
}

#[derive(Debug, Clone)]
pub struct GeometryFamilyArray {
    array: ArrayRef,
    formats: UInt8Array,
    lexicals: StringArray,
    geometries: GeometryArray,
}

impl GeometryFamilyArray {
    /// Creates a new [`GeometryFamilyArray`] from the format ids, the lexical forms, and the parsed
    /// geometries of the literals. Rows whose lexical form or geometry is null are null.
    fn try_new(
        formats: UInt8Array,
        lexicals: StringArray,
        geometries: GeometryArray,
    ) -> AResult<Self> {
        let nulls = (0..geometries.len())
            .map(|i| lexicals.is_valid(i) && !geometries.is_null(i))
            .collect::<NullBuffer>();
        let nulls = (nulls.null_count() > 0).then_some(nulls);
        let array = StructArray::try_new(
            FIELDS_GEOMETRY.clone(),
            vec![
                Arc::new(formats.clone()),
                Arc::new(lexicals.clone()),
                geometries.to_array_ref(),
            ],
            nulls,
        )?;
        Ok(Self {
            array: Arc::new(array),
            formats,
            lexicals,
            geometries,
        })
    }

    /// Returns the geometries. A row that is null may still have a geometry.
    pub fn geometries(&self) -> &GeometryArray {
        &self.geometries
    }

    /// Returns the format of the literal at `index`.
    pub fn format(&self, index: usize) -> GeometryFormat {
        GeometryFormat::from_id(self.formats.value(index))
    }

    /// Returns the lexical form of the literal, or `None` if the row is null.
    pub fn lexical(&self, index: usize) -> Option<&str> {
        self.array
            .is_valid(index)
            .then(|| self.lexicals.value(index))
    }

    /// Converts the literals to the given format, preserving the coordinate reference system.
    ///
    /// Literals that already have the format are kept as they are. Null rows stay null, and rows
    /// whose geometry the format cannot represent (e.g., GML has no M values) become null.
    pub fn to_format(&self, format: GeometryFormat) -> AResult<Self> {
        let len = self.geometries.len();
        let lexicals = write_lexicals(len, |index, out| self.write(index, format, out));
        Self::try_new(
            UInt8Array::from(vec![format.id(); len]),
            lexicals,
            self.geometries.clone(),
        )
    }

    /// Writes the literal at `index` in the given format. Literals in another format are parsed
    /// again, as the GeoArrow geometry loses details (e.g., a collection with a single member
    /// becomes the member).
    fn write(
        &self,
        index: usize,
        format: GeometryFormat,
        out: &mut impl fmt::Write,
    ) -> fmt::Result {
        let lexical = self.lexical(index).ok_or(fmt::Error)?;
        let source_format = self.format(index);
        if source_format == format {
            return out.write_str(lexical);
        }
        // Valid rows have been parsed before.
        let geometry = source_format.parse(lexical).ok_or(fmt::Error)?;
        format.write(out, &geometry)
    }
}

/// Writes the lexical forms of `len` rows directly into a [`StringBuilder`]. Rows for which
/// `write` fails, e.g., because they are null or cannot be represented, are null.
fn write_lexicals(
    len: usize,
    mut write: impl FnMut(usize, &mut StringBuilder) -> fmt::Result,
) -> StringArray {
    let mut lexicals = StringBuilder::with_capacity(len, len * 32);
    for index in 0..len {
        match write(index, &mut lexicals) {
            // Completes the value that has been written.
            Ok(()) => lexicals.append_value(""),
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
        let formats = struct_array.column(0).as_primitive::<UInt8Type>().clone();
        let lexicals = struct_array.column(1).as_string::<i32>().clone();
        let geometries = GeometryArray::try_from((
            struct_array.column(2).as_ref(),
            GEOMETRY_TYPE.clone(),
        ))
        .expect("Array of the geometry family must contain a GeoArrow geometry array");
        Self {
            array,
            formats,
            lexicals,
            geometries,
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
    /// Creates `geo:wktLiteral`s for computed geometries. Rows whose geometry cannot be written as
    /// WKT (e.g., with non-finite coordinates) are null.
    fn from(geometries: GeometryArray) -> Self {
        let len = geometries.len();
        let lexicals = write_lexicals(len, |index, out| match geometries.get(index) {
            Ok(Some(geometry)) => GeometryFormat::Wkt.write(out, &geometry),
            _ => Err(fmt::Error),
        });
        Self::try_new(
            UInt8Array::from(vec![GeometryFormat::Wkt.id(); len]),
            lexicals,
            geometries,
        )
        .expect("The fields have the same length")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use datafusion::arrow::compute::nullif;
    use geo_traits::{
        CoordTrait, GeometryTrait, GeometryType as Kind, MultiPointTrait, PointTrait,
    };
    use wkt::types::{Coord, Point};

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
        assert!(
            parse_wkt("<http://www.opengis.net/def/crs/EPSG/0/4326> POINT(1 2)")
                .is_none()
        );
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
        let array = GeometryFamily::create_array_from_plain_term(&wkt_terms(&[
            "Point(10.0 20)",
            "POLYGON ((0 0, 10 0, 10 10, 0 0))",
            "garbage",
        ]))
        .unwrap();
        let plain = array.cast_to_plain_term_array().unwrap();
        let parts = plain.as_parts();

        // The lexical forms are kept as they are.
        assert_eq!(parts.value.value(0), "Point(10.0 20)");
        assert_eq!(parts.value.value(1), "POLYGON ((0 0, 10 0, 10 10, 0 0))");
        assert_eq!(parts.data_type.value(0), GEO_WKT_LITERAL);
        assert!(parts.struct_array.is_null(2));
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
        let arc = "<Curve><segments><Arc><posList>1 0 0 1 -1 0</posList></Arc></segments></Curve>";
        assert_eq!(
            convert(&[(arc, GEO_GML_LITERAL)], GeometryFormat::Gml),
            [Some(arc.to_owned())]
        );
        assert_eq!(
            convert(&[("Point(10.0 20)", GEO_WKT_LITERAL)], GeometryFormat::Wkt),
            [Some("Point(10.0 20)".to_owned())]
        );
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

        // The WKT parser does not support empty points in multi points, but the GML parser does.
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
        assert!(same_wkt(&geometry.to_string(), "POINT (10 20)"));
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
}
