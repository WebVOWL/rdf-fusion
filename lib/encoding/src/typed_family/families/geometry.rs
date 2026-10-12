use crate::plain_term::{PlainTermArray, PlainTermType};
use crate::typed_family::families::{
    FamilyArray, TypeClaim, TypedFamily,
};
use crate::typed_family::TypedFamilyId;
use datafusion::arrow::array::{
    Array, ArrayRef, AsArray, BinaryArray, BooleanArray, Float64Array, Float64Builder,
    GenericBinaryBuilder, StringArray, StructArray,
};
use datafusion::arrow::buffer::{BooleanBuffer, NullBuffer};
use datafusion::arrow::datatypes::{DataType, Field, Fields};
use datafusion::arrow::error::ArrowError;
use rdf_fusion_common::{AResult, NamedNode};
use std::collections::BTreeSet;

use std::fmt::{Debug, Formatter};
use std::sync::{Arc, LazyLock};

pub const GEO_WKT_LITERAL: &str = "http://www.opengis.net/ont/geosparql#wktLiteral";

pub const CRS84: &str = "http://www.opengis.net/def/crs/OGC/1.3/CRS84";



#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum GeometryFamily {}

static FIELDS_POINT: LazyLock<Fields> = LazyLock::new(|| {
    Fields::from(vec![
        Field::new("x", DataType::Float64, false),
        Field::new("y", DataType::Float64, false),
    ])
});

static DATA_TYPE: LazyLock<DataType> = LazyLock::new(|| DataType::Struct(FIELDS_POINT.clone()));

static CLAIM: LazyLock<TypeClaim> = LazyLock::new(|| {
    let mut types = BTreeSet::new();
    types.insert(NamedNode::new_unchecked(GEO_WKT_LITERAL));
    TypeClaim::Literal(types)
});

impl GeometryFamily {
    pub fn fields() -> &'static Fields {
        &FIELDS_POINT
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

    fn create_array_from_plain_term(
        array: &PlainTermArray,
    ) -> AResult<Self::Array> {
        validate_input(array)?;

        let parts = array.as_parts();
        let len = parts.struct_array.len();

        let mut xs = Float64Builder::with_capacity(len);
        let mut ys = Float64Builder::with_capacity(len);
        let mut valid = Vec::with_capacity(len);

        for i in 0..len {
            match parse_wkt_point(parts.value.value(i)) {
                Some((x, y)) => {
                    xs.append_value(x);
                    ys.append_value(y);
                    valid.push(true);
                }
                None => {
                    xs.append_value(0.0);
                    ys.append_value(0.0);
                    valid.push(false);
                }
            }
        }

        let nulls = NullBuffer::from(BooleanBuffer::from(valid));
        let xs: ArrayRef = Arc::new(xs.finish());
        let ys: ArrayRef = Arc::new(ys.finish());
        let array = StructArray::try_new(
            FIELDS_POINT.clone(),
            vec![xs, ys],
            (nulls.null_count() > 0).then_some(nulls),
        )?;
        Ok(GeometryFamilyArray::from_array_unchecked(Arc::new(array)))
    }
}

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

pub fn parse_wkt_point(lexical: &str) -> Option<(f64,f64)> {
    let mut s = lexical.trim();

    if let Some(rest) = s.strip_prefix('<') {
        let (iri, rest) = rest.split_once('>')?;
        if iri != CRS84 {
            return None;
        }
        s = rest.trim_start();
    }

    let keyword = s.get(..5)?;
    if !keyword.eq_ignore_ascii_case("POINT") {
        return None;
    }
    let body = s[5..].trim_start().strip_prefix('(')?;
    let body = body.trim_end().strip_suffix(')')?;

    let mut coords = body.split_whitespace();
    let x = coords.next()?.parse::<f64>().ok()?;
    let y = coords.next()?.parse::<f64>().ok()?;
    if coords.next().is_some() || !x.is_finite() || !y.is_finite() {
        return None;
    }
    Some((x,y))
}

impl Debug for GeometryFamily {
    fn fmt(&self, f:&mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(Self::FAMILY_ID.as_str())
    }
}

#[derive(Debug, Clone)]
pub struct GeometryFamilyArray {
    array: ArrayRef,
}

impl GeometryFamilyArray {
    pub fn struct_array(&self) -> &StructArray {
        self.array.as_struct()
    }

