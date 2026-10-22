use crate::plain_term::{PlainTermArray, PlainTermType};
use crate::typed_family::families::{FamilyArray, TypeClaim, TypedFamily};
use crate::typed_family::{FamilyComparator, TypedFamilyId, make_null_aware_comparator};
use datafusion::arrow::array::{
    Array, ArrayRef, AsArray, BinaryArray, BooleanArray, GenericBinaryBuilder,
    StringArray, StructArray, UInt8Array, UInt8Builder,
};
use datafusion::arrow::buffer::NullBuffer;
use datafusion::arrow::datatypes::{DataType, Field, Fields, UInt8Type};
use datafusion::arrow::error::ArrowError;
use geoarrow::array::{
    GeoArrowArray, GeoArrowArrayAccessor, GeometryArray, GeometryBuilder,
};
use geoarrow::datatypes::{CoordType, GeometryType};
use rdf_fusion_common::{AResult, NamedNode};
use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::fmt::{Debug, Formatter};
use std::str::FromStr;
use std::sync::{Arc, LazyLock};
use wkt::Wkt;

mod gml;

pub use gml::parse_gml;

/// geo:wktLiteral
pub const GEO_WKT_LITERAL: &str = "http://www.opengis.net/ont/geosparql#wktLiteral";

/// geo:gmlLiteral
pub const GEO_GML_LITERAL: &str = "http://www.opengis.net/ont/geosparql#gmlLiteral";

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

/// Family for GeoSPARQL geometries of any type.
///
/// # Layout
///
/// The layout of the geometry family is stored as a struct array with three fields:
/// - `format`: the format id of the literal datatype (e.g., [`GeometryFamily::WKT_FORMAT_ID`])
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
    TypeClaim::Literal(types)
});

impl GeometryFamily {
    /// The format id for `geo:wktLiteral`.
    pub const WKT_FORMAT_ID: u8 = 0;

    /// The format id for `geo:gmlLiteral`.
    pub const GML_FORMAT_ID: u8 = 1;

    /// The GeoArrow type used for this family.
    pub fn geometry_type() -> &'static GeometryType {
        &GEOMETRY_TYPE
    }

    pub fn fields() -> &'static Fields {
        &FIELDS_GEOMETRY
    }

    /// Returns the format id for the given literal datatype.
    fn format_id(datatype: &str) -> Option<u8> {
        match datatype {
            GEO_WKT_LITERAL => Some(Self::WKT_FORMAT_ID),
            GEO_GML_LITERAL => Some(Self::GML_FORMAT_ID),
            _ => None,
        }
    }

    /// Returns the literal datatype for the given format id.
    fn format_datatype(format: u8) -> &'static str {
        match format {
            Self::GML_FORMAT_ID => GEO_GML_LITERAL,
            _ => GEO_WKT_LITERAL,
        }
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
            let format = GeometryFamily::format_id(parts.data_type.value(i))
                .expect("Datatype is validated");
            let lexical = parts.value.value(i);
            let geometry = match format {
                GeometryFamily::GML_FORMAT_ID => parse_gml(lexical),
                _ => parse_wkt(lexical),
            };

            formats.append_value(format);
            match geometry {
                Some(geometry) => {
                    if builder.push_geometry(Some(&geometry)).is_err() {
                        builder.push_null();
                    }
                }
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

impl Debug for GeometryFamily {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(Self::FAMILY_ID.as_str())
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
    /// geometries of the literals. Rows with a null geometry are null.
    pub fn try_new(
        formats: UInt8Array,
        lexicals: StringArray,
        geometries: GeometryArray,
    ) -> AResult<Self> {
        let nulls = (0..geometries.len())
            .map(|i| !geometries.is_null(i))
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

    pub fn geometries(&self) -> &GeometryArray {
        &self.geometries
    }

    /// The format ids (e.g., [`GeometryFamily::WKT_FORMAT_ID`]) of the geometries.
    pub fn formats(&self) -> &UInt8Array {
        &self.formats
    }

    /// Writes the geometry as WKT, regardless of the format of the literal.
    pub fn wkt(&self, index: usize) -> Option<String> {
        write_wkt(&self.geometries, index)
    }

    /// Writes the geometry as GML, regardless of the format of the literal.
    pub fn gml(&self, index: usize) -> Option<String> {
        let geometry = self.geometries.get(index).ok()??;
        let mut out = String::new();
        gml::write_gml(&mut out, &geometry, CRS84).ok()?;
        Some(out)
    }

    /// Returns the lexical form of the literal, or `None` if the row is null.
    pub fn lexical(&self, index: usize) -> Option<&str> {
        self.array
            .is_valid(index)
            .then(|| self.lexicals.value(index))
    }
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
            .map(|i| {
                self.array
                    .is_valid(i)
                    .then(|| GeometryFamily::format_datatype(self.formats.value(i)))
            })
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
    /// Creates `geo:wktLiteral`s for computed geometries, whose lexical forms are their WKT.
    fn from(geometries: GeometryArray) -> Self {
        let len = geometries.len();
        let formats = UInt8Array::from(vec![GeometryFamily::WKT_FORMAT_ID; len]);
        let lexicals = StringArray::from_iter_values(
            (0..len).map(|i| write_wkt(&geometries, i).unwrap_or_default()),
        );
        Self::try_new(formats, lexicals, geometries)
            .expect("The fields have the same length")
    }
}

/// Writes the geometry at `index` as WKT, or returns `None` if it is null.
fn write_wkt(geometries: &GeometryArray, index: usize) -> Option<String> {
    let geometry = geometries.get(index).ok()??;
    let mut out = String::new();
    wkt::to_wkt::write_geometry(&mut out, &geometry).ok()?;
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use geo_traits::{CoordTrait, GeometryTrait, GeometryType as Kind, PointTrait};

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
        literals(&values.iter().map(|v| (*v, GEO_WKT_LITERAL)).collect::<Vec<_>>())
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
        assert!(same_wkt(&rebuilt.wkt(0).unwrap(), "POINT (1 2)"));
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
        assert_eq!(bytes.value(3), [GeometryFamily::GML_FORMAT_ID]);
        assert!(bytes.is_null(4));
    }
}
