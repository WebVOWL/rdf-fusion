//! Functions that convert geometries to the serializations of GeoSPARQL.

use datafusion::arrow::array::{Array, BooleanArray};
use datafusion::arrow::compute::nullif;
use datafusion::arrow::datatypes::DataType;
use datafusion::common::exec_err;
use datafusion::logical_expr::{
    ColumnarValue, ScalarFunctionArgs, ScalarUDF, ScalarUDFImpl, Signature, Volatility,
};
use geo::Geometry;
use rdf_fusion_common::{AResult, DFResult};
use rdf_fusion_encoding::typed_family::{
    DowncastTypedFamilyArray, FamilyArray, StringFamilyArray, TypedFamily,
    TypedFamilyArray, TypedFamilyChild, TypedFamilyEncodingRef,
};
use rdf_fusion_encoding::{
    DowncastEncodingArgs, EncodingArray, EncodingName, RdfFusionEncodings, TermEncoding,
    detect_encoding_from_types,
};
use rdf_fusion_functions::scalar::{
    ScalarSparqlFunctionArgs, SparqlUDFTypeSignatureBuilder,
};
use std::fmt::{self, Debug, Formatter};
use std::sync::Arc;

use crate::constants::crs::CRS84;
use crate::encoding::{GeometryFamily, GeometryFamilyArray, GeometryFormat};
use crate::util::projections::{iri_to_proj, transform_crs};

/// geof:asWKT
pub const GEOF_AS_WKT: &str = "http://www.opengis.net/def/function/geosparql/asWKT";

/// geof:asGML
pub const GEOF_AS_GML: &str = "http://www.opengis.net/def/function/geosparql/asGML";

/// geof:asGeoJSON
pub const GEOF_AS_GEOJSON: &str =
    "http://www.opengis.net/def/function/geosparql/asGeoJSON";

/// geof:asKML
pub const GEOF_AS_KML: &str = "http://www.opengis.net/def/function/geosparql/asKML";

/// The supported values of the `gmlProfile` argument of `geof:asGML`. Geometries are written as
/// GML 3.2 elements of the simple features profile with `gml:id`s, which conforms to the schemas
/// of all of these versions.
pub const GML_PROFILES: [&str; 3] = ["3.2", "3.2.1", "3.2.2"];

/// Creates `geof:asWKT(geom)`, which converts a geometry to a `geo:wktLiteral`.
///
/// WKT literals are returned as they are. Arguments that are not geometries yield an unbound
/// result.
pub fn geo_as_wkt_udf(encodings: RdfFusionEncodings) -> Arc<ScalarUDF> {
    Arc::new(ScalarUDF::new_from_impl(SerializationSparqlUDF::new(
        encodings,
        GeometryFormat::Wkt,
    )))
}

/// Creates `geof:asGML(geom, gmlProfile)`, which converts a geometry to a `geo:gmlLiteral`.
///
/// GML 3.2 literals are returned as they are, while other GML literals (e.g., GML 2 or without
/// `gml:id`s) are written anew, which linearizes their arcs. The coordinate reference system is
/// kept as the `srsName`. The `gmlProfile` must be one of
/// [`GML_PROFILES`] and may be omitted. Other profiles, arguments that are not geometries, and
/// geometries with M values, which GML cannot represent, yield an unbound result.
pub fn geo_as_gml_udf(encodings: RdfFusionEncodings) -> Arc<ScalarUDF> {
    Arc::new(ScalarUDF::new_from_impl(SerializationSparqlUDF::new(
        encodings,
        GeometryFormat::Gml,
    )))
}

/// Creates `geof:asGeoJSON(geom)`, which converts a geometry to a `geo:geoJSONLiteral`.
///
/// GeoJSON geometries are returned as they are, while features, literals with a `crs` member,
/// and other literals are written anew as RFC 7946 geometries. GeoJSON is always in CRS84, so
/// geometries in other coordinate reference systems are reprojected. Arguments that are not
/// geometries and geometries that GeoJSON cannot represent (with M values, or multi points with
/// empty points) or that cannot be reprojected (e.g., with Z values) yield an unbound result.
pub fn geo_as_geojson_udf(encodings: RdfFusionEncodings) -> Arc<ScalarUDF> {
    Arc::new(ScalarUDF::new_from_impl(SerializationSparqlUDF::new(
        encodings,
        GeometryFormat::GeoJson,
    )))
}

/// Creates `geof:asKML(geom)`, which converts a geometry to a `geo:kmlLiteral`.
///
/// KML 2.2 geometries are returned as they are, while placemarks, documents, KML that the KML 2.2
/// schema rejects (e.g., without its namespace), and other literals are written anew as KML 2.2
/// geometries. Multi geometries become `MultiGeometry` elements, as KML has no multi geometries.
/// KML is always in CRS84, so geometries in other coordinate reference systems are reprojected.
/// Arguments that are not geometries and geometries with M values, which KML cannot represent,
/// or that cannot be reprojected (e.g., with Z values) yield an unbound result.
pub fn geo_as_kml_udf(encodings: RdfFusionEncodings) -> Arc<ScalarUDF> {
    Arc::new(ScalarUDF::new_from_impl(SerializationSparqlUDF::new(
        encodings,
        GeometryFormat::Kml,
    )))
}

