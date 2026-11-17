use datafusion::arrow::datatypes::DataType;
use datafusion::common::exec_err;
use datafusion::logical_expr::{
    ColumnarValue, ScalarFunctionArgs, ScalarUDFImpl, Signature, Volatility,
};
use rdf_fusion_common::{AResult, DFResult};
use rdf_fusion_encoding::typed_family::{
    DowncastTypedFamilyArray, TypedFamilyArgs, TypedFamilyArray, TypedFamilyChild,
    TypedFamilyEncodingRef,
};
use rdf_fusion_encoding::{
    DowncastEncodingArgs, EncodingArray, EncodingName, RdfFusionEncodings, TermEncoding,
    detect_encoding_from_types,
};
use std::fmt::{Debug, Display, Formatter};
use std::hash::Hash;
use std::num::NonZeroUsize;

use crate::scalar::{
    ScalarSparqlFunctionArgs, SparqlUDFArity, SparqlUDFTypeSignatureBuilder,
};

#[derive(Clone, PartialEq, Eq, Hash)]
pub struct ModularScalarUDF<T: ModularUDFTrait> {
    encodings: RdfFusionEncodings,
    signature: Signature,
    name: String,
    op: T,
}

impl<T: ModularUDFTrait> Debug for ModularScalarUDF<T> {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.debug_struct(&self.op.to_string())
            .field("encodings", &self.encodings)
            .finish()
    }
}

impl<T: ModularUDFTrait> ModularScalarUDF<T> {
    pub fn new(encodings: RdfFusionEncodings, op: T) -> Self {
        let signature = T::signature(&encodings);
        Self {
            encodings,
            signature,
            name: op.to_string(),
            op,
        }
    }
}

impl<T: ModularUDFTrait> ScalarUDFImpl for ModularScalarUDF<T> {
    fn name(&self) -> &str {
        &self.name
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
        let tf_encoding = self.encodings.typed_family();

        match args.downcast_arrays() {
            Some(DowncastEncodingArgs::TypedFamily(tf_args)) => {
                self.op.apply(tf_args, tf_encoding)
            }
            _ => exec_err!("{} was called with an unsupported encoding", self.name())?,
        }
    }
}

pub trait ModularUDFTrait:
    Debug + Display + Clone + PartialEq + Eq + Hash + Send + Sync + 'static
{
    const ARITY: usize;
    type DowncastArgs;
    type Args<'a>;
    type Return;

    /// Return the operation that represents the query function.
    fn get_closure(&self) -> impl Fn(Self::Args<'_>) -> Self::Return + '_;

    /// Turns one or more [downcasts](DowncastTypedFamilyArray) of [TypedFamilyChild](rdf_fusion_encoding::typed_family::TypedFamilyChild) into [DowncastArgs](Self::DowncastArgs).
    /// This step is intended to ensure ownership over a number of concrete typed family arrays such as [NumericFamilyArray](rdf_fusion_encoding::typed_family::NumericFamilyArray) which can then be further processed in [Self::make_args].
    ///
    /// Returns None if valid inputs cannot be formed, for example because of invalid argument types.
    fn get_downcast_args(
        downcasts: Vec<DowncastTypedFamilyArray>,
    ) -> Option<Self::DowncastArgs>;

    /// Turns the given [DowncastArgs](Self::DowncastArgs) into an [Iterator] of valid inputs for the closure.
    fn make_args(
        downcast_args: &Self::DowncastArgs,
    ) -> impl Iterator<Item = Self::Args<'_>>;

    /// Given an iterator of results from the closure, create a TypedFamilyArray to hold them.
    fn results_to_tf(
        results: Vec<Self::Return>,
        tf_encoding: &TypedFamilyEncodingRef,
    ) -> AResult<TypedFamilyArray>;

    /// Returns [TypedFamilyArray] of the given length containing default values for the query function.
    ///
    /// Operations that return a boolean value could override this to return a [BooleanFamilyArray](rdf_fusion_encoding::typed_family::NullFamilyArray) of false-values.
    ///
    /// Default implementation returns a [NullFamilyArray](rdf_fusion_encoding::typed_family::NullFamilyArray).
    fn make_defaults(
        len: usize,
        tf_encoding: &TypedFamilyEncodingRef,
    ) -> AResult<TypedFamilyArray> {
        tf_encoding.create_null_array(len)
    }

    /// Applies the operation returned by [self.get_closure()](Self::get_closure) to the given arguments and returns the results as a [ColumnarValue::Array].
    ///
    /// Intended to reduce boilerplace code in [invoke_with_args](datafusion::logical_expr::ScalarUDFImpl::invoke_with_args).
    fn apply(
        &self,
        tf_args: &TypedFamilyArgs,
        tf_encoding: &TypedFamilyEncodingRef,
    ) -> DFResult<ColumnarValue> {
        let closure = self.get_closure();
        let result = tf_args
            .map_children_tf(|tf_children| {
                // Attempt to create valid typed families for the function
                let families = Self::get_downcast_args(
                    tf_children
                        .iter()
                        .map(|child: &TypedFamilyChild| child.as_downcast_array())
                        .collect(),
                );
                // Execute the function on all sets of inputs
                families
                    .as_ref()
                    .map(Self::make_args)
                    .map(|args| {
                        Self::results_to_tf(
                            args.into_iter().map(&closure).collect(),
                            tf_encoding,
                        )
                    })
                    // Return the results as a TypedFamilyArray or fallback to the defaults
                    .unwrap_or_else(|| {
                        Self::make_defaults(tf_children[0].to_array().len(), tf_encoding)
                    })
            })?
            .into_array_ref();
        Ok(ColumnarValue::Array(result))
    }

    /// Returns the [Signature] for the UDF handling the query function.
    ///
    /// By default, returns an [immutable](Volatility::Immutable), type signature with support for [Self::ARITY] arguments encoded as [typed values](SparqlUDFTypeSignatureBuilder::with_supported_encoding).
    ///
    /// Implementors should set [Self::ARITY] to the desired number rather than overriding this in most cases.
    fn signature(encodings: &RdfFusionEncodings) -> Signature {
        let type_signature = SparqlUDFTypeSignatureBuilder::new()
            .with_arity(SparqlUDFArity::Fixed(
                NonZeroUsize::new(Self::ARITY).unwrap(),
            ))
            .with_supported_encoding(encodings.typed_family().as_ref())
            .build();
        Signature::new(type_signature, Volatility::Immutable)
    }
}
