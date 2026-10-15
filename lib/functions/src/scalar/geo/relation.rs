use crate::scalar::args::ScalarSparqlFunctionArgs;
use crate::scalar::error::SparqlUDFCreationError;
use crate::scalar::signature::SparqlUDFTypeSignatureBuilder;
use datafusion::arrow::array::{Array, BooleanArray};
use datafusion::arrow::datatypes::DataType;
use datafusion::common::exec_err;
use datafusion::logical_expr::{
    ColumnarValue, ScalarFunctionArgs, ScalarUDF, ScalarUDFImpl, Signature, Volatility,
};
use geo::{Geometry, Relate};
use geo_traits::to_geo::ToGeoGeometry;
use geoarrow_array::{GeoArrowArray, GeoArrowArrayAccessor};
use rdf_fusion_common::DFResult;
use rdf_fusion_encoding::typed_family::{
    BooleanFamilyArray, DowncastTypedFamilyArray, FamilyArray, GeometryFamily, GeometryFamilyArray,
    TypedFamily, TypedFamilyChild,
};
use rdf_fusion_encoding::{
    DowncastEncodingArgs, EncodingArray, EncodingName, RdfFusionEncodings, TermEncoding,
    detect_encoding_from_types,
};
use std::fmt::{Debug, Formatter};

pub const GEOF_SF_WITHIN: &str = "http://www.opengis.net/def/function/geosparql/sfWithin";


pub fn sf_within_udf(
    encodings: RdfFusionEncodings,
) -> Result<ScalarUDF, SparqlUDFCreationError> {
    Ok(ScalarUDF::new_from_impl(RelationSparqlUDF::new(
        encodings,
        Relation::Within,
    )))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Relation {
    // Equals,
    // Disjoint,
    // Intersects,
    // Touches,
    // Crosses,
    Within,
    // Contains,
    // Overlaps,
}

impl Relation {
    fn iri(self) -> &'static str {
        match self {
            Relation::Within => GEOF_SF_WITHIN,
        }
    }

    fn holds(self, a: &Geometry<f64>, b: &Geometry<f64>) -> bool {
        let matrix = a.relate(b);
        match self {
            Relation::Within => matrix.is_within(),
        }
    }

    fn evaluate(
        self,
        lhs: &GeometryFamilyArray,
        rhs: &GeometryFamilyArray,
    ) -> BooleanArray {
        let (lhs, rhs) = (lhs.geometries(), rhs.geometries());
        (0..lhs.len())
            .map(|i| {
                let a = lhs.get(i).ok()??.try_to_geometry()?;
                let b = rhs.get(i).ok()??.try_to_geometry()?;
                Some(self.holds(&a, &b))
            })
            .collect()
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct RelationSparqlUDF {
    encodings: RdfFusionEncodings,
    relation: Relation,
    signature: Signature,
}

impl Debug for RelationSparqlUDF {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RelationSparqlUDF")
            .field("relation", &self.relation)
            .field("encodings", &self.encodings)
            .finish()
    }
}

impl RelationSparqlUDF {
    fn new(encodings: RdfFusionEncodings, relation: Relation) -> Self {
        let type_signature = SparqlUDFTypeSignatureBuilder::new()
            .with_supported_encoding(encodings.typed_family().as_ref())
            .with_binary_arity()
            .build();
        Self {
            encodings,
            relation,
            signature: Signature::new(type_signature, Volatility::Immutable),
        }
    }
}

impl ScalarUDFImpl for RelationSparqlUDF {
    fn name(&self) -> &str {
        self.relation.iri()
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
                    .map_children_tf_binary(
                        |lhs: TypedFamilyChild, rhs: TypedFamilyChild| match (
                            lhs.as_downcast_array(),
                            rhs.as_downcast_array(),
                        ) {
                            (
                                DowncastTypedFamilyArray::Extension(lhs_id, lhs_array),
                                DowncastTypedFamilyArray::Extension(rhs_id, rhs_array),
                            ) if lhs_id == GeometryFamily::FAMILY_ID
                                && rhs_id == GeometryFamily::FAMILY_ID =>
                            {
                                let lhs = GeometryFamilyArray::from_array_unchecked(lhs_array);
                                let rhs = GeometryFamilyArray::from_array_unchecked(rhs_array);
                                tf_encoding.create_array_from_family(
                                    BooleanFamilyArray::new(
                                        self.relation.evaluate(&lhs, &rhs),
                                    ),
                                )
                            }
                            _ => tf_encoding.create_null_array(lhs.to_array().len()),
                        },
                    )?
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
    use crate::test_utils::{
        create_default_encodings, evaluate_binary_function_for_test,
    };
    use datafusion::arrow::array::{ArrayRef, StringArray};
    use rdf_fusion_encoding::plain_term::PlainTermArray;
    use rdf_fusion_encoding::typed_family::{
        GEO_WKT_LITERAL, TypedFamilyArray, TypedFamilyEncodingRef,
    };
    use std::sync::Arc;

    const XSD_BOOLEAN: &str = "http://www.w3.org/2001/XMLSchema#boolean";
    const XSD_INTEGER: &str = "http://www.w3.org/2001/XMLSchema#integer";
    const PARK: &str = "POLYGON ((0 0, 10 0, 10 10, 0 0))";

    fn literals(encoding: &TypedFamilyEncodingRef, values: &[(&str, &str)]) -> ArrayRef {
        let input = PlainTermArray::try_new_literals(
            StringArray::from(values.iter().map(|(v,_)| *v).collect::<Vec<_>>()),
            StringArray::from(values.iter().map(|(_,d)| *d).collect::<Vec<_>>()),
            StringArray::new_null(values.len()),
            None,
        )
        .unwrap();
        encoding
            .cast_from_plain_term_array(&input)
            .unwrap()
            .into_array_ref()
    }

    #[tokio::test]
    async fn test_sf_within() {
        let encodings = create_default_encodings();
        let tf_encoding = Arc::clone(encodings.typed_family());

        let lhs = literals(
            &tf_encoding,
            &[
                ("POINT (5 2)", GEO_WKT_LITERAL),
                ("POINT (10 20)", GEO_WKT_LITERAL),
                ("POINT (5 0)", GEO_WKT_LITERAL),
                ("POINT (5 2)", GEO_WKT_LITERAL),
                ("5", XSD_INTEGER),
            ],
        );
        let rhs = literals(
            &tf_encoding,
            &[
                (PARK, GEO_WKT_LITERAL),
                (PARK, GEO_WKT_LITERAL),
                (PARK, GEO_WKT_LITERAL),
                ("garbage", GEO_WKT_LITERAL),
                (PARK, GEO_WKT_LITERAL),
            ],
        );

        let udf = sf_within_udf(encodings).unwrap();
        assert_eq!(udf.name(), GEOF_SF_WITHIN);

        let batches = evaluate_binary_function_for_test(lhs, rhs, Arc::new(udf))
            .collect()
            .await
            .unwrap();
        let output = TypedFamilyArray::try_new(tf_encoding, Arc::clone(batches[0].column(2)))
            .unwrap()
            .as_plain_term_array()
            .unwrap();
        let parts = output.as_parts();

        assert_eq!(parts.data_type.value(0), XSD_BOOLEAN);
        assert_eq!(parts.value.value(0), "true");
        assert_eq!(parts.value.value(1), "false");
        assert_eq!(parts.value.value(2), "false");
        assert!(parts.struct_array.is_null(3));
        assert!(parts.struct_array.is_null(4));
    }

}