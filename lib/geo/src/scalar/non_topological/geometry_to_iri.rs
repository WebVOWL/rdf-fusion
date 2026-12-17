use datafusion::arrow::array::{Array, StringArray};
use datafusion::arrow::datatypes::DataType;
use datafusion::common::exec_err;
use datafusion::logical_expr::{
    ColumnarValue, ScalarFunctionArgs, ScalarUDF, ScalarUDFImpl, Signature, Volatility,
};
use rdf_fusion_common::vocab::xsd;
use rdf_fusion_common::{AResult, DFResult};
use rdf_fusion_encoding::plain_term::{PlainTermArray, PlainTermType};
use rdf_fusion_encoding::typed_family::{
    DowncastTypedFamilyArray, FamilyArray, TypedFamily, TypedFamilyArray,
    TypedFamilyEncodingRef,
};
use rdf_fusion_encoding::{
    DowncastEncodingArgs, EncodingArray, EncodingName, RdfFusionEncodings, TermEncoding,
    detect_encoding_from_types,
};
use rdf_fusion_functions::scalar::{
    ScalarSparqlFunctionArgs, SparqlUDFTypeSignatureBuilder,
};
use std::fmt::{Debug, Display, Formatter};
use std::sync::Arc;

use crate::encoding::{
    GeometryFamily, GeometryFamilyArray, GeometryFormat, GeometryKind,
};
use crate::scalar::modular::ModularUDFImpl;
use crate::scalar::non_topological::NonTopological;
use crate::util::modular_helpers::get_downcast_to_geo_family_arr;

/// geof:geometryType
pub const GEOF_GEOMETRY_TYPE: &str =
    "http://www.opengis.net/def/function/geosparql/geometryType";

/// `geof:getSRID(geom)`, which returns the IRI of the spatial reference system of a geometry as an
/// `xsd:anyURI`. Literals that do not declare one (e.g., WKT without an IRI) are in CRS84, and
/// arguments that are not valid geometries yield an unbound result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct GetSrid;

impl Display for GetSrid {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(&NonTopological::GetSRID.to_string())
    }
}

impl ModularUDFImpl for GetSrid {
    const ARITY: usize = 1;
    type DowncastArgs = GeometryFamilyArray;
    type Args<'a> = Option<&'a str>;
    type Return<'b> = Option<&'b str>;

    fn get_closure<'c>(&self) -> impl Fn(Self::Args<'c>) -> Self::Return<'c> {
        |x| x
    }

    fn results_to_tf<'d>(
        results: impl Iterator<Item = Self::Return<'d>>,
        tf_encoding: &TypedFamilyEncodingRef,
    ) -> AResult<TypedFamilyArray> {
        tf_encoding.cast_from_plain_term_array(&any_uri_literals(results.collect()))
    }

    fn get_downcast_args(
        downcasts: Vec<DowncastTypedFamilyArray>,
    ) -> Option<Self::DowncastArgs> {
        get_downcast_to_geo_family_arr(downcasts)
    }

    fn make_args(
        downcast_args: &Self::DowncastArgs,
    ) -> impl Iterator<Item = Self::Args<'_>> {
        // The CRS of a row is null for CRS84, but also if its literal cannot be parsed.
        downcast_args
            .crs_iter()
            .enumerate()
            .map(move |(i, crs)| downcast_args.is_valid(i).then_some(crs))
    }
}

/// Creates `geof:geometryType(geom)`, which returns the Simple Features type of a geometry
/// (e.g., `sf:Point`) as an `xsd:anyURI`.
///
/// The type is the one of the literal, which the GeoArrow geometry may lose (e.g., a collection
/// with a single member becomes the member). Typed values store it when they are parsed, and plain
/// terms are parsed directly, without creating GeoArrow geometries. Both accept the same literals.
/// Arguments that are not geometries yield an unbound result.
pub fn geo_geometry_type_udf(encodings: RdfFusionEncodings) -> Arc<ScalarUDF> {
    Arc::new(ScalarUDF::new_from_impl(GeometryTypeSparqlUDF::new(
        encodings,
    )))
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct GeometryTypeSparqlUDF {
    encodings: RdfFusionEncodings,
    signature: Signature,
}

impl Debug for GeometryTypeSparqlUDF {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GeometryTypeSparqlUDF")
            .field("encodings", &self.encodings)
            .finish()
    }
}

