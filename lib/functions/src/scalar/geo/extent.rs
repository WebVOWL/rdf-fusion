use std::fmt::{Debug, Display, Formatter};
use std::hash::Hash;

use datafusion::arrow::array::BooleanArray;
use datafusion::arrow::datatypes::DataType;
use datafusion::common::exec_err;
use datafusion::logical_expr::{
    ColumnarValue, ScalarFunctionArgs, ScalarUDFImpl, Signature, Volatility,
};
use geo::{Extremes, Relate};
use geo_traits::to_geo::ToGeoGeometry;
use geoarrow::array::{
    CoordBuffer, CoordBufferBuilder, GeoArrowArray, GeoArrowArrayAccessor, GeometryArray,
};
use geoarrow::datatypes::Dimension;
use rdf_fusion_common::{AResult, DFResult};
use rdf_fusion_encoding::typed_family::{
    BooleanFamilyArray, DowncastTypedFamilyArray, FamilyArray, GeometryFamily,
    GeometryFamilyArray, TypedFamily, TypedFamilyChild,
};
use rdf_fusion_encoding::{
    DowncastEncodingArgs, EncodingArray, EncodingName, RdfFusionEncodings, TermEncoding,
    detect_encoding_from_types,
};

use crate::scalar::{ScalarSparqlFunctionArgs, SparqlUDFTypeSignatureBuilder};

const X: i32 = 0;
const Y: i32 = 1;
const Z: i32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Extent {
    /// Returns the spatial reference system URI of the input geometry
    GetSRID,
    MaxX,
    MaxY,
    // MaxZ,
    MinX,
    MinY,
    // MinZ,
}

impl Display for Extent {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            Self::GetSRID => "http://www.opengis.net/def/function/geosparql/getSRID",
            Self::MaxX => "http://www.opengis.net/def/function/geosparql/maxX",
            Self::MaxY => "http://www.opengis.net/def/function/geosparql/maxY",
            // Self::MaxZ => "http://www.opengis.net/def/function/geosparql/maxZ",
            Self::MinX => "http://www.opengis.net/def/function/geosparql/minX",
            Self::MinY => "http://www.opengis.net/def/function/geosparql/minY",
            // Self::MinZ => "http://www.opengis.net/def/function/geosparql/minZ",
        };
        f.write_str(name)
    }
}

/// Defines a function that produces a [GeoSparqlRelationUDF] with the given [GeoRelationOp].
///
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
/// ) -> Result<ScalarUDF, SparqlUDFCreationError> {
///    Ok(ScalarUDF::new_from_impl(GeoSparqlRelationUDF::new(
///        encodings,
///        SimpleFeatures::Within,
///    )))
/// }
/// ```
#[macro_export]
macro_rules! geo_unary_udf {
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
/// That is, the intersection matrix must satisfy at least one of the spec strings .
pub trait GeoRelationOp:
    Debug + Display + Clone + PartialEq + Eq + Hash + Send + Sync + 'static
{
    /// Default implementation for matching a specification.
    ///
    /// Implementors of this trait should usually not redefine this function.
    fn apply(&self, arg: &geo::Geometry<f64>, rhs: &geo::Geometry<f64>) -> bool {
        let matrix = arg.relate(rhs);
        self.get_specs().iter().any(|spec| {
            matrix
                .matches(spec)
                .unwrap_or_else(|_| panic!("'{spec}' is not a valid DE-9IM spec string."))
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
pub struct GeoSparqlRelationUDF<Op: GeoRelationOp> {
    encodings: RdfFusionEncodings,
    signature: Signature,
    name: String,
    op: Op,
}

impl<Op: GeoRelationOp> Debug for GeoSparqlRelationUDF<Op> {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SimpleFeaturesSparqlUDF")
            .field("relation", &self.op)
            .field("encodings", &self.encodings)
            .finish()
    }
}

impl<Op: GeoRelationOp> GeoSparqlRelationUDF<Op> {
    pub fn new(encodings: RdfFusionEncodings, op: Op) -> Self {
        let type_signature = SparqlUDFTypeSignatureBuilder::new()
            .with_supported_encoding(encodings.typed_family().as_ref())
            .with_unary_arity()
            .build();
        Self {
            encodings,
            signature: Signature::new(type_signature, Volatility::Immutable),
            name: op.to_string(),
            op,
        }
    }

    fn evaluate(&self, arg: &GeometryFamilyArray) -> AResult<BooleanArray> {
        let arg = arg.geometries();
        (0..arg.len())
            .map(|i| {
                let arg_opt = arg.get(i)?.and_then(|a| a.try_to_geometry());
                let result = match arg_opt {
                    Some(arg_geo) => arg_geo.extremes(),
                    _ => None,
                };
                Ok(result)
            })
            .collect()
    }
}

impl<Op: GeoRelationOp> ScalarUDFImpl for GeoSparqlRelationUDF<Op> {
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
                    .map_children_tf_unary(|arg: TypedFamilyChild| {
                        match (arg.as_downcast_array(),) {
                            (DowncastTypedFamilyArray::Extension(arg_id, arg_array),)
                                if arg_id == GeometryFamily::FAMILY_ID =>
                            {
                                let arg =
                                    GeometryFamilyArray::from_array_unchecked(arg_array);
                                tf_encoding.create_array_from_family(
                                    BooleanFamilyArray::new(self.evaluate(&arg)?),
                                )
                            }
                            _ => tf_encoding.create_null_array(arg.to_array().len()),
                        }
                    })?
                    .into_array_ref()
            }
            _ => exec_err!("{} is only supported for TypedFamily encoding", self.name())?,
        };
        Ok(ColumnarValue::Array(result))
    }
}
