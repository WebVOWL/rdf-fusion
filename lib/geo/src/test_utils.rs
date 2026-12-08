use datafusion::arrow::array::{ArrayRef, StringArray};
use datafusion::logical_expr::{Expr, ScalarUDF, col};
use datafusion::prelude::DataFrame;
use rdf_fusion_encoding::plain_term::{PLAIN_TERM_ENCODING, PlainTermArray};
use rdf_fusion_encoding::string::STRING_ENCODING;
use rdf_fusion_encoding::typed_family::{
    TypedFamilyEncoding, TypedFamilyEncodingRef, TypedFamilyRef,
};
use rdf_fusion_encoding::{EncodingArray, RdfFusionEncodings};
use std::sync::Arc;

use crate::GeometryFamily;

/// Creates a default instance of [`RdfFusionEncodings`] used in tests. Like
/// [`RdfFusionGeoExt::with_geo`](crate::RdfFusionGeoExt::with_geo), it registers the
/// [`GeometryFamily`] before the unknown family.
pub(crate) fn create_default_encodings() -> RdfFusionEncodings {
    let mut families = TypedFamilyEncoding::default_families();
    let unknown = families
        .pop()
        .expect("The unknown family is registered last");
    families.extend([TypedFamilyRef::new::<GeometryFamily>(), unknown]);
    let typed_family = TypedFamilyEncoding::new_with_families(families)
        .expect("The geometry family claims no datatype of the default families");
    RdfFusionEncodings::new(
        Arc::clone(&PLAIN_TERM_ENCODING),
        Arc::new(typed_family),
        None,
        Arc::clone(&STRING_ENCODING),
    )
}

/// Creates an array of the given encoding with a literal for each pair of value and datatype.
pub(crate) fn literals(
    encoding: &TypedFamilyEncodingRef,
    values: &[(&str, &str)],
) -> ArrayRef {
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

/// Creates an instance of the given builtin UDF.
pub(crate) fn evaluate_function_for_test(
    test_vector: ArrayRef,
    udf: Arc<ScalarUDF>,
) -> DataFrame {
    evaluate_function_with_args_for_test(test_vector, udf, vec![col("input")])
}

/// Creates an instance of the given builtin UDF with custom arguments.
pub(crate) fn evaluate_function_with_args_for_test(
    test_vector: ArrayRef,
    udf: Arc<ScalarUDF>,
    args: Vec<Expr>,
) -> DataFrame {
    let input = DataFrame::from_columns(vec![("input", test_vector)]).unwrap();
    input.select([col("input"), udf.call(args)]).unwrap()
}

/// Creates an instance of the given builtin UDF for binary functions.
pub(crate) fn evaluate_binary_function_for_test(
    left: ArrayRef,
    right: ArrayRef,
    udf: Arc<ScalarUDF>,
) -> DataFrame {
    let input = DataFrame::from_columns(vec![("left", left), ("right", right)]).unwrap();
    input
        .select([
            col("left"),
            col("right"),
            udf.call(vec![col("left"), col("right")]),
        ])
        .unwrap()
}
