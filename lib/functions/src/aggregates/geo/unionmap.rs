use crate::aggregates::geo::create_scalar_from_geometry_array;
use crate::aggregates::geo::spatial::UnionAccumulator;
use crate::aggregates::geo::welzl;
use crate::aggregates::{SpatialAggregate, geo_union_udaf};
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
use geo::{
    BoundingRect, Centroid, ConcaveHull, ConvexHull, CoordsIter, Geometry, MultiPolygon,
};
use geo_traits::to_geo::{ToGeoGeometry, ToGeoMultiPolygon};
use geoarrow::array::{GeoArrowArrayAccessor, GeometryArray, GeometryBuilder};
use geoarrow::datatypes::{Dimension, GeometryType, MultiPolygonType};
use rdf_fusion_common::DFResult;
use rdf_fusion_encoding::typed_family::{
    DowncastTypedFamilyArray, FamilyArray, GeometryFamily, GeometryFamilyArray,
    TypedFamily,
};
use rdf_fusion_encoding::{TermEncoding, typed_family::TypedFamilyEncodingRef};
use std::fmt::Debug;
use std::fmt::Display;
use std::hash::Hash;
use std::sync::Arc;

/// Trait defining aggregate GeoSPARQL functions that can be expressed
/// as a function that transforms the input geometries into a polygon.
///
/// The mapping function is applied to the geometric union of the inputs.
pub trait UnionMappingOp:
    Debug + Display + Clone + PartialEq + Eq + Hash + Send + Sync + 'static
{
    fn apply(&self, input: MultiPolygon) -> Option<Geometry>;
}

impl UnionMappingOp for SpatialAggregate {
    fn apply(&self, input: MultiPolygon) -> Option<Geometry> {
        match self {
            SpatialAggregate::BoundingBox => {
                input.bounding_rect().and_then(|g| g.try_to_geometry())
            }
            SpatialAggregate::BoundingCircle => {
                welzl(input.exterior_coords_iter().collect()).try_to_geometry()
            }
            SpatialAggregate::Centroid => {
                input.centroid().and_then(|g| g.try_to_geometry())
            }
            SpatialAggregate::ConcaveHull => input.concave_hull().try_to_geometry(),
            SpatialAggregate::ConvexHull => input.convex_hull().try_to_geometry(),
            SpatialAggregate::Union => input.try_to_geometry(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UnionMapUDAF<UnionMappingOp> {
    encoding: TypedFamilyEncodingRef,
    name: String,
    op: UnionMappingOp,
    signature: Signature,
    typ: GeometryType,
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
            typ: GeometryType::new(Default::default()), //TODO: Capture metadata!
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
                MultiPolygonType::new(Dimension::XY, Arc::clone(self.typ.metadata())),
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
    typ: GeometryType,
}

impl<T: UnionMappingOp> UnionMapAccumulator<T> {
    /// Creates a new [`UnionMapAccumulator`].
    pub fn new(
        encoding: TypedFamilyEncodingRef,
        op: T,
        union_acc: Box<dyn Accumulator>,
        typ: GeometryType,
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

        let arr = self.encoding.try_new_array(array)?;
        let typed_arrays = arr.non_empty_children();
        let mut geo_array_opt = None;
        for child in typed_arrays {
            match child.as_downcast_array() {
                DowncastTypedFamilyArray::Extension(GeometryFamily::FAMILY_ID, array) => {
                    geo_array_opt =
                        Some(GeometryFamilyArray::from_array_unchecked(array));
                }
                _ => continue,
            }
        }

        if let Some(geo_array) = geo_array_opt {
            let multipolygon = geo_array
                .geometries()
                .multi_polygon_child(Dimension::XY)
                .value(0)
                .map(|x| x.to_multi_polygon())
                .or_else(|err| exec_err!("{}", err.to_string()))?;

            let result = self.op.apply(multipolygon);

            let mut builder: GeometryBuilder = GeometryBuilder::new(self.typ.clone());
            builder
                .push_geometry(result.as_ref())
                .or_else(|err| exec_err!("{}", err.to_string()))?;
            let result_array: GeometryArray = builder.finish();
            create_scalar_from_geometry_array(result_array, &self.encoding)
        } else {
            exec_err!("UnionMapAccumulator expected a GeometryFamily")
        }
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
