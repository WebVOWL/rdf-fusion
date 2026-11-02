use crate::scalar::args::ScalarSparqlFunctionArgs;
use crate::scalar::error::SparqlUDFCreationError;
use crate::scalar::signature::SparqlUDFTypeSignatureBuilder;
use datafusion::arrow::array::{Array, StringArray};
use datafusion::arrow::datatypes::DataType;
use datafusion::common::exec_err;
use datafusion::logical_expr::{
    ColumnarValue, ScalarFunctionArgs, ScalarUDF, ScalarUDFImpl, Signature, Volatility,
};
use rdf_fusion_common::{AResult, DFResult};
use rdf_fusion_encoding::plain_term::PlainTermArray;
use rdf_fusion_encoding::typed_family::{
    DowncastTypedFamilyArray, FamilyArray, GeometryFamily, GeometryFamilyArray, TypedFamily,
};
use rdf_fusion_encoding::{
    DowncastEncodingArgs, EncodingArray, EncodingName, RdfFusionEncodings, TermEncoding, detect_encoding_from_types,
};
use std::fmt::{Debug, Formatter};


pub const GEOF_GET_SRID: &str = "http://www.opengis.net/def/function/geosparql/getSRID";
const XSD_ANY_URI: &str = "http://www.w3.org/2001/XMLSchema#anyURI";

pub fn get_srid_udf(
    encodings: RdfFusionEncodings,
) -> Result<ScalarUDF, SparqlUDFCreationError> {
    Ok(ScalarUDF::new_from_impl(GetSridSparqlUDF::new(encodings)))
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct GetSridSparqlUDF {
    encodings: RdfFusionEncodings,
    signature: Signature,
}

impl Debug for GetSridSparqlUDF {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GetSridSparqlUDF")
            .field("encodings", &self.encodings)
            .finish()
    }
}

impl GetSridSparqlUDF {
    fn new(encodings: RdfFusionEncodings) -> Self {
        let type_signature = SparqlUDFTypeSignatureBuilder::new()
            .with_supported_encoding(encodings.typed_family().as_ref())
            .with_unary_arity()
            .build();
        Self {
            encodings,
            signature: Signature::new(type_signature, Volatility::Immutable),
        }
    }
}

fn srid_literals(geometries: &GeometryFamilyArray) -> AResult<PlainTermArray> {
    let len = geometries.inner_ref().len();
    let values: StringArray = (0..len)
        .map(|i| geometries.is_valid(i).then(|| geometries.crs(i)))
        .collect();
    let datatypes: StringArray = (0..len)
        .map(|i| geometries.is_valid(i).then_some(XSD_ANY_URI))
        .collect();
    let nulls = values.nulls().cloned();
    PlainTermArray::try_new_literals(values, datatypes, StringArray::new_null(len), nulls)
}

impl ScalarUDFImpl for GetSridSparqlUDF {
    fn name(&self) -> &str {
        GEOF_GET_SRID
    }

    fn signature(&self) -> &Signature {
        &self.signature
    }

    fn return_type(&self, arg_types: &[DataType]) -> DFResult<DataType> {
        match detect_encoding_from_types(&self.encodings, arg_types)? {
            Some(EncodingName::TypedFamily) => {
                Ok(self.encodings.typed_family().data_type().clone())
            }
            _=> exec_err!("geof:getSRID is only supported for TypedFamily encoding"),
        }
    }

    fn invoke_with_args(&self, args: ScalarFunctionArgs) -> DFResult<ColumnarValue> {
        let args = ScalarSparqlFunctionArgs::try_from_args(&args, &self.encodings)?;

        let result = match args.downcast_arrays() {
            Some(DowncastEncodingArgs::TypedFamily(tf_args)) => {
                let tf_encoding = self.encodings.typed_family();
                tf_args.map_children_tf_unary(|child| match child.as_downcast_array() {
                    DowncastTypedFamilyArray::Extension(id, array)
                        if id == GeometryFamily::FAMILY_ID =>
                    {
                        let geometries = GeometryFamilyArray::from_array_unchecked(array);
                        tf_encoding.cast_from_plain_term_array(&srid_literals(&geometries)?)
                    }
                    _ => tf_encoding.create_null_array(child.to_array().len()),
                })?
                .into_array_ref()
            }
            _ => exec_err!("geof:getSRID is only supported for TypedFamily encoding")?,
        };
        Ok(ColumnarValue::Array(result))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::{create_default_encodings, evaluate_function_for_test};
    use rdf_fusion_encoding::typed_family::{CRS84, GEO_WKT_LITERAL, TypedFamilyArray};
    use std::sync::Arc;

    const EPSG_25832: &str = "http://www.opengis.net/def/crs/EPSG/0/25832";
    const XSD_INTEGER: &str = "http://www.w3.org/2001/XMLSchema#integer";

    #[tokio::test]
    async fn test_get_srid() {
        let encodings = create_default_encodings();
        let tf_encoding = Arc::clone(encodings.typed_family());

        let input = PlainTermArray::try_new_literals(
            StringArray::from(vec![
                "POINT (10 20)".to_owned(),
                format!("<{EPSG_25832}> POINT (724000 6176000)"),
                "garbage".to_owned(),
                "5".to_owned(),
            ]),
            StringArray::from(vec![
                GEO_WKT_LITERAL,
                GEO_WKT_LITERAL,
                GEO_WKT_LITERAL,
                XSD_INTEGER,
            ]),
            StringArray::new_null(4),
            None,
        )
        .unwrap();
        let input = tf_encoding
            .cast_from_plain_term_array(&input)
            .unwrap()
            .into_array_ref();

        let udf = get_srid_udf(encodings).unwrap();
        assert_eq!(udf.name(), GEOF_GET_SRID);
        let batches = evaluate_function_for_test(input, Arc::new(udf))
            .collect()
            .await
            .unwrap();
        let output =
            TypedFamilyArray::try_new(tf_encoding, Arc::clone(batches[0].column(1)))
                .unwrap()
                .as_plain_term_array()
                .unwrap();
        let parts = output.as_parts();

        assert_eq!(parts.value.value(0), CRS84);
        assert_eq!(parts.data_type.value(0), XSD_ANY_URI);
        assert_eq!(parts.value.value(1), EPSG_25832);
        assert_eq!(parts.data_type.value(1), XSD_ANY_URI);
        assert!(parts.struct_array.is_null(2));
        assert!(parts.struct_array.is_null(3));
    }
}