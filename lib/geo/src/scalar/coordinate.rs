use datafusion::arrow::array::{Array, Float64Array};
use datafusion::arrow::datatypes::DataType;
use datafusion::common::exec_err;
use datafusion::logical_expr::{
    ColumnarValue, ScalarFunctionArgs, ScalarUDF, ScalarUDFImpl, Signature, Volatility,
};
use geo_traits::{CoordTrait, GeometryTrait, GeometryType as Kind, PointTrait};
use geoarrow::array::{GeoArrowArray, GeoArrowArrayAccessor};
use rdf_fusion_common::DFResult;
use rdf_fusion_encoding::typed_family::{
    DowncastTypedFamilyArray, FamilyArray, NumericFamily, NumericFamilyArray, TypedFamily,
};
use rdf_fusion_encoding::{
    DowncastEncodingArgs, EncodingArray, EncodingName, RdfFusionEncodings, TermEncoding,
    detect_encoding_from_types,
};
use rdf_fusion_functions::scalar::error::SparqlUDFCreationError;
use rdf_fusion_functions::scalar::{
    ScalarSparqlFunctionArgs, SparqlUDFTypeSignatureBuilder,
};
use std::fmt::{Debug, Formatter};

use crate::{GeometryFamily, GeometryFamilyArray};

// TODO: Rework API in this file to make it similar to the rest of the crate.

pub const GEOF_GET_X: &str = "http://www.opengis.net/def/function/geosparql/getX";

pub const GEOF_GET_Y: &str = "http://www.opengis.net/def/function/geosparql/getY";

pub fn get_x_udf(
    encodings: RdfFusionEncodings,
) -> Result<ScalarUDF, SparqlUDFCreationError> {
    Ok(ScalarUDF::new_from_impl(CoordinateSparqlUDF::new(
        encodings,
        Axis::X,
    )))
}

pub fn get_y_udf(
    encodings: RdfFusionEncodings,
) -> Result<ScalarUDF, SparqlUDFCreationError> {
    Ok(ScalarUDF::new_from_impl(CoordinateSparqlUDF::new(
        encodings,
        Axis::Y,
    )))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Axis {
    X,
    Y,
}

impl Axis {
    fn iri(self) -> &'static str {
        match self {
            Axis::X => GEOF_GET_X,
            Axis::Y => GEOF_GET_Y,
        }
    }

    fn values(self, geometries: &GeometryFamilyArray) -> Float64Array {
        let geometries = geometries.geometries();
        (0..geometries.len())
            .map(|i| {
                let geometry = geometries.get(i).ok()??;
                let Kind::Point(point) = geometry.as_type() else {
                    return None;
                };
                let coord = point.coord()?;
                Some(match self {
                    Axis::X => coord.x(),
                    Axis::Y => coord.y(),
                })
            })
            .collect()
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct CoordinateSparqlUDF {
    encodings: RdfFusionEncodings,
    axis: Axis,
    signature: Signature,
}

impl Debug for CoordinateSparqlUDF {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CoordinateSparqlUDF")
            .field("axis", &self.axis)
            .field("encodings", &self.encodings)
            .finish()
    }
}

impl CoordinateSparqlUDF {
    fn new(encodings: RdfFusionEncodings, axis: Axis) -> Self {
        let type_signature = SparqlUDFTypeSignatureBuilder::new()
            .with_supported_encoding(encodings.typed_family().as_ref())
            .with_unary_arity()
            .build();
        Self {
            encodings,
            axis,
            signature: Signature::new(type_signature, Volatility::Immutable),
        }
    }
}

impl ScalarUDFImpl for CoordinateSparqlUDF {
    fn name(&self) -> &str {
        self.axis.iri()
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

        let result = match args.downcast_arrays() {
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
                            let coords = self.axis.values(&geometries);
                            tf_encoding.create_array_with_single_family(
                                NumericFamily::FAMILY_ID,
                                NumericFamilyArray::new_doubles(coords).into_array_ref(),
                            )
                        }
                        _ => tf_encoding.create_null_array(child.to_array().len()),
                    })?
                    .into_array_ref()
            }
            _ => exec_err!("{} is only supported for TypedFamily encoding", self.name())?,
        };
        Ok(ColumnarValue::Array(result))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::constants::GEO_WKT_LITERAL;
    use crate::test_utils::{create_default_encodings, evaluate_function_for_test};
    use datafusion::arrow::array::StringArray;
    use rdf_fusion_encoding::plain_term::PlainTermArray;
    use rdf_fusion_encoding::typed_family::TypedFamilyArray;
    use std::sync::Arc;

    const XSD_DOUBLE: &str = "http://www.w3.org/2001/XMLSchema#double";
    const XSD_INTEGER: &str = "http://www.w3.org/2001/XMLSchema#integer";

    async fn run(udf: ScalarUDF) -> PlainTermArray {
        let encodings = create_default_encodings();
        let tf_encoding = Arc::clone(encodings.typed_family());

        let input = PlainTermArray::try_new_literals(
            StringArray::from(vec![
                "POINT (10 20)",
                "POLYGON ((0 0, 10 0, 10 10, 0 0))",
                "5",
            ]),
            StringArray::from(vec![GEO_WKT_LITERAL, GEO_WKT_LITERAL, XSD_INTEGER]),
            StringArray::new_null(3),
            None,
        )
        .unwrap();
        let input = tf_encoding
            .cast_from_plain_term_array(&input)
            .unwrap()
            .into_array_ref();

        let batches = evaluate_function_for_test(input, Arc::new(udf))
            .collect()
            .await
            .unwrap();
        TypedFamilyArray::try_new(tf_encoding, Arc::clone(batches[0].column(1)))
            .unwrap()
            .as_plain_term_array()
            .unwrap()
    }

    fn assert_coordinate(output: &PlainTermArray, expected: f64) {
        let parts = output.as_parts();
        assert_eq!(parts.data_type.value(0), XSD_DOUBLE);
        assert_eq!(parts.value.value(0).parse::<f64>().unwrap(), expected);

        assert!(parts.struct_array.is_null(1));
        assert!(parts.struct_array.is_null(2));
    }

    #[tokio::test]
    async fn test_get_x() {
        let udf = get_x_udf(create_default_encodings()).unwrap();
        assert_eq!(udf.name(), GEOF_GET_X);
        assert_coordinate(&run(udf).await, 10.0);
    }

    #[tokio::test]
    async fn test_get_y() {
        let udf = get_y_udf(create_default_encodings()).unwrap();
        assert_eq!(udf.name(), GEOF_GET_Y);
        assert_coordinate(&run(udf).await, 20.0);
    }
}