/// Returns the IRI of the function that converts geometries to the format.
fn function_iri(format: GeometryFormat) -> &'static str {
    match format {
        GeometryFormat::Wkt => GEOF_AS_WKT,
        GeometryFormat::Gml => GEOF_AS_GML,
        GeometryFormat::GeoJson => GEOF_AS_GEOJSON,
        GeometryFormat::Kml => GEOF_AS_KML,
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
            .field("name", &self.name())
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
        let type_signature = if format == GeometryFormat::Gml {
            builder.with_binary_arity().build()
        } else {
            builder.build()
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

    tf_encoding.create_array_from_family(
        geometries.to_format_reprojected(format, &reproject_to_crs84)?,
    )
}

/// Reprojects a geometry to CRS84, which GeoJSON and KML are always in. Returns `None` for
/// coordinate reference systems that are not supported.
fn reproject_to_crs84(geometry: Geometry, crs: &str) -> Option<Geometry> {
    transform_crs(geometry, iri_to_proj(crs).ok()?, iri_to_proj(CRS84).ok()?).ok()
}

/// Returns whether the row holds one of the [`GML_PROFILES`] as a string without language tag.
fn is_supported_profile(profiles: &StringFamilyArray, index: usize) -> bool {
    profiles.language_array().is_null(index)
        && GML_PROFILES.contains(&profiles.value_array().value(index).trim())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::constants::{
        GEO_GEOJSON_LITERAL, GEO_GML_LITERAL, GEO_KML_LITERAL, GEO_WKT_LITERAL,
    };
    use crate::encoding::{parse_gml, parse_wkt};
    use crate::test_utils::{
        create_default_encodings, evaluate_binary_function_for_test,
        evaluate_function_for_test,
    };
    use datafusion::arrow::array::{ArrayRef, StringArray};
    use rdf_fusion_common::vocab::{rdf, xsd};
    use rdf_fusion_encoding::plain_term::PlainTermArray;

    const GML_POINT: &str = r#"<gml:Point xmlns:gml="http://www.opengis.net/ont/gml"><gml:pos>3 4</gml:pos></gml:Point>"#;
    const GML32_POINT: &str = r#"<gml:Point gml:id="p" xmlns:gml="http://www.opengis.net/gml/3.2" srsName="http://www.opengis.net/def/crs/OGC/1.3/CRS84"><gml:name>P</gml:name><gml:pos>3 4</gml:pos></gml:Point>"#;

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
            (GML32_POINT, GEO_GML_LITERAL, None),
            // Not in the GML 3.2 namespace
            (GML_POINT, GEO_GML_LITERAL, None),
            ("5", xsd::INTEGER.as_str(), None),
            ("garbage", GEO_WKT_LITERAL, None),
            // GML has no M values.
            ("POINT M (1 2 3)", GEO_WKT_LITERAL, None),
        ]);
        let batches = evaluate_function_for_test(input, udf)
            .collect()
            .await
            .unwrap();
        let output = to_plain_terms(batches[0].column(1));
        let parts = output.as_parts();

        assert_gml(&output, 0, "POINT (1 2)");
        // GML 3.2 literals are returned as they are, other GML literals are written anew.
        assert_eq!(parts.data_type.value(1), GEO_GML_LITERAL);
        assert_eq!(parts.value.value(1), GML32_POINT);
        assert_gml(&output, 2, "POINT (3 4)");
        for unbound in 3..6 {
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
        let batches = evaluate_binary_function_for_test(geometries, profiles, udf)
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
        let batches = evaluate_function_for_test(input, udf)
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

    /// Evaluates the unary function and returns the lexical forms of the results (`None` for
    /// unbound rows), which must have the datatype.
    async fn lexical_forms(
        udf: Arc<ScalarUDF>,
        input: ArrayRef,
        datatype: &str,
    ) -> Vec<Option<String>> {
        let batches = evaluate_function_for_test(input, udf)
            .collect()
            .await
            .unwrap();
        let output = to_plain_terms(batches[0].column(1));
        let parts = output.as_parts();
        (0..parts.struct_array.len())
            .map(|i| {
                (!parts.struct_array.is_null(i)).then(|| {
                    assert_eq!(parts.data_type.value(i), datatype);
                    parts.value.value(i).to_owned()
                })
            })
            .collect()
    }

    #[tokio::test]
    async fn test_as_geojson() {
        let udf = geo_as_geojson_udf(create_default_encodings());
        assert_eq!(udf.name(), GEOF_AS_GEOJSON);

        let geometry = r#"{"type":"Point","coordinates":[1,2],"bbox":[1,2,1,2]}"#;
        let feature = r#"{"type":"Feature","properties":{},"geometry":{"type":"Point","coordinates":[3,4]}}"#;
        let input = literals(&[
            ("POINT Z (1 2 3)", GEO_WKT_LITERAL, None),
            (GML_POINT, GEO_GML_LITERAL, None),
            (geometry, GEO_GEOJSON_LITERAL, None),
            (feature, GEO_GEOJSON_LITERAL, None),
            ("GEOMETRYCOLLECTION EMPTY", GEO_WKT_LITERAL, None),
            ("POINT EMPTY", GEO_WKT_LITERAL, None),
            // GeoJSON has no empty positions and no M values.
            ("MULTIPOINT ((1 2), EMPTY)", GEO_WKT_LITERAL, None),
            ("POINT M (1 2 3)", GEO_WKT_LITERAL, None),
            ("5", xsd::INTEGER.as_str(), None),
        ]);
        let output = lexical_forms(udf, input, GEO_GEOJSON_LITERAL).await;

        // GeoJSON geometries are returned as they are, features are written anew.
        let expected = [
            Some(r#"{"type":"Point","coordinates":[1,2,3]}"#),
            Some(r#"{"type":"Point","coordinates":[3,4]}"#),
            Some(geometry),
            Some(r#"{"type":"Point","coordinates":[3,4]}"#),
            Some(r#"{"type":"GeometryCollection","geometries":[]}"#),
            Some(r#"{"type":"Point","coordinates":[]}"#),
            None,
            None,
            None,
        ];
        assert_eq!(output, expected.map(|value| value.map(str::to_owned)));
    }

    #[tokio::test]
    async fn test_as_kml() {
        let udf = geo_as_kml_udf(create_default_encodings());
        assert_eq!(udf.name(), GEOF_AS_KML);

        let geometry = r#"<Point xmlns="http://www.opengis.net/kml/2.2"><extrude>1</extrude><coordinates>1,2</coordinates></Point>"#;
        let input = literals(&[
            ("MULTIPOINT Z ((1 2 3), EMPTY)", GEO_WKT_LITERAL, None),
            (geometry, GEO_KML_LITERAL, None),
            // Without the KML 2.2 namespace
            (
                "<Point><coordinates>3,4</coordinates></Point>",
                GEO_KML_LITERAL,
                None,
            ),
            (
                "<Placemark><name>A</name><Point><coordinates>3,4</coordinates></Point></Placemark>",
                GEO_KML_LITERAL,
                None,
            ),
            // KML has no M values.
            ("POINT M (1 2 3)", GEO_WKT_LITERAL, None),
            ("5", xsd::INTEGER.as_str(), None),
        ]);
        let output = lexical_forms(udf, input, GEO_KML_LITERAL).await;

        // KML 2.2 geometries are returned as they are, other literals are written anew.
        let point = r#"<Point xmlns="http://www.opengis.net/kml/2.2"><coordinates>3,4</coordinates></Point>"#;
        let expected = [
            Some(
                r#"<MultiGeometry xmlns="http://www.opengis.net/kml/2.2"><Point><coordinates>1,2,3</coordinates></Point><Point/></MultiGeometry>"#,
            ),
            Some(geometry),
            Some(point),
            Some(point),
            None,
            None,
        ];
        assert_eq!(output, expected.map(|value| value.map(str::to_owned)));
    }

    #[tokio::test]
    async fn test_reprojects_geometries_for_geojson_and_kml() {
        use geo_traits::{CoordTrait, GeometryTrait, GeometryType};

        let encodings = create_default_encodings();
        // One degree east of the origin
        let web_mercator =
            "<http://www.opengis.net/def/crs/EPSG/0/3857> POINT (111319.49079327357 0)";
        for (udf, format) in [
            (
                geo_as_geojson_udf(encodings.clone()),
                GeometryFormat::GeoJson,
            ),
            (geo_as_kml_udf(encodings.clone()), GeometryFormat::Kml),
        ] {
            let input = literals(&[
                (web_mercator, GEO_WKT_LITERAL, None),
                // Not supported
                (
                    "<http://example.com/crs> POINT (1 2)",
                    GEO_WKT_LITERAL,
                    None,
                ),
            ]);
            let output = lexical_forms(udf, input, format.datatype()).await;

            let geometry = format.parse(output[0].as_deref().unwrap()).unwrap();
            let GeometryType::Point(point) = geometry.as_type() else {
                panic!("Expected a point, got {output:?}");
            };
            let coord = point.coord().unwrap();
            assert!(
                (coord.x() - 1.0).abs() < 1e-9 && coord.y().abs() < 1e-9,
                "{output:?}"
            );
            assert_eq!(output[1], None);
        }

        // GML keeps the coordinate reference system.
        let output = lexical_forms(
            geo_as_gml_udf(encodings),
            literals(&[(web_mercator, GEO_WKT_LITERAL, None)]),
            GEO_GML_LITERAL,
        )
        .await;
        let gml = output[0].as_deref().unwrap();
        assert!(
            gml.contains(r#"srsName="http://www.opengis.net/def/crs/EPSG/0/3857""#),
            "{gml}"
        );
    }
}