impl GeometryTypeSparqlUDF {
    fn new(encodings: RdfFusionEncodings) -> Self {
        // Plain terms come first, such that stored literals are not converted to GeoArrow.
        let type_signature = SparqlUDFTypeSignatureBuilder::new()
            .with_supported_encoding(encodings.plain_term().as_ref())
            .with_supported_encoding(encodings.typed_family().as_ref())
            .with_unary_arity()
            .build();
        Self {
            encodings,
            signature: Signature::new(type_signature, Volatility::Immutable),
        }
    }
}

impl ScalarUDFImpl for GeometryTypeSparqlUDF {
    fn name(&self) -> &str {
        GEOF_GEOMETRY_TYPE
    }

    fn signature(&self) -> &Signature {
        &self.signature
    }

    fn return_type(&self, arg_types: &[DataType]) -> DFResult<DataType> {
        match detect_encoding_from_types(&self.encodings, arg_types)? {
            Some(EncodingName::PlainTerm) => {
                Ok(self.encodings.plain_term().data_type().clone())
            }
            Some(EncodingName::TypedFamily) => {
                Ok(self.encodings.typed_family().data_type().clone())
            }
            _ => exec_err!(
                "{} is only supported for PlainTerm and TypedFamily encoding",
                self.name()
            ),
        }
    }

    fn invoke_with_args(&self, args: ScalarFunctionArgs) -> DFResult<ColumnarValue> {
        let args = ScalarSparqlFunctionArgs::try_from_args(&args, &self.encodings)?;
        let result = match args.downcast_arrays() {
            Some(DowncastEncodingArgs::PlainTerm(pt_args)) => {
                plain_term_geometry_types(pt_args.get(0)).into_array_ref()
            }
            Some(DowncastEncodingArgs::TypedFamily(tf_args)) => {
                let tf_encoding = self.encodings.typed_family();
                tf_args
                    .map_children_tf_unary(|child| match child.as_downcast_array() {
                        DowncastTypedFamilyArray::Extension(
                            GeometryFamily::FAMILY_ID,
                            array,
                        ) => {
                            let geometries =
                                GeometryFamilyArray::from_array_unchecked(array);
                            tf_encoding.cast_from_plain_term_array(
                                &family_geometry_types(&geometries),
                            )
                        }
                        _ => tf_encoding.create_null_array(child.number_rows()),
                    })?
                    .into_array_ref()
            }
            _ => exec_err!(
                "{} is only supported for PlainTerm and TypedFamily encoding",
                self.name()
            )?,
        };
        Ok(ColumnarValue::Array(result))
    }
}

/// Returns the types of the geometry literals among the plain terms.
fn plain_term_geometry_types(terms: &PlainTermArray) -> PlainTermArray {
    let parts = terms.as_parts();
    let iris = (0..terms.len())
        .map(|i| {
            let is_literal = parts.struct_array.is_valid(i)
                && matches!(
                    PlainTermType::try_from(parts.term_type.value(i)),
                    Ok(PlainTermType::Literal)
                );
            if !is_literal {
                return None;
            }
            let format = GeometryFormat::from_datatype(parts.data_type.value(i))?;
            let geometry = format.parse(parts.value.value(i))?;
            Some(sf_type(GeometryKind::of(&geometry)))
        })
        .collect();
    any_uri_literals(iris)
}

/// Returns the types of the geometries, which are stored with them.
fn family_geometry_types(geometries: &GeometryFamilyArray) -> PlainTermArray {
    let iris = (0..geometries.inner_ref().len())
        .map(|i| geometries.kind(i).map(sf_type))
        .collect();
    any_uri_literals(iris)
}

/// Returns the IRI of the Simple Features class of the geometry type.
fn sf_type(kind: GeometryKind) -> &'static str {
    match kind {
        GeometryKind::Point => "http://www.opengis.net/ont/sf#Point",
        GeometryKind::LineString => "http://www.opengis.net/ont/sf#LineString",
        GeometryKind::Polygon => "http://www.opengis.net/ont/sf#Polygon",
        GeometryKind::MultiPoint => "http://www.opengis.net/ont/sf#MultiPoint",
        GeometryKind::MultiLineString => "http://www.opengis.net/ont/sf#MultiLineString",
        GeometryKind::MultiPolygon => "http://www.opengis.net/ont/sf#MultiPolygon",
        GeometryKind::GeometryCollection => {
            "http://www.opengis.net/ont/sf#GeometryCollection"
        }
    }
}

