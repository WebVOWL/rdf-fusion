use datafusion::arrow::array::{Array, ArrayRef, AsArray, BooleanArray};
use datafusion::scalar::ScalarValue;
use datafusion::{
    arrow::datatypes::DataType,
    logical_expr::{
        Accumulator, AggregateUDFImpl, Signature, Volatility, function::AccumulatorArgs,
    },
};
use geo::{Extremes, MultiPolygon, Polygon, point};
use geo::{Geometry, algorithm::unary_union};
use geoarrow::array::{CoordBuffer, Point, PointBuilder};
use geoarrow::datatypes::{Crs, Dimension, Metadata, PointType};
use rdf_fusion_common::DFResult;
use rdf_fusion_encoding::EncodingScalar;
use rdf_fusion_encoding::typed_family::{
    FamilyArray, GeometryFamily, GeometryFamilyArray,
};
use rdf_fusion_encoding::{TermEncoding, typed_family::TypedFamilyEncodingRef};
use std::fmt::{Display, Formatter};
use std::sync::Arc;

pub(crate) enum SpatialAggregate {
    BoundingBox,
    BoundingCircle,
    Centroid,
    ConcaveHull,
    ConvexHull,
    Union,
}

impl Display for SpatialAggregate {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            Self::BoundingBox => {
                "http://www.opengis.net/def/function/geosparql/aggboundingBox"
            }
            Self::BoundingCircle => {
                "http://www.opengis.net/def/function/geosparql/boundingCircle"
            }
            Self::Centroid => "http://www.opengis.net/def/function/geosparql/centroid",
            Self::ConcaveHull => {
                "http://www.opengis.net/def/function/geosparql/concaveHull"
            }
            Self::ConvexHull => {
                "http://www.opengis.net/def/function/geosparql/convexHull"
            }
            Self::Union => "http://www.opengis.net/def/function/geosparql/union",
        };
        f.write_str(name)
    }
}
/*
impl SpatialAggregate {
    fn accumulator(&self, _acc_args: AccumulatorArgs) -> Box<dyn Accumulator> {
        match self {
            Self::BoundingBox => {}
            Self::BoundingCircle => {}
            Self::Centroid => {}
            Self::ConcaveHull => {}
            Self::ConvexHull => {}
            Self::Union => {}
        }
    }
}
*/
struct SpatialUDAF {
    encoding: TypedFamilyEncodingRef,
    name: String,
    signature: Signature,
    op: SpatialAggregate,
}

impl SpatialUDAF {
    pub fn new(encoding: TypedFamilyEncodingRef, op: SpatialAggregate) -> Self {
        // let a = point! {x:2,y:3,z:4};
        let b = PointBuilder::new(PointType::new(
            Dimension::XYZ,
            Arc::new(Metadata::new(
                Crs::from_wkt2_2019("asdas".to_string()),
                None,
            )),
        )).push_coord(value);
        let data_type = encoding.data_type().clone();
        Self {
            encoding,
            name: op.to_string(),
            signature: Signature::exact(vec![data_type.clone()], Volatility::Immutable),
            op,
        }
    }
}

impl AggregateUDFImpl for SpatialUDAF {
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
        Ok(self.op.accumulator(_acc_args))
    }
}

struct UnionAccumulator {
    union: MultiPolygon,
    encoding: TypedFamilyEncodingRef,
}

impl UnionAccumulator {
    /// Creates a new [`UnionAccumulator`].
    pub fn new(encoding: TypedFamilyEncodingRef) -> Self {
        UnionAccumulator {
            union: MultiPolygon::new(vec![]),
            encoding,
        }
    }
    fn acc_union(
        &mut self,
        encoding: &TypedFamilyEncodingRef,
        array: &ArrayRef,
    ) -> DFResult<()> {
        let arr = encoding.try_new_array(Arc::clone(array))?;
        let typed_arrays = arr.non_empty_children();
        for child in typed_arrays {
            match child {
                DowncastTypedFamilyArray::Extension(
                    GeometryFamily::FAMILY_ID,
                    geometry_array,
                ) => {}
                _ => continue,
            }
        }
        Ok(())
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

impl Accumulator for UnionAccumulator {
    fn update_batch(&mut self, values: &[ArrayRef]) -> DFResult<()> {
        let arr = self.encoding.try_new_array(Arc::clone(values[0]))?;
        let typed_arrays = arr.non_empty_children();
        self.union = unary_union(values[0]);
        Ok(())
    }

    fn evaluate(&mut self) -> DFResult<ScalarValue> {
        let typed_family = GeometryFamilyArray::from_array_unchecked(self.union);
        let typed_family_scalar =
            self.encoding.create_scalar_from_family::<GeometryFamily>(
                typed_family.to_scalar_value(),
            )?;
        Ok(typed_family_scalar.into_scalar_value())
    }

    fn size(&self) -> usize {
        size_of_val(self)
    }

    fn state(&mut self) -> DFResult<Vec<ScalarValue>> {
        Ok(vec![ScalarValue::from(self.union)])
    }

    fn merge_batch(&mut self, states: &[ArrayRef]) -> DFResult<()> {
        self.union = unary_union(states[0]);
        Ok(())
    }
}