    pub fn x(&self) -> &Float64Array {
        self.struct_array().column(0).as_primitive()
    }

    pub fn y(&self) -> &Float64Array {
        self.struct_array().column(1).as_primitive()
    }

    pub fn point(&self, index: usize) -> Option<(f64,f64)> {
        self.array
            .is_valid(index)
            .then(|| (self.x().value(index), self.y().value(index)))
    }
}

impl FamilyArray for GeometryFamilyArray {
    type Family = GeometryFamily;

    fn from_array_unchecked(array: ArrayRef) -> Self {
        Self{array}
    }

    fn inner_ref(&self) -> &ArrayRef {
        &self.array
    }

    fn into_array_ref(self) -> ArrayRef {
        self.array
    }

    fn null_buffer(&self) -> NullBuffer {
        self.array
            .logical_nulls()
            .unwrap_or_else(|| NullBuffer::new_valid(self.array.len()))
    }

    fn pretty_print(&self) -> Result<StringArray, ArrowError> {
        Ok((0..self.array.len())
            .map(|i| self.point(i).map(|(x,y)| format!("POINT ({x} {y})")))
            .collect())
    }

    fn effective_boolean_value(&self) -> Result<BooleanArray, ArrowError> {
        Ok(BooleanArray::new_null(self.array.len()))
    }

    fn literal_data_types(&self) -> Result<StringArray, ArrowError> {
        Ok((0..self.array.len())
            .map(|i| self.array.is_valid(i).then_some(GEO_WKT_LITERAL))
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
            match self.point(i) {
                Some((x,y)) => {
                    let mut bytes = [0u8; 16];
                    bytes[..8].copy_from_slice(&sortable_f64(x));
                    bytes[8..].copy_from_slice(&sortable_f64(y));
                    builder.append_value(bytes);
                }
                None => builder.append_null(),
            }
        }
        Ok(builder.finish())
    }
}

fn sortable_f64(v: f64) -> [u8; 8] {
    let bits = v.to_bits();
    let key = if bits >> 63 == 1 {
        !bits
    } else {
        bits | (1 << 63)
    };
    key.to_be_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wkt(values: &[&str]) -> PlainTermArray {
        PlainTermArray::try_new_literals(
            StringArray::from(values.to_vec()),
            StringArray::from(vec![GEO_WKT_LITERAL; values.len()]),
            StringArray::new_null(values.len()),
            None,
        )
        .unwrap()
    }

    #[test]
    fn parses_points() {
        assert_eq!(parse_wkt_point("POINT(10 20)"), Some((10.0, 20.0)));
        assert_eq!(parse_wkt_point("  point(-1.5 2e3)"), Some((-1.5, 2000.0)));
        assert_eq!(parse_wkt_point(&format!("<{CRS84}> POINT(1 2)")), Some((1.0, 2.0)));
    }

    #[test]
    fn create_array_from_plain_terms() {
        let array = GeometryFamily::create_array_from_plain_term(&wkt(&[
            "POINT (10 20)",
            "LINESTRING (0 0, 1 1)",
        ]))
        .unwrap();

        assert_eq!(array.inner_ref().data_type(), GeometryFamily::data_type());
        assert_eq!(array.point(0), Some((10.0, 20.0)));
        assert_eq!(array.x().value(0), 10.0);
        assert_eq!(array.point(1), None);
        assert_eq!(array.null_buffer().null_count(), 1);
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
        let array = GeometryFamily::create_array_from_plain_term(&wkt(&[
            "Point(10.0 20)",
            "garbage"
        ]))
        .unwrap();
        let plain = array.cast_to_plain_term_array().unwrap();
        let parts = plain.as_parts();

        assert_eq!(parts.value.value(0), "POINT (10 20)");
        assert_eq!(parts.data_type.value(0), GEO_WKT_LITERAL);
        assert!(plain.as_parts().struct_array.is_null(1));
    }

    #[test]
    fn sortable_bytes_follow_numeric_order() {
        let array = GeometryFamily::create_array_from_plain_term(&wkt(&[
            "POINT (-5 0)",
            "POINT (-1 0)",
            "POINT (0 0)",
            "POINT (3 -1)",
            "POINT (3 2)",
        ]))
        .unwrap();
        let bytes = array.cast_to_sortable_bytes().unwrap();
        for i in 1..bytes.len() {
            assert!(bytes.value(i-1) < bytes.value(i), "row {i}");
        }
    }
}

