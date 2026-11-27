use datafusion::arrow::array::ArrayRef;
use datafusion::logical_expr::{Expr, ScalarUDF, col};
use datafusion::prelude::DataFrame;
use rdf_fusion_encoding::RdfFusionEncodings;
use rdf_fusion_encoding::plain_term::PLAIN_TERM_ENCODING;
use rdf_fusion_encoding::string::STRING_ENCODING;
use rdf_fusion_encoding::typed_family::TypedFamilyEncoding;
use std::sync::Arc;

/// Creates a default instance of [`RdfFusionEncodings`] used in tests.
pub(crate) fn create_default_encodings() -> RdfFusionEncodings {
    RdfFusionEncodings::new(
        Arc::clone(&PLAIN_TERM_ENCODING),
        Arc::new(TypedFamilyEncoding::default()),
        None,
        Arc::clone(&STRING_ENCODING),
    )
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
