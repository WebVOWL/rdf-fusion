//! Functions that convert geometries to the serializations of GeoSPARQL.

use crate::scalar::args::ScalarSparqlFunctionArgs;
use crate::scalar::signature::SparqlUDFTypeSignatureBuilder;
use datafusion::arrow::array::{Array, BooleanArray};
use datafusion::arrow::compute::nullif;
use datafusion::arrow::datatypes::DataType;
use datafusion::common::exec_err;
use datafusion::logical_expr::{
    ColumnarValue, ScalarFunctionArgs, ScalarUDF, ScalarUDFImpl, Signature, Volatility,
};
use rdf_fusion_common::{AResult, DFResult};
use rdf_fusion_encoding::typed_family::{
    DowncastTypedFamilyArray, FamilyArray, GeometryFamily, GeometryFamilyArray,
    GeometryFormat, StringFamilyArray, TypedFamily, TypedFamilyArray, TypedFamilyChild,
    TypedFamilyEncodingRef,
};
use rdf_fusion_encoding::{
    DowncastEncodingArgs, EncodingArray, EncodingName, RdfFusionEncodings, TermEncoding,
    detect_encoding_from_types,
};
use std::fmt::{self, Debug, Formatter};

/// geof:asWKT
pub const GEOF_AS_WKT: &str = "http://www.opengis.net/def/function/geosparql/asWKT";

/// geof:asGML
pub const GEOF_AS_GML: &str = "http://www.opengis.net/def/function/geosparql/asGML";

/// The supported values of the `gmlProfile` argument of `geof:asGML`. Geometries are written as
/// GML 3.2 elements of the simple features profile with `gml:id`s, which conforms to the schemas
/// of all of these versions.
pub const GML_PROFILES: [&str; 3] = ["3.2", "3.2.1", "3.2.2"];

/// Creates `geof:asWKT(geom)`, which converts a geometry to a `geo:wktLiteral`.
///
/// WKT literals are returned as they are. Arguments that are not geometries yield an unbound
/// result.
pub fn geo_as_wkt_udf(encodings: RdfFusionEncodings) -> ScalarUDF {
    ScalarUDF::new_from_impl(SerializationSparqlUDF::new(encodings, GeometryFormat::Wkt))
}

/// Creates `geof:asGML(geom, gmlProfile)`, which converts a geometry to a `geo:gmlLiteral`.
///
/// GML literals are returned as they are. The `gmlProfile` must be one of [`GML_PROFILES`] and
/// may be omitted. Other profiles, arguments that are not geometries, and geometries with M
/// values, which GML cannot represent, yield an unbound result.
pub fn geo_as_gml_udf(encodings: RdfFusionEncodings) -> ScalarUDF {
    ScalarUDF::new_from_impl(SerializationSparqlUDF::new(encodings, GeometryFormat::Gml))
}

/// Returns the IRI of the function that converts geometries to the format.
fn function_iri(format: GeometryFormat) -> &'static str {
    match format {
        GeometryFormat::Wkt => GEOF_AS_WKT,
        GeometryFormat::Gml => GEOF_AS_GML,
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct SerializationSparqlUDF {
    encodings: RdfFusionEncodings,
    format: GeometryFormat,
    signature: Signature,
}

impl Debug for SerializationSparqlUDF {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("SerializationSparqlUDF")
            .field("format", &self.format)
            .field("encodings", &self.encodings)
            .finish()
    }
}

impl SerializationSparqlUDF {
    fn new(encodings: RdfFusionEncodings, format: GeometryFormat) -> Self {
        let builder = SparqlUDFTypeSignatureBuilder::new()
            .with_supported_encoding(encodings.typed_family().as_ref())
            .with_unary_arity();
        // Only geof:asGML has a second argument, the gmlProfile.
        let type_signature = match format {
            GeometryFormat::Wkt => builder.build(),
            GeometryFormat::Gml => builder.with_binary_arity().build(),
        };
        Self {
            encodings,
            format,
            signature: Signature::new(type_signature, Volatility::Immutable),
        }
    }
}

impl ScalarUDFImpl for SerializationSparqlUDF {
    fn name(&self) -> &str {
        function_iri(self.format)
    }

    fn signature(&self) -> &Signature {
        &self.signature
    }

