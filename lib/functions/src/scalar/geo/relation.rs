use crate::scalar::args::ScalarSparqlFunctionArgs;
use crate::scalar::extension_helpers::modular::{ModularScalarUDF, ModularUDFTrait};
use crate::scalar::geo::non_topological::transpose_results;
use crate::scalar::geo::projections::to_wm;
use crate::scalar::signature::SparqlUDFTypeSignatureBuilder;
use datafusion::arrow::array::{Array, BooleanArray};
use datafusion::arrow::datatypes::DataType;
use datafusion::common::exec_err;
use datafusion::logical_expr::{
    ColumnarValue, ScalarFunctionArgs, ScalarUDF, ScalarUDFImpl, Signature, Volatility,
};
use geo::{CoordNum, GeoFloat, Geometry, Relate};
use geo_traits::to_geo::ToGeoGeometry;
use geoarrow::array::{GeoArrowArray, GeoArrowArrayAccessor};
use itertools::izip;
use rdf_fusion_common::{AResult, DFResult};
use rdf_fusion_encoding::typed_family::{
    BooleanFamilyArray, DowncastTypedFamilyArray, FamilyArray, GeometryFamily,
    GeometryFamilyArray, StringFamilyArray, TypedFamily, TypedFamilyArray,
    TypedFamilyChild, TypedFamilyEncodingRef,
};
use rdf_fusion_encoding::{
    DowncastEncodingArgs, EncodingArray, EncodingName, RdfFusionEncodings, TermEncoding,
    detect_encoding_from_types,
};
use std::fmt::{Debug, Display, Formatter};
use std::hash::Hash;
use std::sync::Arc;

/// Defines a function that produces a [GeoSparqlRelationUDF] with the given [GeoRelationOp].
/// The function is called in a SPARQL query by using the [Display] string of the [GeoRelationOp].
///
/// # Arguments:
///
/// - fn_name: The name of the function to define.
/// - op: An object implementing the [GeoRelationOp] trait.
///
/// # Examples
/// ```
/// geo_relation_udf!(sf_within_udf, SimpleFeatures::Within);
/// ```
/// generates the following function:
/// ```
/// pub fn sf_within_udf(
///    encodings: RdfFusionEncodings,
/// ) -> Result<Arc<ScalarUDF>, SparqlUDFCreationError> {
///    let udf = ScalarUDF::new_from_impl(GeoSparqlRelationUDF::new(
///        encodings,
///        SimpleFeatures::Within,
///    ));
///     Ok(Arc::new(udf))
/// }
/// ```
#[macro_export]
macro_rules! geo_relation_udf {
    ($fn_name:ident, $op:path) => {
        pub fn $fn_name(
            encodings: $crate::scalar::geo::__private::RdfFusionEncodings,
        ) -> Result<
            std::sync::Arc<datafusion::logical_expr::ScalarUDF>,
            $crate::scalar::error::SparqlUDFCreationError,
        > {
            let udf = datafusion::logical_expr::ScalarUDF::new_from_impl(
                $crate::scalar::geo::relation::GeoSparqlRelationUDF::new(encodings, $op),
            );
            Ok(std::sync::Arc::new(udf))
        }
    };
}

/// Trait defining binary relational GeoSPARQL query operators that can be expressed
/// by a disjunction of [DE-9IM](https://en.wikipedia.org/wiki/DE-9IM) spec strings.
/// That is, the intersection matrix must satisfy at least one of the spec strings.
pub trait GeoRelationOp:
    Debug + Display + Clone + PartialEq + Eq + Hash + Send + Sync + 'static
{
    /// Default implementation for matching a specification.
    ///
    /// Implementors of this trait should usually not redefine this function.
    ///
    /// # Panics
    /// If [`GeoRelationOp::get_specs`] returns an invalid DE-9IM spec string.
    fn apply<T: CoordNum + GeoFloat>(
        &self,
        lhs: &Geometry<T>,
        rhs: &Geometry<T>,
    ) -> bool {
        let matrix = lhs.relate(rhs);
        self.get_specs().iter().any(|spec| {
            matrix.matches(spec).unwrap_or_else(|e| {
                panic!("'{spec}' is not a valid DE-9IM spec string: {e}")
            })
        })
    }

    /// Returns one or more [DE-9IM](https://en.wikipedia.org/wiki/DE-9IM) spec strings
    /// where at least one must be satisfied by the intersection matrix of two geometries
    /// for the relation to be fulfilled.
    ///
    /// # Example
    /// The Simple Features function [sfContains](http://www.opengis.net/def/function/geosparql/sfContains)
    /// returns true iff `T*****FF*` matches the intersection matrix.
    fn get_specs(&self) -> &[&'static str];
}

/// [ScalarUDFImpl] for operators satisfying the trait [GeoRelationOp], i.e. binary operators
/// on geometries that return a boolean value.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct GeoSparqlRelationUDF<GeoRelationOp> {
    encodings: RdfFusionEncodings,
    signature: Signature,
    name: String,
    op: GeoRelationOp,
}

impl<T: GeoRelationOp> Debug for GeoSparqlRelationUDF<T> {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GeoSparqlRelationUDF")
            .field("relation", &self.op)
            .field("encodings", &self.encodings)
            .finish()
    }
}

