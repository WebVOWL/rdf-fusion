use crate::scalar::error::SparqlUDFCreationError;
use crate::scalar::extension_helpers::modular::{ModularScalarUDF, ModularUDFTrait};
use crate::scalar::geo::non_topological::non_topological::NonTopological;
use crate::scalar::geo::non_topological::results_to_geo_family_arr;
use crate::scalar::geo::projections::transform_crs;
use datafusion::arrow::array::{Array, StringArray};

use datafusion::logical_expr::ScalarUDF;
use geo::Geometry;
use geo_traits::to_geo::ToGeoGeometry;
use geoarrow::array::GeoArrowArrayAccessor;
use rdf_fusion_common::{AResult, DFResult};
use rdf_fusion_encoding::RdfFusionEncodings;
use rdf_fusion_encoding::typed_family::{
    DowncastTypedFamilyArray, FamilyArray, GeometryFamily, GeometryFamilyArray,
    TypedFamily, TypedFamilyArray, TypedFamilyEncodingRef,
};
use std::fmt::{Debug, Display, Formatter};

use std::sync::Arc;

/*
pub fn transform_udf(
    encodings: RdfFusionEncodings,
) -> Result<ScalarUDF, SparqlUDFCreationError> {
    Ok(ScalarUDF::new_from_impl(TransformSparqlUDF::new(encodings)))
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct TransformSparqlUDF {
    encodings: RdfFusionEncodings,
    signature: Signature,
}

impl Debug for TransformSparqlUDF {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TransformSparqlUDF")
            .field("encodings", &self.encodings)
            .finish()
    }
}

impl TransformSparqlUDF {
    fn new(encodings: RdfFusionEncodings) -> Self {
        let type_signature = SparqlUDFTypeSignatureBuilder::new()
            .with_supported_encoding(encodings.typed_family().as_ref())
            .with_binary_arity()
            .build();
        Self {
            encodings,
            signature: Signature::new(type_signature, Volatility::Immutable),
        }
    }
}

fn transform_rows<'a>(
    geometries: &GeometryFamilyArray,
    target: impl Fn(usize) -> Option<&'a str>,
) -> AResult<GeometryFamilyArray> {
    let len = geometries.inner_ref().len();
    let mut crs_cache = CrsCache::default();
    let mut crs = StringBuilder::with_capacity(len, 0);
    let mut valid = Vec::with_capacity(len);

    for i in 0..len {
        let target_crs = target(i)
            .filter(|_| geometries.is_valid(i))
            .filter(|iri| crs_cache.get(iri).is_some());
        crs.append_option(target_crs.filter(|iri| *iri != CRS84));
        valid.push(target_crs.is_some());
    }

    GeometryFamilyArray::try_new(
        geometries.geometries().clone(),
        crs.finish(),
        NullBuffer::from(BooleanBuffer::from(valid)),
    )
}

impl ScalarUDFImpl for TransformSparqlUDF {
    fn name(&self) -> &str {
        GEOF_TRANSFORM
    }

    fn signature(&self) -> &Signature {
        &self.signature
    }

    fn return_type(&self, arg_types: &[DataType]) -> DFResult<DataType> {
        match detect_encoding_from_types(&self.encodings, arg_types)? {
            Some(EncodingName::TypedFamily) => {
                Ok(self.encodings.typed_family().data_type().clone())
            }
            _ => exec_err!("geof:transform is only supported for TypedFamily encoding"),
        }
    }

    fn invoke_with_args(&self, args: ScalarFunctionArgs) -> DFResult<ColumnarValue> {
        let args = ScalarSparqlFunctionArgs::try_from_args(&args, &self.encodings)?;

        let result = match args.downcast_arrays() {
            Some(DowncastEncodingArgs::TypedFamily(tf_args)) => {
                let tf_encoding = self.encodings.typed_family();
                tf_args
                    .map_children_tf_binary(
                        |geometry: TypedFamilyChild, target: TypedFamilyChild| {
                            let geometries = match geometry.as_downcast_array() {
                                DowncastTypedFamilyArray::Extension(id, array)
                                    if id == GeometryFamily::FAMILY_ID =>
                                {
                                    GeometryFamilyArray::from_array_unchecked(array)
                                }
                                _ => {
                                    return tf_encoding
                                        .create_null_array(geometry.to_array().len());
                                }
                            };

                            let transformed = match target.as_downcast_array() {
                                DowncastTypedFamilyArray::Iri(iris) => {
                                    let iris = iris.inner();
                                    transform_rows(&geometries, |i| {
                                        iris.is_valid(i).then(|| iris.value(i))
                                    })?
                                }
                                DowncastTypedFamilyArray::Unknown(literals) => {
                                    let (values, datatypes) =
                                        (literals.values(), literals.data_types());
                                    transform_rows(&geometries, |i| {
                                        (values.is_valid(i)
                                            && datatypes.value(i) == XSD_ANY_URI)
                                            .then(|| values.value(i))
                                    })?
                                }
                                _ => {
                                    return tf_encoding
                                        .create_null_array(geometry.to_array().len());
                                }
                            };
                            tf_encoding.create_array_from_family(transformed)
                        },
                    )?
                    .into_array_ref()
            }
            _ => exec_err!("geof:transform is only supported for TypedFamily encoding")?,
        };
        Ok(ColumnarValue::Array(result))
    }
}
*/
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Transform {}

