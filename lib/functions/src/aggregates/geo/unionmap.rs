use crate::aggregates::geo::create_scalar_from_geometry_array;
use crate::aggregates::geo::spatial::{UnionAccumulator, geo_union_udaf};
use crate::aggregates::geo::welzl;
use datafusion::arrow::array::ArrayRef;
use datafusion::arrow::datatypes::FieldRef;
use datafusion::common::exec_err;
use datafusion::logical_expr::AggregateUDF;
use datafusion::logical_expr::function::StateFieldsArgs;
use datafusion::scalar::ScalarValue;
use datafusion::{
    arrow::datatypes::DataType,
    logical_expr::{
        Accumulator, AggregateUDFImpl, Signature, Volatility, function::AccumulatorArgs,
    },
};
use geo::{BoundingRect, ConcaveHull, ConvexHull, CoordsIter, MultiPolygon, Polygon};
use geo_traits::to_geo::ToGeoMultiPolygon;
use geoarrow::array::{GeoArrowArrayAccessor, GeometryArray, PolygonBuilder};
use geoarrow::datatypes::{Dimension, MultiPolygonType, PolygonType};
use rdf_fusion_common::DFResult;
use rdf_fusion_encoding::typed_family::{FamilyArray, GeometryFamilyArray};
use rdf_fusion_encoding::{TermEncoding, typed_family::TypedFamilyEncodingRef};
use std::fmt::Debug;
use std::fmt::{Display, Formatter};
use std::hash::Hash;

/// Trait defining aggregate GeoSPARQL functions that can be expressed
/// as a function that transforms the input geometries into a polygon.
///
/// The mapping function is applied to the geometric union of the inputs.
pub trait UnionMappingOp:
    Debug + Display + Clone + PartialEq + Eq + Hash + Send + Sync + 'static
{
    fn get_fn(&self) -> impl Fn(MultiPolygon) -> Polygon;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BuiltinMappingOp {
    BoundingBox,
    BoundingCircle,
    ConcaveHull,
    ConvexHull,
}

impl UnionMappingOp for BuiltinMappingOp {
    fn get_fn(&self) -> impl Fn(MultiPolygon) -> Polygon {
        match self {
            Self::BoundingBox => |p: MultiPolygon| {
                p.bounding_rect()
                    .expect("bounding_rect should produce a Rect")
                    .to_polygon()
            },
            Self::BoundingCircle => {
                |p: MultiPolygon| welzl(p.exterior_coords_iter().collect())
            }
            Self::ConcaveHull => |p: MultiPolygon| p.concave_hull(),
            Self::ConvexHull => |p: MultiPolygon| p.convex_hull(),
        }
    }
}

impl Display for BuiltinMappingOp {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            Self::BoundingBox => {
                "https://www.opengis.net/def/function/geosparql/aggBoundingBox"
            }
            Self::BoundingCircle => {
                "http://www.opengis.net/def/function/geosparql/aggBoundingCircle"
            }
            Self::ConcaveHull => {
                "http://www.opengis.net/def/function/geosparql/aggConcaveHull"
            }
            Self::ConvexHull => {
                "http://www.opengis.net/def/function/geosparql/aggConvexHull"
            }
        };
        f.write_str(name)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UnionMapUDAF<UnionMappingOp> {
    encoding: TypedFamilyEncodingRef,
    name: String,
    op: UnionMappingOp,
    signature: Signature,
    typ: PolygonType,
    union_inner: AggregateUDF,
}

impl<T: UnionMappingOp> UnionMapUDAF<T> {
    pub fn new(encoding: TypedFamilyEncodingRef, op: T) -> Self {
        let data_type = encoding.data_type().clone();
        Self {
            encoding: Arc::clone(&encoding),
            name: op.to_string(),
            op,
            signature: Signature::exact(vec![data_type.clone()], Volatility::Immutable),
            typ: PolygonType::new(Dimension::XY, Default::default()), //TODO: Capture metadata!
            union_inner: geo_union_udaf(encoding),
        }
    }
}

impl<T: UnionMappingOp> AggregateUDFImpl for UnionMapUDAF<T> {
    fn name(&self) -> &str {
        &self.name
    }

    fn signature(&self) -> &Signature {
        &self.signature
    }

    fn return_type(&self, _arg_types: &[DataType]) -> DFResult<DataType> {
        Ok(self.encoding.data_type().clone())
    }

    fn accumulator(&self, _acc_args: AccumulatorArgs) -> DFResult<Box<dyn Accumulator>> {
        Ok(Box::new(UnionMapAccumulator::new(
            Arc::clone(&self.encoding),
            self.op.clone(),
            Box::new(UnionAccumulator::new(
                Arc::clone(&self.encoding),
                MultiPolygonType::new(
                    self.typ.dimension(),
                    Arc::clone(self.typ.metadata()),
                ),
            )),
            self.typ.clone(),
        )))
    }

    fn state_fields(&self, args: StateFieldsArgs) -> DFResult<Vec<FieldRef>> {
        self.union_inner.state_fields(args)
    }
}

#[derive(Debug)]
struct UnionMapAccumulator<UnionMappingOp> {
    encoding: TypedFamilyEncodingRef,
    op: UnionMappingOp,
    union_acc: Box<dyn Accumulator>,
    typ: PolygonType,
}

impl<T: UnionMappingOp> UnionMapAccumulator<T> {
    /// Creates a new [`UnionMapAccumulator`].
    pub fn new(
        encoding: TypedFamilyEncodingRef,
        op: T,
        union_acc: Box<dyn Accumulator>,
        typ: PolygonType,
    ) -> Self {
        Self {
            encoding,
            op,
            union_acc,
            typ,
        }
    }
}

impl<T: UnionMappingOp> Accumulator for UnionMapAccumulator<T> {
    fn update_batch(&mut self, values: &[ArrayRef]) -> DFResult<()> {
        self.union_acc.update_batch(values)
    }

    fn evaluate(&mut self) -> DFResult<ScalarValue> {
        let union_res = self.union_acc.evaluate()?;
        let array = union_res.to_array()?;
        let geo_array = GeometryFamilyArray::from_array_unchecked(array);
        let multipolygon = geo_array
            .geometries()
            .multi_polygon_child(self.typ.dimension())
            .value(0)
            .map(|x| x.to_multi_polygon())
            .or_else(|err| exec_err!("{}", err.to_string()))?;

        let result = self.op.get_fn()(multipolygon);

        let mut builder: PolygonBuilder = PolygonBuilder::new(self.typ.clone());
        builder
            .push_polygon(Some(&result))
            .or_else(|err| exec_err!("{}", err.to_string()))?;
        let result_array: GeometryArray = builder.finish().into();
        create_scalar_from_geometry_array(result_array, &self.encoding)
    }

    fn size(&self) -> usize {
        size_of_val(self) + (self.union_acc.size() - size_of_val(&self.union_acc))
    }

    fn state(&mut self) -> DFResult<Vec<ScalarValue>> {
        self.union_acc.state()
    }

    fn merge_batch(&mut self, states: &[ArrayRef]) -> DFResult<()> {
        self.union_acc.merge_batch(states)
    }
}
