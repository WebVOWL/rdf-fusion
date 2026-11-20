mod crs;

pub use crs::{Crs, CrsCache};

use crate::plain_term::{PlainTermArray, PlainTermType};
use crate::typed_family::families::{FamilyArray, TypeClaim, TypedFamily};
use crate::typed_family::{FamilyComparator, TypedFamilyId, make_null_aware_comparator};
use datafusion::arrow::array::{
    Array, ArrayRef, AsArray, BinaryArray, BooleanArray, GenericBinaryBuilder,
    StringArray, StringBuilder, StructArray,
};
use datafusion::arrow::buffer::{BooleanBuffer, NullBuffer};
use datafusion::arrow::datatypes::{DataType, Field, Fields};
use datafusion::arrow::error::ArrowError;
use geo::Geometry;
use geo_traits::to_geo::ToGeoGeometry;
use geoarrow::array::{
    GeoArrowArray, GeoArrowArrayAccessor, GeometryArray, GeometryBuilder,
};
use geoarrow::datatypes::{CoordType, GeometryType};
use rdf_fusion_common::{AResult, NamedNode};
use serde_json::Value;
use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::fmt::{Debug, Formatter};
use std::iter::repeat_n;
use std::str::FromStr;
use std::sync::{Arc, LazyLock};
use wkt::Wkt;

/// geo:wktLiteral
pub const GEO_WKT_LITERAL: &str = "http://www.opengis.net/ont/geosparql#wktLiteral";

/// The default coordinate reference system (CRS84)
pub const CRS84: &str = "http://www.opengis.net/def/crs/OGC/1.3/CRS84";

/// Family for GeoSPARQL geometries of any type.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum GeometryFamily {}

/// The GeoArrow type of the family array.
static GEOMETRY_TYPE: LazyLock<GeometryType> =
    LazyLock::new(|| GeometryType::default().with_coord_type(CoordType::Separated));

static FIELDS: LazyLock<Fields> = LazyLock::new(|| {
    Fields::from(vec![
        Field::new("geometry", GEOMETRY_TYPE.data_type(), true),
        Field::new("crs", DataType::Utf8, true),
    ])
});

static DATA_TYPE: LazyLock<DataType> = LazyLock::new(|| DataType::Struct(FIELDS.clone()));