/// Creates `xsd:anyURI` literals of the IRIs. Null IRIs are null terms.
fn any_uri_literals(iris: StringArray) -> PlainTermArray {
    let len = iris.len();
    let datatypes = (0..len)
        .map(|i| iris.is_valid(i).then_some(xsd::ANY_URI.as_str()))
        .collect::<StringArray>();
    let nulls = iris.nulls().cloned();
    PlainTermArray::try_new_literals(iris, datatypes, StringArray::new_null(len), nulls)
        .expect("The arrays have the same length")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::constants::crs::CRS84;
    use crate::constants::{
        GEO_GEOJSON_LITERAL, GEO_GML_LITERAL, GEO_KML_LITERAL, GEO_WKT_LITERAL,
    };
    use crate::scalar::non_topological::geo_get_srid_udf;
    use crate::test_utils::{create_default_encodings, evaluate_function_for_test};
    use datafusion::arrow::array::ArrayRef;

    const SF: &str = "http://www.opengis.net/ont/sf#";

    /// Literals, and the local name of their Simple Features type (`None` if unbound).
    const CASES: [(&str, &str, Option<&str>); 14] = [
        ("POINT (1 2)", GEO_WKT_LITERAL, Some("Point")),
        // GeoArrow stores these as a point, and cannot convert an empty point.
        (
            "GEOMETRYCOLLECTION (POINT (1 2))",
            GEO_WKT_LITERAL,
            Some("GeometryCollection"),
        ),
        ("POINT EMPTY", GEO_WKT_LITERAL, Some("Point")),
        (
            "<MultiGeometry><geometryMember><Point><pos>1 2</pos></Point></geometryMember></MultiGeometry>",
            GEO_GML_LITERAL,
            Some("GeometryCollection"),
        ),
        (
            "<Curve><segments><LineStringSegment><posList>0 0 1 1</posList></LineStringSegment></segments></Curve>",
            GEO_GML_LITERAL,
            Some("LineString"),
        ),
        (
            r#"{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,0]]]}"#,
            GEO_GEOJSON_LITERAL,
            Some("Polygon"),
        ),
        (
            "<MultiGeometry><Point><coordinates>1,2</coordinates></Point></MultiGeometry>",
            GEO_KML_LITERAL,
            Some("GeometryCollection"),
        ),
        // A collection gets the dimension of its members.
        (
            "GEOMETRYCOLLECTION (POINT Z (1 2 3))",
            GEO_WKT_LITERAL,
            Some("GeometryCollection"),
        ),
        // The members of a collection must have the same dimension.
        (
            "GEOMETRYCOLLECTION (POINT Z (1 2 3), POINT (1 2))",
            GEO_WKT_LITERAL,
            None,
        ),
        // Empty literals are empty collections, and GeoJSON points may have empty coordinates.
        ("", GEO_WKT_LITERAL, Some("GeometryCollection")),
        (
            r#"{"type":"Point","coordinates":[]}"#,
            GEO_GEOJSON_LITERAL,
            Some("Point"),
        ),
        // An invalid literal does not affect the other rows.
        ("garbage", GEO_WKT_LITERAL, None),
        ("5", "http://www.w3.org/2001/XMLSchema#integer", None),
        (
            "POINT (1 2)",
            "http://www.w3.org/2001/XMLSchema#string",
            None,
        ),
    ];

    fn plain_terms() -> PlainTermArray {
        PlainTermArray::try_new_literals(
            StringArray::from(CASES.iter().map(|(v, _, _)| *v).collect::<Vec<_>>()),
            StringArray::from(CASES.iter().map(|(_, d, _)| *d).collect::<Vec<_>>()),
            StringArray::new_null(CASES.len()),
            None,
        )
        .unwrap()
    }

    async fn evaluate(input: ArrayRef) -> ArrayRef {
        let udf = geo_geometry_type_udf(create_default_encodings());
        let batches = evaluate_function_for_test(input, udf)
            .collect()
            .await
            .unwrap();
        Arc::clone(batches[0].column(1))
    }

    fn assert_types(output: &PlainTermArray) {
        let parts = output.as_parts();
        for (i, (value, _, expected)) in CASES.iter().enumerate() {
            match expected {
                Some(name) => {
                    assert_eq!(parts.value.value(i), format!("{SF}{name}"), "{value}");
                    assert_eq!(parts.data_type.value(i), xsd::ANY_URI.as_str());
                }
                None => assert!(parts.struct_array.is_null(i), "{value}"),
            }
        }
    }

    #[tokio::test]
    async fn test_geometry_type_of_plain_terms() {
        let output = evaluate(plain_terms().into_array_ref()).await;
        let output = create_default_encodings()
            .plain_term()
            .try_new_array(output)
            .unwrap();
        assert_types(&output);
    }

    #[tokio::test]
    async fn test_geometry_type_of_typed_values() {
        let encodings = create_default_encodings();
        let tf_encoding = Arc::clone(encodings.typed_family());
        let input = tf_encoding
            .cast_from_plain_term_array(&plain_terms())
            .unwrap()
            .into_array_ref();

        let output = evaluate(input).await;
        let output = TypedFamilyArray::try_new(tf_encoding, output)
            .unwrap()
            .as_plain_term_array()
            .unwrap();
        assert_types(&output);
    }

    #[test]
    fn test_name() {
        let udf = geo_geometry_type_udf(create_default_encodings());
        assert_eq!(
            udf.name(),
            "http://www.opengis.net/def/function/geosparql/geometryType"
        );
        assert_eq!(GEOF_GEOMETRY_TYPE, udf.name());
    }

    const EPSG_4326: &str = "http://www.opengis.net/def/crs/EPSG/0/4326";
    const EPSG_25832: &str = "http://www.opengis.net/def/crs/EPSG/0/25832";
    const XSD_INTEGER: &str = "http://www.w3.org/2001/XMLSchema#integer";

    #[tokio::test]
    async fn test_get_srid() {
        // Literals, and the IRI of their spatial reference system (`None` if unbound).
        let cases = [
            ("POINT (10 20)".to_owned(), GEO_WKT_LITERAL, Some(CRS84)),
            (
                format!("<{EPSG_25832}> POINT (724000 6176000)"),
                GEO_WKT_LITERAL,
                Some(EPSG_25832),
            ),
            // The other identifiers of CRS84 become its IRI.
            (
                "<urn:ogc:def:crs:OGC:1.3:CRS84> POINT (1 2)".to_owned(),
                GEO_WKT_LITERAL,
                Some(CRS84),
            ),
            // An empty literal is an empty geometry.
            (String::new(), GEO_WKT_LITERAL, Some(CRS84)),
            (
                format!(r#"<Point srsName="{CRS84}"><pos>1 2</pos></Point>"#),
                GEO_GML_LITERAL,
                Some(CRS84),
            ),
            (
                "<Point><pos>1 2</pos></Point>".to_owned(),
                GEO_GML_LITERAL,
                Some(CRS84),
            ),
            (
                format!(r#"<Point srsName="{EPSG_4326}"><pos>2 1</pos></Point>"#),
                GEO_GML_LITERAL,
                Some(EPSG_4326),
            ),
            (
                r#"{"type":"Point","coordinates":[1,2]}"#.to_owned(),
                GEO_GEOJSON_LITERAL,
                Some(CRS84),
            ),
            (
                "<Point><coordinates>1,2</coordinates></Point>".to_owned(),
                GEO_KML_LITERAL,
                Some(CRS84),
            ),
            // Invalid literals and other terms are unbound.
            ("garbage".to_owned(), GEO_WKT_LITERAL, None),
            ("5".to_owned(), XSD_INTEGER, None),
        ];
        let encodings = create_default_encodings();
        let tf_encoding = Arc::clone(encodings.typed_family());

        let input = PlainTermArray::try_new_literals(
            StringArray::from(
                cases.iter().map(|(v, _, _)| v.as_str()).collect::<Vec<_>>(),
            ),
            StringArray::from(cases.iter().map(|(_, d, _)| *d).collect::<Vec<_>>()),
            StringArray::new_null(cases.len()),
            None,
        )
        .unwrap();
        let input = tf_encoding
            .cast_from_plain_term_array(&input)
            .unwrap()
            .into_array_ref();

        let udf = geo_get_srid_udf(encodings);
        assert_eq!(udf.name(), GetSrid.to_string());
        let batches = evaluate_function_for_test(input, udf)
            .collect()
            .await
            .unwrap();
        let output =
            TypedFamilyArray::try_new(tf_encoding, Arc::clone(batches[0].column(1)))
                .unwrap()
                .as_plain_term_array()
                .unwrap();
        let parts = output.as_parts();

        for (i, (literal, _, expected)) in cases.iter().enumerate() {
            match expected {
                Some(iri) => {
                    // An `xsd:anyURI` literal, not an IRI.
                    assert_eq!(
                        PlainTermType::try_from(parts.term_type.value(i)),
                        Ok(PlainTermType::Literal),
                        "{literal}"
                    );
                    assert_eq!(parts.value.value(i), *iri, "{literal}");
                    assert_eq!(
                        parts.data_type.value(i),
                        xsd::ANY_URI.as_str(),
                        "{literal}"
                    );
                }
                None => assert!(parts.struct_array.is_null(i), "{literal}"),
            }
        }
    }
}