impl Display for Transform {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(&NonTopological::Transform.to_string())
    }
}

impl ModularUDFTrait for Transform {
    const ARITY: usize = 2;
    type DowncastArgs = (GeometryFamilyArray, StringArray);
    type Args<'a> = Option<(Geometry, &'a str, &'a str)>;
    type Return = Option<DFResult<Geometry>>;

    fn get_closure(&self) -> impl Fn(Self::Args<'_>) -> Self::Return + '_ {
        |args| args.map(|(g, crs_from, crs_to)| transform_crs(g, crs_from, crs_to))
    }

    fn results_to_tf(
        results: Vec<Self::Return>,
        tf_encoding: &TypedFamilyEncodingRef,
    ) -> AResult<TypedFamilyArray> {
        // According to the specification, geof:transform must raise an error if a transformation is not (mathematically) possible
        results_to_geo_family_arr(
            results
                .into_iter()
                .map(|opt_res| opt_res.transpose())
                .collect::<DFResult<_>>()?,
            tf_encoding,
        )
    }

    fn get_downcast_args(
        downcasts: Vec<DowncastTypedFamilyArray>,
    ) -> Option<Self::DowncastArgs> {
        match (&downcasts[0], &downcasts[1]) {
            (
                DowncastTypedFamilyArray::Extension(GeometryFamily::FAMILY_ID, lhs_array),
                DowncastTypedFamilyArray::Iri(iris),
            ) => Some((
                GeometryFamilyArray::from_array_unchecked(Arc::clone(lhs_array)),
                iris.inner().clone(),
            )),
            _ => None,
        }
    }

    fn make_args(
        downcast_args: &Self::DowncastArgs,
    ) -> impl Iterator<Item = Self::Args<'_>> {
        let (geo_family, iris) = downcast_args;
        let geos = geo_family.geometries();
        (0..iris.len()).map(|i| {
            if geo_family.is_valid(i) && iris.is_valid(i) {
                geos.value(i)
                    .ok()
                    .and_then(|g| g.try_to_geometry())
                    .map(|g| (g, geo_family.crs(i), iris.value(i)))
            } else {
                None
            }
        })
    }
}