static CLAIM: LazyLock<TypeClaim> = LazyLock::new(|| {
    let mut types = BTreeSet::new();
    types.insert(NamedNode::new_unchecked(GEO_WKT_LITERAL));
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
        let mut geometries = GeometryBuilder::new(GEOMETRY_TYPE.clone());
        let mut crs = StringBuilder::with_capacity(len, 0);
        let mut valid = Vec::with_capacity(len);

        let mut crs_cache = CrsCache::default();

        for i in 0..len {
            let pushed = match parse_wkt_literal(parts.value.value(i)) {
                Some(WktLiteral {
                    crs: None,
                    geometry,
                }) => geometries
                    .push_geometry(Some(&geometry))
                    .is_ok()
                    .then_some(None),
                Some(WktLiteral {
                    crs: Some(original),
                    geometry,
                }) => geometry
                    .try_to_geometry()
                    .and_then(|g| crs_cache.reproject(g, &original, CRS84))
                    .filter(|g| geometries.push_geometry(Some(g)).is_ok())
                    .map(|_| Some(original)),
                None => None,
            };
            match pushed {
                Some(original_crs) => {
                    crs.append_option(original_crs);
                    valid.push(true);
                }
                None => {
                    geometries.push_null();
                    crs.append_null();
                    valid.push(false);
                }
            }
        }

        GeometryFamilyArray::try_new(
            geometries.finish(),
            crs.finish(),
            NullBuffer::from(BooleanBuffer::from(valid)),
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

#[derive(Debug)]
pub struct WktLiteral {
    pub crs: Option<String>,
    pub geometry: Wkt<f64>,
}

/// Only accepts the CRS84 coordinate reference system (need fix to support other coordinate systems)
pub fn parse_wkt_literal(lexical: &str) -> Option<WktLiteral> {
    let mut s = lexical.trim();
    let mut crs = None;

    if let Some(rest) = s.strip_prefix('<') {
        let (iri, rest) = rest.split_once('>')?;
        if iri.is_empty() || iri.contains(char::is_whitespace) {
            return None;
        }
        if iri != CRS84 {
            crs = Some(iri.to_owned());
        }
        s = rest.trim_start();
    }

    let geometry = Wkt::from_str(s).ok()?;
    Some(WktLiteral { crs, geometry })
}

impl Debug for GeometryFamily {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(Self::FAMILY_ID.as_str())
    }
}

#[derive(Debug, Clone)]
pub struct GeometryFamilyArray {
    array: ArrayRef,
    geometries: GeometryArray,
}

impl GeometryFamilyArray {
    pub fn try_new(
        geometries: GeometryArray,
        crs: StringArray,
        nulls: NullBuffer,
    ) -> AResult<Self> {
        let array = StructArray::try_new(
            FIELDS.clone(),
            vec![geometries.to_array_ref(), Arc::new(crs) as ArrayRef],
            (nulls.null_count() > 0).then_some(nulls),
        )?;
        Ok(Self {
            array: Arc::new(array),
            geometries,
        })
    }

    pub fn geometries(&self) -> &GeometryArray {
        &self.geometries
    }

    pub fn crs_array(&self) -> &StringArray {
        self.array.as_struct().column(1).as_string()
    }

    pub fn crs(&self, index: usize) -> &str {
        let crs = self.crs_array();
        if crs.is_null(index) {
            CRS84
        } else {
            crs.value(index)
        }
    }

    pub fn is_valid(&self, index: usize) -> bool {
        self.array.is_valid(index)
    }

    /// Turns geometries into WKT text
    pub fn wkt_literal(&self, index: usize, crs_cache: &mut CrsCache) -> Option<String> {
        if !self.is_valid(index) {
            return None;
        }
        let geometry = self.geometries.get(index).ok()??;
        let mut out = String::new();
        if self.crs_array().is_null(index) {
            wkt::to_wkt::write_geometry(&mut out, &geometry).ok()?;
        } else {
            let original = self.crs_array().value(index);
            let geometry: Geometry<f64> = geometry.try_to_geometry()?;
            let geometry = crs_cache.reproject(geometry, CRS84, original)?;
            out.push('<');
            out.push_str(original);
            out.push_str("> ");
            wkt::to_wkt::write_geometry(&mut out, &geometry).ok()?;
        }
        Some(out)
    }
}

impl FamilyArray for GeometryFamilyArray {
    type Family = GeometryFamily;

    fn from_array_unchecked(array: ArrayRef) -> Self {
        /*let geometries = GeometryArray::try_from((array.as_ref(), GEOMETRY_TYPE.clone()))
            .expect("Array of the geometry family must be a GeoArrow geometry array");
        Self { array, geometries }*/
        let geometries = GeometryArray::try_from((
            array.as_struct().column(0).as_ref(),
            GEOMETRY_TYPE.clone(),
        ))
        .expect("Array of the geometry family must be a GeoArrow geometry array");
        Self { array, geometries }
    }

    fn inner_ref(&self) -> &ArrayRef {
        &self.array
    }

    fn into_array_ref(self) -> ArrayRef {
        self.array
    }

    fn pretty_print(&self) -> Result<StringArray, ArrowError> {
        let mut crs_cache = CrsCache::default();
        Ok((0..self.array.len())
            .map(|i| self.wkt_literal(i, &mut crs_cache))
            .collect())
    }

    fn effective_boolean_value(&self) -> Result<BooleanArray, ArrowError> {
        Ok(BooleanArray::new_null(self.array.len()))
    }

    fn literal_data_types(&self) -> Result<StringArray, ArrowError> {
        Ok((0..self.array.len())
            .map(|i| (!self.geometries.is_null(i)).then_some(GEO_WKT_LITERAL))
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
        let mut crs_cache = CrsCache::default();
        let mut builder = GenericBinaryBuilder::<i32>::with_capacity(len, len * 16);
        for i in 0..len {
            match self.wkt_literal(i, &mut crs_cache) {
                Some(wkt) => builder.append_value(wkt.as_bytes()),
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
    fn from(value: GeometryArray) -> Self {
        let crss = StringArray::from_iter_values(repeat_n(
            value
                .data_type()
                .metadata()
                .crs()
                .crs_value()
                .and_then(|v| match v {
                    Value::String(s) => Some(s.as_str()),
                    _ => None,
                })
                .unwrap_or(CRS84),
            value.len(),
        ));
        Self {
            array: Arc::new(StructArray::new(
                FIELDS.clone(),
                vec![value.to_array_ref(), Arc::new(crss) as ArrayRef],
                value.logical_nulls(),
            )),
            geometries: value,
        }
    }
}

impl From<(GeometryArray, StringArray)> for GeometryFamilyArray {
    fn from((geo_arr, str_arr): (GeometryArray, StringArray)) -> Self {
        Self {
            array: Arc::new(StructArray::new(
                FIELDS.clone(),
                vec![geo_arr.to_array_ref(), Arc::new(str_arr) as ArrayRef],
                geo_arr.logical_nulls(),
            )),
            geometries: geo_arr,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use geo_traits::{CoordTrait, GeometryTrait, GeometryType as Kind, PointTrait};

    const EPSG_4326: &str = "http://www.opengis.net/def/crs/EPSG/0/4326";
    const EPSG_25832: &str = "http://www.opengis.net/def/crs/EPSG/0/25832";

    fn wkt_terms(values: &[&str]) -> PlainTermArray {
        PlainTermArray::try_new_literals(
            StringArray::from(values.to_vec()),
            StringArray::from(vec![GEO_WKT_LITERAL; values.len()]),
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
    fn parses_wkt_literals() {
        let plain = parse_wkt_literal("POINT(10 20)").unwrap();
        assert_eq!(plain.crs, None);

        let crs84 = parse_wkt_literal(&format!("<{CRS84}> POINT(1 2)")).unwrap();
        assert_eq!(crs84.crs, None, "explicit CRS84 is the default");

        let epsg = parse_wkt_literal(&format!("<{EPSG_4326}> POINT(55.7 12.6)")).unwrap();
        assert_eq!(epsg.crs.as_deref(), Some(EPSG_4326));

        assert!(parse_wkt_literal("POLYGON ((0 0, 10 0, 10 10, 0 0))").is_some());
    }

    #[test]
    fn rejects_invaid() {
        assert!(parse_wkt_literal("POINT(a b)").is_none());
        assert!(parse_wkt_literal("NOT WKT").is_none());
        assert!(parse_wkt_literal("<unterminated POINT(1 2)").is_none());
        assert!(parse_wkt_literal("<> POINT(1 2)").is_none());
        assert!(parse_wkt_literal(&format!("<{EPSG_4326}> NOT WKT")).is_none());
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
        assert_eq!(stored_point(&array, 0), (10.0, 20.0));
        assert!(matches!(
            array.geometries().value(1).unwrap().as_type(),
            Kind::Polygon(_)
        ));
        assert!(matches!(
            array.geometries().value(2).unwrap().as_type(),
            Kind::LineString(_)
        ));
        assert!(!array.is_valid(3));
        assert_eq!(array.null_buffer().null_count(), 1);
    }

    #[test]
    fn converts_to_crs84_and_keeps_original_crs() {
        let array = GeometryFamily::create_array_from_plain_term(&wkt_terms(&[
            "POINT (12.6 55.7)",
            &format!("<{EPSG_4326}> POINT(55.7 12.6)"),
            &format!("<{EPSG_25832}> POINT(500000 0)"),
            "<http://example.com/unknown-crs> POINT (1 2)",
        ]))
        .unwrap();

        assert_eq!(stored_point(&array, 0), (12.6, 55.7));
        assert_close(stored_point(&array, 1), (12.6, 55.7), 1e-9);
        assert_close(stored_point(&array, 2), (9.0, 0.0), 1e-9);

        assert_eq!(array.crs(0), CRS84);
        assert!(array.crs_array().is_null(0));
        assert_eq!(array.crs(1), EPSG_4326);
        assert_eq!(array.crs(2), EPSG_25832);

        assert!(!array.is_valid(3));
    }

    #[test]
    fn survives_from_array_unchecked() {
        let array = GeometryFamily::create_array_from_plain_term(&wkt_terms(&[
            &format!("<{EPSG_4326}> POINT(1 2)"),
            "garbage",
        ]))
        .unwrap();

        let rebuilt = GeometryFamilyArray::from_array_unchecked(array.into_array_ref());
        assert_eq!(rebuilt.crs(0), EPSG_4326);
        assert_close(stored_point(&rebuilt, 0), (2.0, 1.0), 1e-9);
        assert!(!rebuilt.is_valid(1));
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
            &format!("<{CRS84}> POINT(1 2)"),
            &format!("<{EPSG_4326}> POINT(55.7 12.6)"),
            &format!("<{EPSG_25832}> POINT(724000 6176000)"),
            "garbage",
        ]))
        .unwrap();
        let plain = array.cast_to_plain_term_array().unwrap();
        let parts = plain.as_parts();

        assert!(same_wkt(parts.value.value(0), "POINT (10 20)"));
        assert!(same_wkt(
            parts.value.value(1),
            "POLYGON ((0 0, 10 0, 10 10, 0 0))"
        ));
        assert!(same_wkt(parts.value.value(2), "POINT(1 2)"));
        assert_eq!(parts.data_type.value(0), GEO_WKT_LITERAL);

        let (crs, x, y) = parse_point(parts.value.value(3));
        assert_eq!(crs.as_deref(), Some(EPSG_4326));
        assert_close((x, y), (55.7, 12.6), 1e-9);

        let (crs, x, y) = parse_point(parts.value.value(4));
        assert_eq!(crs.as_deref(), Some(EPSG_25832));
        assert_close((x, y), (724_000.0, 6_176_000.0), 1e-3);

        assert!(parts.struct_array.is_null(5));
    }
}
