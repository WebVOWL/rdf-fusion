use crate::scalar::error::SparqlUDFCreationError;
use crate::scalar::extension_helpers::modular::{ModularScalarUDF, ModularUDFTrait};
use crate::scalar::geo::non_topological::get_downcast_to_geo_family_arr;
use crate::scalar::geo::non_topological::non_topological::NonTopological;
use std::fmt::{Display, Formatter};

use datafusion::logical_expr::ScalarUDF;
use geoarrow::array::GeoArrowArray;
use rdf_fusion_common::AResult;
use rdf_fusion_encoding::RdfFusionEncodings;
use rdf_fusion_encoding::typed_family::{
    DowncastTypedFamilyArray, GeometryFamilyArray, IriFamilyArray,
};
use rdf_fusion_encoding::typed_family::{TypedFamilyArray, TypedFamilyEncodingRef};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct GetSrid {}

impl Display for GetSrid {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(&NonTopological::GetSRID.to_string())
    }
}

impl ModularUDFTrait for GetSrid {
    const ARITY: usize = 1;
    type DowncastArgs = GeometryFamilyArray;
    type Args<'a> = Option<&'a str>;
    type Return = Option<String>;

    fn get_closure(&self) -> impl Fn(Self::Args<'_>) -> Self::Return + '_ {
        |x| x.map(|x| x.to_string())
    }

    fn results_to_tf(
        results: Vec<Self::Return>,
        tf_encoding: &TypedFamilyEncodingRef,
    ) -> AResult<TypedFamilyArray> {
        tf_encoding.create_array_from_family(IriFamilyArray::new(results.into()))
    }

    fn get_downcast_args(
        downcasts: Vec<DowncastTypedFamilyArray>,
    ) -> Option<Self::DowncastArgs> {
        get_downcast_to_geo_family_arr(downcasts)
    }

    fn make_args(downcast_args: &Self::DowncastArgs) -> Option<Vec<Self::Args<'_>>> {
        Some(
            (0..downcast_args.geometries().len())
                .map(|i| {
                    if downcast_args.is_valid(i) {
                        Some(downcast_args.crs(i))
                    } else {
                        None
                    }
                })
                .collect(),
        )
    }
}

pub fn get_srid_udf(
    encodings: RdfFusionEncodings,
) -> Result<ScalarUDF, SparqlUDFCreationError> {
    Ok(ScalarUDF::new_from_impl(ModularScalarUDF::new(
        encodings,
        GetSrid {},
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::{create_default_encodings, evaluate_function_for_test};
    use datafusion::arrow::array::{Array, StringArray};
    use rdf_fusion_encoding::{
        EncodingArray,
        plain_term::PlainTermArray,
        typed_family::{CRS84, GEO_WKT_LITERAL, TypedFamilyArray},
    };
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
        assert_eq!(udf.name(), GetSrid {}.to_string());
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
        assert_eq!(parts.value.value(1), EPSG_25832);
        assert!(parts.struct_array.is_null(2));
        assert!(parts.struct_array.is_null(3));
    }
}