impl<T: GeoRelationOp> GeoSparqlRelationUDF<T> {
    pub fn new(encodings: RdfFusionEncodings, op: T) -> Self {
        let type_signature = SparqlUDFTypeSignatureBuilder::new()
            .with_supported_encoding(encodings.typed_family().as_ref())
            .with_binary_arity()
            .build();
        Self {
            encodings,
            signature: Signature::new(type_signature, Volatility::Immutable),
            name: op.to_string(),
            op,
        }
    }

    fn evaluate(
        &self,
        lhs: &GeometryFamilyArray,
        rhs: &GeometryFamilyArray,
    ) -> AResult<BooleanArray> {
        let (lhs, rhs) = (lhs.geometries(), rhs.geometries());
        (0..lhs.len())
            .map(|i| {
                let lhs_opt = lhs.get(i)?.and_then(|a| a.try_to_geometry());
                let rhs_opt = rhs.get(i)?.and_then(|b| b.try_to_geometry());

                let result = match (lhs_opt, rhs_opt) {
                    (Some(lhs_geo), Some(rhs_geo)) => self.op.apply(&lhs_geo, &rhs_geo),
                    _ => false,
                };
                Ok(result)
            })
            .collect()
    }
}

impl<T: GeoRelationOp> ScalarUDFImpl for GeoSparqlRelationUDF<T> {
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
                                DowncastTypedFamilyArray::Extension(
                                    GeometryFamily::FAMILY_ID,
                                    lhs_array,
                                ),
                                DowncastTypedFamilyArray::Extension(
                                    GeometryFamily::FAMILY_ID,
                                    rhs_array,
                                ),
                            ) => {
                                let lhs =
                                    GeometryFamilyArray::from_array_unchecked(lhs_array);
                                let rhs =
                                    GeometryFamilyArray::from_array_unchecked(rhs_array);
                                tf_encoding.create_array_from_family(
                                    BooleanFamilyArray::new(self.evaluate(&lhs, &rhs)?),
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

/// [ScalarUDFImpl] for the [geof:relate](http://www.opengis.net/def/function/geosparql/relate) function.
/// Essentially a version of [GeoSparqlRelationUDF] where the spec is given as a third argument.
pub fn geo_relate_udf(encodings: RdfFusionEncodings) -> DFResult<ScalarUDF> {
    Ok(ScalarUDF::new_from_impl(ModularScalarUDF::new(
        encodings.clone(),
        RelateOp {},
    )))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]

struct RelateOp {}
impl Display for RelateOp {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str("http://www.opengis.net/def/function/geosparql/relate")
    }
}
impl ModularUDFTrait for RelateOp {
    const ARITY: usize = 3;
    type DowncastArgs = (GeometryFamilyArray, GeometryFamilyArray, StringFamilyArray);
    type Args<'a> = Option<DFResult<(Geometry, Geometry, &'a str)>>;
    type Return<'b> = Option<DFResult<bool>>;

    fn get_closure<'c>(&self) -> impl Fn(Self::Args<'c>) -> Self::Return<'c> {
        |args| {
            args.map(|res| {
                res.and_then(|(lhs, rhs, spec)| {
                    lhs.relate(&rhs)
                        .matches(spec)
                        .or_else(|err| exec_err!("Invalid input: {err}")?)
                })
            })
        }
    }

    fn get_downcast_args(
        downcasts: Vec<DowncastTypedFamilyArray>,
    ) -> Option<Self::DowncastArgs> {
        match (&downcasts[0], &downcasts[1], &downcasts[2]) {
            (
                DowncastTypedFamilyArray::Extension(GeometryFamily::FAMILY_ID, lhs_array),
                DowncastTypedFamilyArray::Extension(GeometryFamily::FAMILY_ID, rhs_array),
                DowncastTypedFamilyArray::String(spec_array),
            ) => Some((
                GeometryFamilyArray::from_array_unchecked(Arc::clone(lhs_array)),
                GeometryFamilyArray::from_array_unchecked(Arc::clone(rhs_array)),
                spec_array.clone(),
            )),
            _ => None,
        }
    }

    fn make_args(
        downcast_args: &Self::DowncastArgs,
    ) -> impl Iterator<Item = Self::Args<'_>> {
        let (lhs, rhs, spec_array) = downcast_args;
        izip!(
            lhs.geometries().iter(),
            lhs.crs_array().iter(),
            rhs.geometries().iter(),
            rhs.crs_array().iter(),
            spec_array.value_array().iter()
        )
        .map(|t| match t {
            (Some(Ok(a)), Some(crs_a), Some(Ok(b)), Some(crs_b), Some(spec)) => {
                a.try_to_geometry().and_then(|a| {
                    b.try_to_geometry()
                        .map(|b| Ok((to_wm(a, crs_a)?, to_wm(b, crs_b)?, spec)))
                })
            }
            _ => None,
        })
    }

    fn results_to_tf<'d>(
        results: impl Iterator<Item = Self::Return<'d>>,
        tf_encoding: &TypedFamilyEncodingRef,
    ) -> AResult<TypedFamilyArray> {
        tf_encoding.create_array_from_family(BooleanFamilyArray::new(transpose_results(
            results,
        )?))
    }
}