    fn return_type(&self, arg_types: &[DataType]) -> DFResult<DataType> {
        match detect_encoding_from_types(&self.encodings, arg_types)? {
            Some(EncodingName::TypedFamily) => {
                Ok(self.encodings.typed_family().data_type().clone())
            }
            _ => exec_err!("{} is only supported for TypedFamily encoding", self.name()),
        }
    }

    fn invoke_with_args(&self, args: ScalarFunctionArgs) -> DFResult<ColumnarValue> {
        let args = ScalarSparqlFunctionArgs::try_from_args(&args, &self.encodings)?;
        let Some(DowncastEncodingArgs::TypedFamily(tf_args)) = args.downcast_arrays()
        else {
            return exec_err!(
                "{} is only supported for TypedFamily encoding",
                self.name()
            );
        };

        let tf_encoding = self.encodings.typed_family();
        let result = tf_args
            .map_children_tf(|children| serialize(children, self.format, tf_encoding))?;
        Ok(ColumnarValue::Array(result.into_array_ref()))
    }
}

/// Converts the geometries in the first child to literals of the `format`. For `geof:asGML`, the
/// optional second child holds the `gmlProfile`s.
fn serialize(
    children: &[TypedFamilyChild],
    format: GeometryFormat,
    tf_encoding: &TypedFamilyEncodingRef,
) -> AResult<TypedFamilyArray> {
    let number_rows = children[0].number_rows();
    let DowncastTypedFamilyArray::Extension(GeometryFamily::FAMILY_ID, geometries) =
        children[0].as_downcast_array()
    else {
        return tf_encoding.create_null_array(number_rows);
    };
    let mut geometries = GeometryFamilyArray::from_array_unchecked(geometries);

    // The profiles are checked first, such that only the rows with a supported profile are
    // converted.
    if let Some(profiles) = children.get(1) {
        let DowncastTypedFamilyArray::String(profiles) = profiles.as_downcast_array()
        else {
            return tf_encoding.create_null_array(number_rows);
        };
        let unsupported = (0..number_rows)
            .map(|i| Some(!is_supported_profile(&profiles, i)))
            .collect::<BooleanArray>();
        if unsupported.true_count() == number_rows {
            return tf_encoding.create_null_array(number_rows);
        }
        if unsupported.true_count() > 0 {
            // The conversion skips the null rows.
            let nulled = nullif(geometries.inner_ref().as_ref(), &unsupported)?;
            geometries = GeometryFamilyArray::from_array_unchecked(nulled);
        }
    }

    tf_encoding.create_array_from_family(geometries.to_format(format)?)
}

