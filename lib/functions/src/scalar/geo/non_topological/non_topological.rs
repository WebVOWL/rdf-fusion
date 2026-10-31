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

use crate::scalar::geo::non_topological::geometries_to_geometry::GeometriesToGeometry;
use crate::scalar::geo::non_topological::geometry_to_boolean::GeometryToBoolean;
use crate::scalar::geo::non_topological::geometry_to_geometry::GeometryToGeometry;
use crate::scalar::geo::non_topological::geometry_to_iri::GeometryToIri;
use crate::scalar::geo::non_topological::geometry_to_numeric::{
    GeometryToFloat, GeometryToInt,
};
use crate::scalar::{
    ScalarSparqlFunctionArgs, SparqlUDFArity, SparqlUDFTypeSignatureBuilder,
};

pub enum NonTopological {
    /// Geometry, Double -> MultiPolygon
    MetricBuffer,
    /// Geometry, Double -> MultiPolygon
    ///
    /// Same as MetricBuffer but unit of measurement is dictated by argument
    Buffer,
    /// Geometry, Geometry -> Double
    MetricDistance,
    /// Geometry, Geometry -> Double
    ///
    /// Same as MetricDistance but unit of measurement is dictated by argument
    Distance,
    /// GeometryCollection, Integer -> Geometry
    ///
    /// Return the Nth geometry in a GeometryCollection
    GeometryN,
    /// Geometry, IRI -> Geometry
    ///
    /// Convert geometry to the type identified by the given IRI (SRID). Literal type should be preserved if relevant
    Transform,

    GeometryToBoolean(GeometryToBoolean),
    GeometryToFloat(GeometryToFloat),
    GeometryToInt(GeometryToInt),
    GeometryToGeometry(GeometryToGeometry),
    GeometryToIri(GeometryToIri),
    GeometriesToGeometry(GeometriesToGeometry),
}

// Mega Display-implementation is allowed to exist as it acts as a centralized overview of sorts.
impl Display for NonTopological {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            Self::MetricBuffer => {
                "http://www.opengis.net/def/function/geosparql/metricBuffer"
            }
            Self::Buffer => "http://www.opengis.net/def/function/geosparql/buffer",
            Self::MetricDistance => {
                "http://www.opengis.net/def/function/geosparql/metricDistance"
            }
            Self::Distance => "http://www.opengis.net/def/function/geosparql/distance",

            Self::GeometryN => "http://www.opengis.net/def/function/geosparql/geometryN",

