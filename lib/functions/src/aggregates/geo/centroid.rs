use datafusion::arrow::array::{ArrayRef, Float64Array, UInt64Array};
use datafusion::arrow::compute;
use datafusion::arrow::datatypes::{Field, FieldRef};
use datafusion::common::{downcast_value, exec_err};
use datafusion::logical_expr::function::StateFieldsArgs;
use datafusion::logical_expr::utils::format_state_name;
use datafusion::scalar::ScalarValue;
use datafusion::{
    arrow::datatypes::DataType,
    logical_expr::{
        Accumulator, AggregateUDFImpl, Signature, Volatility, function::AccumulatorArgs,
    },
};
use geo::point;
use geo_traits::CoordTrait;
use geoarrow::array::{Coord, GeoArrowArray, GeometryArray, PointBuilder};
use geoarrow::datatypes::{Dimension, PointType};
use rdf_fusion_common::DFResult;
use rdf_fusion_encoding::typed_family::{
    DowncastTypedFamilyArray, FamilyArray, GeometryFamily, GeometryFamilyArray,
    TypedFamily,
};
use rdf_fusion_encoding::{TermEncoding, typed_family::TypedFamilyEncodingRef};

use std::sync::Arc;

use crate::aggregates::SpatialAggregate;
use crate::aggregates::geo::create_scalar_from_geometry_array;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CentroidUDAF {
    encoding: TypedFamilyEncodingRef,
    name: String,
    signature: Signature,
    typ: PointType,
}

impl CentroidUDAF {
    pub fn new(encoding: TypedFamilyEncodingRef) -> Self {
        let data_type = encoding.data_type().clone();
        Self {
            encoding,
            name: SpatialAggregate::Centroid.to_string(),
            signature: Signature::exact(vec![data_type.clone()], Volatility::Immutable),
            typ: PointType::new(Dimension::XY, Default::default()), //TODO: Capture metadata!
        }
    }
}

impl AggregateUDFImpl for CentroidUDAF {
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
        Ok(Box::new(CentroidAccumulator::new(
            Arc::clone(&self.encoding),
            self.typ.clone(),
        )))
    }

    fn state_fields(&self, args: StateFieldsArgs) -> DFResult<Vec<FieldRef>> {
        Ok(vec![
            Arc::new(Field::new(
                format_state_name(args.name, "xs"),
                DataType::Float64,
                false,
            )),
            Arc::new(Field::new(
                format_state_name(args.name, "ys"),
                DataType::Float64,
                false,
            )),
            Arc::new(Field::new(
                format_state_name(args.name, "count"),
                DataType::UInt64,
                false,
            )),
        ])
    }
}

#[derive(Debug)]
/// Per section [10.2](https://docs.ogc.org/is/22-047r1/22-047r1.html#_50c997ae-e920-4360-a3b7-d71fe186d12f) of the GeoSparql specification,
/// geometric functions working with Geometries that have Z values will ignore Z values in calculations and first project geometry onto the Z=0 level.
/// Thus, this accumulator only needs to track a pair of sums along with the count.
struct CentroidAccumulator {
    encoding: TypedFamilyEncodingRef,
    xs: f64,
    ys: f64,
    count: u64,
    typ: PointType,
}

impl CentroidAccumulator {
    /// Creates a new [`CentroidAccumulator`].
    pub fn new(encoding: TypedFamilyEncodingRef, typ: PointType) -> Self {
        Self {
            encoding,
            xs: 0.0,
            ys: 0.0,
            count: 0,
            typ,
        }
    }
}

impl Accumulator for CentroidAccumulator {
    fn update_batch(&mut self, values: &[ArrayRef]) -> DFResult<()> {
        let arr = self.encoding.try_new_array(Arc::clone(&values[0]))?;
        let typed_arrays = arr.non_empty_children();
        for child in typed_arrays {
            match child.as_downcast_array() {
                DowncastTypedFamilyArray::Null(_) => continue,
                DowncastTypedFamilyArray::Extension(GeometryFamily::FAMILY_ID, array) => {
                    let geo_family_array =
                        GeometryFamilyArray::from_array_unchecked(array);
                    let geo_array = geo_family_array.geometries();
                    self.count += geo_array.len() as u64;
                    map_coords(geo_array, self.typ.dimension(), |c| c.x_y())
                        .iter()
                        .for_each(|(x, y)| {
                            self.xs += x;
                            self.ys += y;
                        });
                }
                _ => exec_err!("Geometric centroid encountered non-geometric value")?,
            }
        }
        Ok(())
    }

    fn evaluate(&mut self) -> DFResult<ScalarValue> {
        if self.count == 0 {
            Ok(ScalarValue::Null)
        } else {
            let mut builder = PointBuilder::new(self.typ.clone());
            builder.push_point(Some(
            &point! {x: (self.xs / self.count as f64), y: (self.ys / self.count as f64)},
        ));
            let result_array: GeometryArray = builder.finish().into();
            create_scalar_from_geometry_array(result_array, &self.encoding)
        }
    }

    fn size(&self) -> usize {
        size_of_val(self)
    }

    fn state(&mut self) -> DFResult<Vec<ScalarValue>> {
        Ok(vec![
            ScalarValue::from(self.xs),
            ScalarValue::from(self.ys),
            ScalarValue::from(self.count),
        ])
    }

    fn merge_batch(&mut self, states: &[ArrayRef]) -> DFResult<()> {
        let xs = &compute::sum(downcast_value!(states[0], Float64Array));
        let ys = &compute::sum(downcast_value!(states[1], Float64Array));
        let count = &compute::sum(downcast_value!(states[2], UInt64Array));
        if let Some(xs) = xs
            && let Some(ys) = ys
            && let Some(count) = count
        {
            self.xs += xs;
            self.ys += ys;
            self.count += count;
        } else {
            exec_err!("Failed to compute sum")?;
        }
        Ok(())
    }
}

pub fn map_coords<T, U: Fn(Coord<'_>) -> T>(
    geos: &GeometryArray,
    dim: Dimension,
    f: U,
) -> Vec<T> {
    [
        geos.point_child(dim).coords(),
        geos.line_string_child(dim).coords(),
        geos.polygon_child(dim).coords(),
        geos.multi_point_child(dim).coords(),
        geos.multi_line_string_child(dim).coords(),
        geos.multi_polygon_child(dim).coords(),
    ]
    .iter()
    .flat_map(|buffer| (0..buffer.len()).map(|i| f(buffer.value(i))))
    .collect()
}
