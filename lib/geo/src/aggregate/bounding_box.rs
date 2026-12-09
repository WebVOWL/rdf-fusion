use datafusion::arrow::array::{ArrayRef, Float64Array, StringArray};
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
use geo::{CoordsIter, coord};
use geo_traits::to_geo::ToGeoGeometry;
use geoarrow::array::{GeoArrowArrayAccessor, GeometryArray, PolygonArray, RectBuilder};
use geoarrow::datatypes::{BoxType, Dimension};
use rdf_fusion_common::DFResult;
use rdf_fusion_encoding::RdfFusionEncodings;
use rdf_fusion_encoding::typed_family::{
    DowncastTypedFamilyArray, FamilyArray, TypedFamily,
};
use rdf_fusion_encoding::{TermEncoding, typed_family::TypedFamilyEncodingRef};
use std::sync::Arc;

use crate::aggregate::SpatialAggregate;
use crate::constants::crs::WEB_MERCATOR;
use crate::encoding::{GeometryFamily, GeometryFamilyArray};
use crate::util::create_scalar_from_geometry_array;
use crate::util::projections::to_wm;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BoundingBoxUDAF {
    encoding: TypedFamilyEncodingRef,
    name: String,
    signature: Signature,
    typ: BoxType,
}

impl BoundingBoxUDAF {
    pub fn new(encoding: RdfFusionEncodings) -> Self {
        let family = encoding.typed_family();
        Self {
            encoding: Arc::clone(family),
            name: SpatialAggregate::BoundingBox.to_string(),
            signature: Signature::exact(
                vec![family.data_type().clone()],
                Volatility::Immutable,
            ),
            typ: BoxType::new(Dimension::XY, Default::default()),
        }
    }
}

impl AggregateUDFImpl for BoundingBoxUDAF {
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
        Ok(Box::new(BoundingBoxAccumulator::new(
            Arc::clone(&self.encoding),
            self.typ.clone(),
        )))
    }

    fn state_fields(&self, args: StateFieldsArgs) -> DFResult<Vec<FieldRef>> {
        Ok(vec![
            Arc::new(Field::new(
                format_state_name(args.name, "max_x"),
                DataType::Float64,
                false,
            )),
            Arc::new(Field::new(
                format_state_name(args.name, "min_x"),
                DataType::Float64,
                false,
            )),
            Arc::new(Field::new(
                format_state_name(args.name, "max_y"),
                DataType::Float64,
                false,
            )),
            Arc::new(Field::new(
                format_state_name(args.name, "min_n"),
                DataType::Float64,
                false,
            )),
        ])
    }
}

#[derive(Debug)]
struct BoundingBoxAccumulator {
    encoding: TypedFamilyEncodingRef,
    typ: BoxType,
    max_x: f64,
    min_x: f64,
    max_y: f64,
    min_y: f64,
}

impl BoundingBoxAccumulator {
    /// Creates a new [`BoundingBoxAccumulator`].
    pub fn new(encoding: TypedFamilyEncodingRef, typ: BoxType) -> Self {
        Self {
            encoding,
            typ,
            max_x: f64::MIN,
            min_x: f64::MAX,
            max_y: f64::MIN,
            min_y: f64::MAX,
        }
    }
}

impl Accumulator for BoundingBoxAccumulator {
    fn update_batch(&mut self, values: &[ArrayRef]) -> DFResult<()> {
        let arr = self.encoding.try_new_array(Arc::clone(&values[0]))?;
        let typed_arrays = arr.non_empty_children();
        for child in typed_arrays {
            match child.as_downcast_array() {
                DowncastTypedFamilyArray::Null(_) => continue,
                DowncastTypedFamilyArray::Extension(GeometryFamily::FAMILY_ID, array) => {
                    let geo_family_arr = GeometryFamilyArray::from_array_unchecked(array);
                    for (opt_res, crs) in geo_family_arr
                        .geometries()
                        .iter()
                        .zip(geo_family_arr.crs_iter())
                    {
                        match opt_res {
                            Some(Ok(g)) => {
                                if let Some(g) = g.try_to_geometry() {
                                    to_wm(g, crs)?.coords_iter().for_each(|c| {
                                        self.max_x = self.max_x.max(c.x);
                                        self.min_x = self.min_x.min(c.x);
                                        self.max_y = self.max_y.max(c.y);
                                        self.min_y = self.min_y.min(c.y);
                                    });
                                }
                            }
                            Some(Err(e)) => return exec_err!("{e}"),
                            _ => continue,
                        }
                    }
                }
                _ => exec_err!("Geometric bounding box encountered non-geometric value")?,
            }
        }
        Ok(())
    }

    fn evaluate(&mut self) -> DFResult<ScalarValue> {
        let mut builder = RectBuilder::new(self.typ.clone());
        builder.push_min_max(
            &coord! {x: self.min_x, y: self.min_y},
            &coord! {x: self.max_x, y: self.max_y},
        );
        let polygon_array: PolygonArray = builder.finish().into();
        let result_array: GeometryArray = polygon_array.into();
        create_scalar_from_geometry_array(
            result_array,
            StringArray::from(vec![WEB_MERCATOR]),
            &self.encoding,
        )
    }

    fn size(&self) -> usize {
        size_of_val(self)
    }

    fn state(&mut self) -> DFResult<Vec<ScalarValue>> {
        Ok(vec![
            ScalarValue::from(self.max_x),
            ScalarValue::from(self.min_x),
            ScalarValue::from(self.max_y),
            ScalarValue::from(self.min_y),
        ])
    }

    fn merge_batch(&mut self, states: &[ArrayRef]) -> DFResult<()> {
        let max_x = compute::max(downcast_value!(states[0], Float64Array));
        let min_x = compute::min(downcast_value!(states[1], Float64Array));
        let max_y = compute::max(downcast_value!(states[2], Float64Array));
        let min_y = compute::min(downcast_value!(states[3], Float64Array));
        if let Some(max_x) = max_x
            && let Some(min_x) = min_x
            && let Some(max_y) = max_y
            && let Some(min_y) = min_y
        {
            self.max_x = self.max_x.max(max_x);
            self.min_x = self.min_x.min(min_x);
            self.max_y = self.max_y.max(max_y);
            self.min_y = self.min_y.min(min_y);
        } else {
            exec_err!("Failed to compute extremes")?;
        }
        Ok(())
    }
}