pub fn transform_udf(
    encodings: RdfFusionEncodings,
) -> Result<ScalarUDF, SparqlUDFCreationError> {
    Ok(ScalarUDF::new_from_impl(ModularScalarUDF::new(
        encodings,
        Transform {},
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::{
        create_default_encodings, evaluate_binary_function_for_test,
    };
    use datafusion::arrow::array::{ArrayRef, StringArray};
    use rdf_fusion_encoding::EncodingArray;
    use rdf_fusion_encoding::plain_term::PlainTermArray;
    use rdf_fusion_encoding::typed_family::{
        CRS84, GEO_WKT_LITERAL, TypedFamilyArray, TypedFamilyEncodingRef,
    };
    use std::sync::Arc;

    pub const GEOF_TRANSFORM: &str =
        "http://www.opengis.net/def/function/geosparql/transform";
    const XSD_ANY_URI: &str = "http://www.w3.org/2001/XMLSchema#anyURI";
    const EPSG_4326: &str = "http://www.opengis.net/def/crs/EPSG/0/4326";
    const EPSG_25832: &str = "http://www.opengis.net/def/crs/EPSG/0/25832";

    fn literals(encoding: &TypedFamilyEncodingRef, values: &[(&str, &str)]) -> ArrayRef {
        let input = PlainTermArray::try_new_literals(
            StringArray::from(values.iter().map(|(v, _)| *v).collect::<Vec<_>>()),
            StringArray::from(values.iter().map(|(_, d)| *d).collect::<Vec<_>>()),
            StringArray::new_null(values.len()),
            None,
        )
        .unwrap();
        encoding
            .cast_from_plain_term_array(&input)
            .unwrap()
            .into_array_ref()
    }

    fn parse_point(lexical: &str) -> (Option<&str>, f64, f64) {
        let (crs, wkt) = match lexical.strip_prefix('<') {
            Some(rest) => {
                let (crs, wkt) = rest.split_once('>').unwrap();
                (Some(crs), wkt)
            }
            None => (None, lexical),
        };
        let coords = wkt
            .trim()
            .trim_start_matches("POINT")
            .trim()
            .trim_start_matches('(')
            .trim_end_matches(')');
        let mut coords = coords.split_whitespace().map(|c| c.parse::<f64>().unwrap());
        (crs, coords.next().unwrap(), coords.next().unwrap())
    }

    #[tokio::test]
    async fn test_transform() {
        let encodings = create_default_encodings();
        let tf_encoding = Arc::clone(encodings.typed_family());

        let geometries = literals(
            &tf_encoding,
            &[
                ("POINT (12.57 55.68)", GEO_WKT_LITERAL),
                ("POINT (9 0)", GEO_WKT_LITERAL),
                (&format!("<{EPSG_25832}> POINT (500000 0)"), GEO_WKT_LITERAL),
                ("POINT (9 0)", GEO_WKT_LITERAL),
                ("POINT (9 0)", GEO_WKT_LITERAL),
            ],
        );
        let targets = literals(
            &tf_encoding,
            &[
                (EPSG_4326, XSD_ANY_URI),
                (EPSG_25832, XSD_ANY_URI),
                (CRS84, XSD_ANY_URI),
                ("http://example.com/unknown-crs", XSD_ANY_URI),
                ("5", "http://www.w3.org/2001/XMLSchema#integer"),
            ],
        );

        let udf = transform_udf(encodings).unwrap();
        assert_eq!(udf.name(), GEOF_TRANSFORM);
        let batches =
            evaluate_binary_function_for_test(geometries, targets, Arc::new(udf))
                .collect()
                .await
                .unwrap();
        let output =
            TypedFamilyArray::try_new(tf_encoding, Arc::clone(batches[0].column(2)))
                .unwrap()
                .as_plain_term_array()
                .unwrap();
        let parts = output.as_parts();

        let close = |a: f64, b: f64, tolerance: f64| (a - b).abs() < tolerance;

        assert_eq!(parts.data_type.value(0), GEO_WKT_LITERAL);
        let (crs, x, y) = parse_point(parts.value.value(0));
        assert_eq!(crs, Some(EPSG_4326));
        assert!(close(x, 55.68, 1e-9) && close(y, 12.57, 1e-9), "{x} {y}");

        let (crs, x, y) = parse_point(parts.value.value(1));
        assert_eq!(crs, Some(EPSG_25832));
        assert!(close(x, 500_000.0, 1e-3) && close(y, 0.0, 1e-3), "{x} {y}");

        let (crs, x, y) = parse_point(parts.value.value(2));
        assert_eq!(crs, None);
        assert!(close(x, 9.0, 1e-9) && close(y, 0.0, 1e-9), "{x} {y}");

        assert!(parts.struct_array.is_null(3));
        assert!(parts.struct_array.is_null(4));
    }
}
