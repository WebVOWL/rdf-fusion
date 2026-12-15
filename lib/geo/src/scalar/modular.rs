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
use rdf_fusion_functions::scalar::{
    ScalarSparqlFunctionArgs, SparqlUDFArity, SparqlUDFTypeSignatureBuilder,
};
use std::fmt::{Debug, Display, Formatter};
use std::hash::Hash;
use std::num::NonZeroUsize;

/// Defines a function that produces a [ModularScalarUDF] from a given `op`.
///
/// A [ModularScalarUDF] is a function that expects `n` arguments and returns `m` values.
///
/// The produced function is called in a SPARQL query by using the [Display] string of the `op`.
///
/// # Arguments:
///
/// - fn_name: The name of the function to define.
/// - op: An object implementing the [ModularUDFImpl] trait.
///
/// # Examples
/// Given an op `WithinOp` that implements [ModularUDFImpl] (here through
/// [GeoRelationOp](crate::GeoRelationOp), which implements it for DE-9IM relations),
/// ```
/// # use rdf_fusion_geo::GeoRelationOp;
/// # use std::fmt::{Display, Formatter};
/// # #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
/// # struct WithinOp;
/// # impl Display for WithinOp {
/// #     fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
/// #         f.write_str("http://example.org/within")
/// #     }
/// # }
/// # impl GeoRelationOp for WithinOp {
/// #     fn get_specs(&self) -> &[&'static str] {
/// #         &["T*F**F***"]
/// #     }
/// # }
/// use rdf_fusion_geo::geo_modular_udf;
///
/// geo_modular_udf!(geo_within_udf, WithinOp);
/// ```
/// generates the following function:
/// ```
/// # use rdf_fusion_geo::GeoRelationOp;
/// # use rdf_fusion_geo::__private::ModularScalarUDF;
/// # use std::fmt::{Display, Formatter};
/// # #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
/// # struct WithinOp;
/// # impl Display for WithinOp {
/// #     fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
/// #         f.write_str("http://example.org/within")
/// #     }
/// # }
/// # impl GeoRelationOp for WithinOp {
/// #     fn get_specs(&self) -> &[&'static str] {
/// #         &["T*F**F***"]
/// #     }
/// # }
/// # use datafusion::logical_expr::ScalarUDF;
/// # use rdf_fusion_encoding::RdfFusionEncodings;
/// # use std::sync::Arc;
/// pub fn geo_within_udf(encodings: RdfFusionEncodings) -> Arc<ScalarUDF> {
///     let udf = ScalarUDF::new_from_impl(ModularScalarUDF::new(encodings, WithinOp));
///     Arc::new(udf)
/// }
/// ```
#[macro_export]
macro_rules! geo_modular_udf {
    ($(#[$meta:meta])* $fn_name:ident, $op:path) => {
        $(#[$meta])*
        pub fn $fn_name(
            encodings: $crate::__private::RdfFusionEncodings,
        ) -> std::sync::Arc<$crate::__private::ScalarUDF> {
            let udf = $crate::__private::ScalarUDF::new_from_impl(
                $crate::__private::ModularScalarUDF::new(encodings, $op),
            );
            std::sync::Arc::new(udf)
        }
    };
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub struct ModularScalarUDF<T: ModularUDFImpl> {
    encodings: RdfFusionEncodings,
    signature: Signature,
    name: String,
    op: T,
}

impl<T: ModularUDFImpl> Debug for ModularScalarUDF<T> {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.debug_struct(&self.op.to_string())
            .field("encodings", &self.encodings)
            .finish()
    }
}

impl<T: ModularUDFImpl> ModularScalarUDF<T> {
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

impl<T: ModularUDFImpl> ScalarUDFImpl for ModularScalarUDF<T> {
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

/// TODO
///
/// # Example
/// Suppose we want to make a function which relates two geometries by a [DE-9IM](https://en.wikipedia.org/wiki/DE-9IM) string.
///
/// The function should be callable in a query as:
/// ```sparql
///     PREFIX ex: <http://example.org/>
///     ex:relate(?geo1, ?geo1, "T*****FF*")
/// ```
///
/// This function can be implemented using [ModularUDFImpl] as follows:
/// ```
/// use datafusion::common::exec_err;
/// use geo::{Geometry, Relate};
/// use geo_traits::to_geo::ToGeoGeometry;
/// use geoarrow::array::GeoArrowArrayAccessor;
/// use itertools::izip;
/// use rdf_fusion_common::{AResult, DFResult};
/// use rdf_fusion_encoding::typed_family::{
///     BooleanFamilyArray, DowncastTypedFamilyArray, FamilyArray, StringFamilyArray,
///     TypedFamily, TypedFamilyArray, TypedFamilyEncodingRef,
/// };
/// use rdf_fusion_geo::util::modular_helpers::transpose_results;
/// use rdf_fusion_geo::util::projections::to_wm;
/// use rdf_fusion_geo::{GeometryFamily, GeometryFamilyArray, ModularUDFImpl, geo_modular_udf};
/// use std::fmt::{Display, Formatter};
/// use std::sync::Arc;
///
/// #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
/// struct RelateOp;
///
/// impl Display for RelateOp {
///     fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
///         // How to call your function in a query.
///         f.write_str("http://example.org/relate")
///     }
/// }
///
/// impl ModularUDFImpl for RelateOp {
///     const ARITY: usize = 3;
///     type DowncastArgs = (GeometryFamilyArray, GeometryFamilyArray, StringFamilyArray);
///     type Args<'a> = Option<DFResult<(Geometry, Geometry, &'a str)>>;
///     type Return<'b> = Option<DFResult<bool>>;
///
///     fn get_closure<'c>(&self) -> impl Fn(Self::Args<'c>) -> Self::Return<'c> {
///         |args| {
///             args.map(|res| {
///                 res.and_then(|(lhs, rhs, spec)| {
///                     lhs.relate(&rhs)
///                         .matches(spec)
///                         .or_else(|err| exec_err!("Invalid input: {err}")?)
///                 })
///             })
///         }
///     }
///
///     fn get_downcast_args(
///         downcasts: Vec<DowncastTypedFamilyArray>,
///     ) -> Option<Self::DowncastArgs> {
///         match (&downcasts[0], &downcasts[1], &downcasts[2]) {
///             (
///                 DowncastTypedFamilyArray::Extension(GeometryFamily::FAMILY_ID, lhs_array),
///                 DowncastTypedFamilyArray::Extension(GeometryFamily::FAMILY_ID, rhs_array),
///                 DowncastTypedFamilyArray::String(spec_array),
///             ) => Some((
///                 GeometryFamilyArray::from_array_unchecked(Arc::clone(lhs_array)),
///                 GeometryFamilyArray::from_array_unchecked(Arc::clone(rhs_array)),
///                 spec_array.clone(),
///             )),
///             _ => None,
///         }
///     }
///
///     fn make_args(
///         downcast_args: &Self::DowncastArgs,
///     ) -> impl Iterator<Item = Self::Args<'_>> {
///         let (lhs, rhs, spec_array) = downcast_args;
///         izip!(
///             lhs.geometries().iter(),
///             lhs.crs_iter(),
///             rhs.geometries().iter(),
///             rhs.crs_iter(),
///             spec_array.value_array().iter()
///         )
///         .map(|t| match t {
///             (Some(Ok(a)), crs_a, Some(Ok(b)), crs_b, Some(spec)) => {
///                 a.try_to_geometry().and_then(|a| {
///                     b.try_to_geometry()
///                         .map(|b| Ok((to_wm(a, crs_a)?, to_wm(b, crs_b)?, spec)))
///                 })
///             }
///             _ => None,
///         })
///     }
///
///     fn results_to_tf<'d>(
///         results: impl Iterator<Item = Self::Return<'d>>,
///         tf_encoding: &TypedFamilyEncodingRef,
///     ) -> AResult<TypedFamilyArray> {
///         tf_encoding.create_array_from_family(BooleanFamilyArray::new(transpose_results(
///             results,
///         )?))
///     }
/// }
///
/// // This macro generates the function `geo_relate_udf` which produces the actual ScalarUDF.
/// // See the [examples folder](examples/examples/custom_geo_function.rs) for how to register your function with RDF Fusion.
/// geo_modular_udf!(geo_relate_udf, RelateOp);
/// ```
pub trait ModularUDFImpl:
    Debug + Display + Clone + PartialEq + Eq + Hash + Send + Sync + 'static
{
    /// The number of arguments this function expects.
    const ARITY: usize;
    /// The type produced when downcasting input arguments to one or more [DowncastTypedFamilyArray].
    ///
    /// This type must correspond to the [`ModularUDFImpl::ARITY`] and type of each argument.
    type DowncastArgs;
    /// The type of each argument when calling the function.
    type Args<'a>;
    /// The type returned by the function when called.
    type Return<'b>;

    /// Return the operation that represents the query function.
    fn get_closure<'c>(&self) -> impl Fn(Self::Args<'c>) -> Self::Return<'c>;

    /// Turns one or more [downcasts](DowncastTypedFamilyArray) of
    /// [TypedFamilyChild] into [DowncastArgs](Self::DowncastArgs).
    /// This step is intended to ensure ownership over a number of concrete
    /// typed family arrays such as [NumericFamilyArray](rdf_fusion_encoding::typed_family::NumericFamilyArray)
    /// which can then be further processed in [Self::make_args].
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
    fn results_to_tf<'d>(
        results: impl Iterator<Item = Self::Return<'d>>,
        tf_encoding: &TypedFamilyEncodingRef,
    ) -> AResult<TypedFamilyArray>;

    /// Returns [TypedFamilyArray] of the given length containing default values for the query function.
    ///
    /// Operations that return a boolean value could override this to return a
    /// [BooleanFamilyArray](rdf_fusion_encoding::typed_family::NullFamilyArray) of false-values.
    ///
    /// Default implementation returns a [NullFamilyArray](rdf_fusion_encoding::typed_family::NullFamilyArray).
    fn make_defaults(
        len: usize,
        tf_encoding: &TypedFamilyEncodingRef,
    ) -> AResult<TypedFamilyArray> {
        tf_encoding.create_null_array(len)
    }

    /// Applies the operation returned by [self.get_closure()](Self::get_closure) to
    /// the given arguments and returns the results as a [ColumnarValue::Array].
    ///
    /// Intended to reduce boilerplace code in [invoke_with_args](datafusion::logical_expr::ScalarUDFImpl::invoke_with_args).
    fn apply(
        &self,
        tf_args: &TypedFamilyArgs,
        tf_encoding: &TypedFamilyEncodingRef,
    ) -> DFResult<ColumnarValue> {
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
                    .map(|fs| {
                        let closure = self.get_closure();
                        Self::results_to_tf(
                            Self::make_args(fs).map(&closure),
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
    /// By default, returns an [immutable](Volatility::Immutable), type signature with
    /// support for [Self::ARITY] arguments encoded as [typed values](SparqlUDFTypeSignatureBuilder::with_supported_encoding).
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