/// Returns whether the row holds one of the [`GML_PROFILES`] as a string without language tag.
fn is_supported_profile(profiles: &StringFamilyArray, index: usize) -> bool {
    profiles.language_array().is_null(index)
        && GML_PROFILES.contains(&profiles.value_array().value(index).trim())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::{
        create_default_encodings, evaluate_binary_function_for_test,
        evaluate_function_for_test,
    };
    use datafusion::arrow::array::{ArrayRef, StringArray};
    use rdf_fusion_common::vocab::{rdf, xsd};
    use rdf_fusion_encoding::plain_term::PlainTermArray;
    use rdf_fusion_encoding::typed_family::{
        GEO_GML_LITERAL, GEO_WKT_LITERAL, parse_gml, parse_wkt,
    };
    use std::sync::Arc;

    const GML_POINT: &str = r#"<gml:Point xmlns:gml="http://www.opengis.net/ont/gml"><gml:pos>3 4</gml:pos></gml:Point>"#;

    /// Creates a typed family array from (value, datatype, language) triples.
    fn literals(values: &[(&str, &str, Option<&str>)]) -> ArrayRef {
        let input = PlainTermArray::try_new_literals(
            StringArray::from(values.iter().map(|(v, _, _)| *v).collect::<Vec<_>>()),
            StringArray::from(values.iter().map(|(_, d, _)| *d).collect::<Vec<_>>()),
            StringArray::from(values.iter().map(|(_, _, l)| *l).collect::<Vec<_>>()),
            None,
        )
        .unwrap();
        create_default_encodings()
            .typed_family()
            .cast_from_plain_term_array(&input)
            .unwrap()
            .into_array_ref()
    }

    fn to_plain_terms(array: &ArrayRef) -> PlainTermArray {
        let tf_encoding = Arc::clone(create_default_encodings().typed_family());
        TypedFamilyArray::try_new(tf_encoding, Arc::clone(array))
            .unwrap()
            .as_plain_term_array()
            .unwrap()
    }

    /// Asserts that the row is a GML literal that has been written for the given WKT point.
    fn assert_gml(output: &PlainTermArray, index: usize, expected_wkt: &str) {
        let parts = output.as_parts();
        assert_eq!(parts.data_type.value(index), GEO_GML_LITERAL);
        let gml = parts.value.value(index);
        assert!(
            gml.starts_with(
                r#"<gml:Point gml:id="g0" xmlns:gml="http://www.opengis.net/gml/3.2""#
            ),
            "{gml}"
        );
        assert_eq!(parse_gml(gml), parse_wkt(expected_wkt));
    }

    #[tokio::test]
    async fn test_as_gml() {
        let udf = geo_as_gml_udf(create_default_encodings());
        assert_eq!(udf.name(), GEOF_AS_GML);

        let input = literals(&[
            ("POINT (1 2)", GEO_WKT_LITERAL, None),
            (GML_POINT, GEO_GML_LITERAL, None),
            ("5", xsd::INTEGER.as_str(), None),
            ("garbage", GEO_WKT_LITERAL, None),
            // GML has no M values.
            ("POINT M (1 2 3)", GEO_WKT_LITERAL, None),
        ]);
        let batches = evaluate_function_for_test(input, Arc::new(udf))
            .collect()
            .await
            .unwrap();
        let output = to_plain_terms(batches[0].column(1));
        let parts = output.as_parts();

        assert_gml(&output, 0, "POINT (1 2)");
        // GML literals are returned as they are.
        assert_eq!(parts.data_type.value(1), GEO_GML_LITERAL);
        assert_eq!(parts.value.value(1), GML_POINT);
        for unbound in 2..5 {
            assert!(parts.struct_array.is_null(unbound));
        }
    }

    #[tokio::test]
    async fn test_as_gml_with_profile() {
        let udf = geo_as_gml_udf(create_default_encodings());

        let geometries = literals(&[("POINT (1 2)", GEO_WKT_LITERAL, None); 5]);
        let profiles = literals(&[
            ("3.2.1", xsd::STRING.as_str(), None),
            ("3.2", xsd::STRING.as_str(), None),
            ("2.1.2", xsd::STRING.as_str(), None),
            ("3.2.1", rdf::LANG_STRING.as_str(), Some("en")),
            ("3", xsd::INTEGER.as_str(), None),
        ]);
        let batches =
            evaluate_binary_function_for_test(geometries, profiles, Arc::new(udf))
                .collect()
                .await
                .unwrap();
        let output = to_plain_terms(batches[0].column(2));

        assert_gml(&output, 0, "POINT (1 2)");
        assert_gml(&output, 1, "POINT (1 2)");
        for unsupported in 2..5 {
            assert!(output.as_parts().struct_array.is_null(unsupported));
        }
    }

    #[tokio::test]
    async fn test_as_wkt() {
        let udf = geo_as_wkt_udf(create_default_encodings());
        assert_eq!(udf.name(), GEOF_AS_WKT);

        let input = literals(&[
            (GML_POINT, GEO_GML_LITERAL, None),
            ("Point(10.0 20)", GEO_WKT_LITERAL, None),
            ("5", xsd::INTEGER.as_str(), None),
            ("garbage", GEO_WKT_LITERAL, None),
        ]);
        let batches = evaluate_function_for_test(input, Arc::new(udf))
            .collect()
            .await
            .unwrap();
        let output = to_plain_terms(batches[0].column(1));
        let parts = output.as_parts();

        // WKT literals are returned as they are.
        for (index, expected) in [(0, "POINT(3 4)"), (1, "Point(10.0 20)")] {
            assert_eq!(parts.data_type.value(index), GEO_WKT_LITERAL);
            assert_eq!(parts.value.value(index), expected);
        }
        assert!(parts.struct_array.is_null(2));
        assert!(parts.struct_array.is_null(3));
    }
}