            Self::Transform => "http://www.opengis.net/def/function/geosparql/transform",
            Self::GeometryToBoolean(op) => match op {
                GeometryToBoolean::Is3D => {
                    "http://www.opengis.net/def/function/geosparql/is3D"
                }
                GeometryToBoolean::IsEmpty => {
                    "http://www.opengis.net/def/function/geosparql/isEmpty"
                }
                GeometryToBoolean::IsMeasured => {
                    "http://www.opengis.net/def/function/geosparql/isMeasured"
                }
                GeometryToBoolean::IsSimple => {
                    "http://www.opengis.net/def/function/geosparql/isSimple"
                }
            },
            Self::GeometryToFloat(op) => match op {
                GeometryToFloat::MetricArea => {
                    "http://www.opengis.net/def/function/geosparql/metricArea"
                }
                GeometryToFloat::Area => {
                    "http://www.opengis.net/def/function/geosparql/area"
                }

                GeometryToFloat::MetricLength => {
                    "http://www.opengis.net/def/function/geosparql/metricLength"
                }
                GeometryToFloat::Length => {
                    "http://www.opengis.net/def/function/geosparql/length"
                }
                GeometryToFloat::MaxX => {
                    "http://www.opengis.net/def/function/geosparql/maxX"
                }
                GeometryToFloat::MaxY => {
                    "http://www.opengis.net/def/function/geosparql/maxY"
                }
                GeometryToFloat::MaxZ => {
                    "http://www.opengis.net/def/function/geosparql/maxZ"
                }
                GeometryToFloat::MinX => {
                    "http://www.opengis.net/def/function/geosparql/minX"
                }
                GeometryToFloat::MinY => {
                    "http://www.opengis.net/def/function/geosparql/minY"
                }
                GeometryToFloat::MinZ => {
                    "http://www.opengis.net/def/function/geosparql/minZ"
                }

                GeometryToFloat::Perimeter => {
                    "http://www.opengis.net/def/function/geosparql/perimeter"
                }
                GeometryToFloat::MetricPerimeter => {
                    "http://www.opengis.net/def/function/geosparql/metricPerimeter"
                }
            },
            Self::GeometryToInt(op) => match op {
                GeometryToInt::CoordinateDimension => {
                    "http://www.opengis.net/def/function/geosparql/coordinateDimension"
                }
                GeometryToInt::Dimension => {
                    "http://www.opengis.net/def/function/geosparql/dimension"
                }
                GeometryToInt::NumGeometries => {
                    "http://www.opengis.net/def/function/geosparql/numGeometries"
                }
                GeometryToInt::SpatialDimension => {
                    "http://www.opengis.net/def/function/geosparql/spatialDimension"
                }
            },
            Self::GeometryToGeometry(op) => match op {
                GeometryToGeometry::Boundary => {
                    "http://www.opengis.net/def/function/geosparql/boundary"
                }
                GeometryToGeometry::BoundingCircle => {
                    "http://www.opengis.net/def/function/geosparql/boundingCircle"
                }

                GeometryToGeometry::Centroid => {
                    "http://www.opengis.net/def/function/geosparql/centroid"
                }
                GeometryToGeometry::ConvexHull => {
                    "http://www.opengis.net/def/function/geosparql/convexHull"
                }
                GeometryToGeometry::ConcaveHull => {
                    "http://www.opengis.net/def/function/geosparql/concaveHull"
                }
                GeometryToGeometry::Envelope => {
                    "http://www.opengis.net/def/function/geosparql/envelope"
                }
            },
            Self::GeometryToIri(op) => match op {
                GeometryToIri::GeometryType => {
                    "http://www.opengis.net/def/function/geosparql/geometryType"
                }
                GeometryToIri::GetSRID => {
                    "http://www.opengis.net/def/function/geosparql/getSRID"
                }
            },
            Self::GeometriesToGeometry(op) => match op {
                GeometriesToGeometry::Intersection => {
                    "http://www.opengis.net/def/function/geosparql/intersection"
                }
                GeometriesToGeometry::Difference => {
                    "http://www.opengis.net/def/function/geosparql/difference"
                }
                GeometriesToGeometry::SymDifference => {
                    "http://www.opengis.net/def/function/geosparql/symDifference"
                }
                GeometriesToGeometry::Union => {
                    "http://www.opengis.net/def/function/geosparql/union"
                }
            },
        };
        f.write_str(name)
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub struct UnaryNonTopologicalUDF<T: NonTopologicalTrait> {
    encodings: RdfFusionEncodings,
    signature: Signature,
    name: String,
    op: T,
}

impl<T: NonTopologicalTrait> Debug for UnaryNonTopologicalUDF<T> {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.debug_struct(&self.op.to_string())
            .field("encodings", &self.encodings)
            .finish()
    }
}

impl<T: NonTopologicalTrait> UnaryNonTopologicalUDF<T> {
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

impl<T: NonTopologicalTrait> ScalarUDFImpl for UnaryNonTopologicalUDF<T> {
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

pub trait NonTopologicalTrait:
    Debug + Display + Clone + PartialEq + Eq + Hash + Send + Sync + 'static
{
    const ARITY: usize = 1;
    type DowncastArgs;
    type Args<'a>;
    type Return;

    /// Return the operation that represents the non-topological query function.
    fn get_closure(&self) -> impl Fn(Self::Args<'_>) -> Self::Return + '_;

    /// Turns one or more [downcasts](DowncastTypedFamilyArray) of [TypedFamilyChild](rdf_fusion_encoding::typed_family::TypedFamilyChild) into [DowncastArgs](Self::DowncastArgs).
    /// This step is intended to ensure ownership over a number of concrete typed family arrays such as [GeometryFamilyArray](rdf_fusion_encoding::typed_family::GeometryFamilyArray) which can then be further processed in [Self::make_args].
    ///
    /// Returns None if valid inputs cannot be formed, for example because of invalid argument types.
    fn get_downcast_args(
        downcasts: Vec<DowncastTypedFamilyArray>,
    ) -> Option<Self::DowncastArgs>;

    /// Turns the given [DowncastArgs](Self::DowncastArgs) into a [Vec] of valid inputs for the closure.
    fn make_args(downcast_args: &Self::DowncastArgs) -> Option<Vec<Self::Args<'_>>>;

    /// Given an iterator of results from the closure, create a TypedFamilyArray to hold them.
    fn results_to_tf(
        results: Vec<Self::Return>,
        tf_encoding: &TypedFamilyEncodingRef,
    ) -> AResult<TypedFamilyArray>;

    /// Returns [TypedFamilyArray] of the given length containing default values for the non-topological query function.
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

    /// Applies the non-topological query function returned by [self.get_closure()](Self::get_closure) to the given arguments,
    /// and returns the results as a [ColumnarValue::Array].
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
                    .and_then(Self::make_args)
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

    /// Returns the [Signature] for the UDF handling the non-topological query function.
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
