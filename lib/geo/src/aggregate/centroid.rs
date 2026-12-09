use datafusion::arrow::array::{ArrayRef, Float64Array, Int32Array, StringArray};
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
use geo::centroid::{CentroidOperation, WeightedCentroid};
use geo::coord;
use geo::dimensions::Dimensions;
use geo_traits::to_geo::ToGeoGeometry;
use geoarrow::array::{GeoArrowArrayAccessor, GeometryArray, PointBuilder};
use geoarrow::datatypes::{Dimension, PointType};
use itertools::izip;
use rdf_fusion_common::DFResult;
use rdf_fusion_encoding::RdfFusionEncodings;
use rdf_fusion_encoding::typed_family::{
    DowncastTypedFamilyArray, FamilyArray, TypedFamily,
};
use rdf_fusion_encoding::{TermEncoding, typed_family::TypedFamilyEncodingRef};

use std::fmt::{Debug, Formatter};
use std::sync::Arc;

use crate::aggregate::SpatialAggregate;
use crate::constants::crs::WEB_MERCATOR;
use crate::encoding::{GeometryFamily, GeometryFamilyArray};
use crate::util::create_scalar_from_geometry_array;
use crate::util::projections::to_wm;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CentroidUDAF {
    encoding: TypedFamilyEncodingRef,
    name: String,
    signature: Signature,
    typ: PointType,
}

impl CentroidUDAF {
    pub fn new(encoding: RdfFusionEncodings) -> Self {
        let family = encoding.typed_family();
        Self {
            encoding: Arc::clone(family),
            name: SpatialAggregate::Centroid.to_string(),
            signature: Signature::exact(
                vec![family.data_type().clone()],
                Volatility::Immutable,
            ),
            typ: PointType::new(Dimension::XY, Default::default()),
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
                format_state_name(args.name, "weight"),
                DataType::Float64,
                true,
            )),
            Arc::new(Field::new(
                format_state_name(args.name, "xs"),
                DataType::Float64,
                true,
            )),
            Arc::new(Field::new(
                format_state_name(args.name, "ys"),
                DataType::Float64,
                true,
            )),
            Arc::new(Field::new(
                format_state_name(args.name, "dimension"),
                DataType::Int32,
                true,
            )),
        ])
    }
}

/// Per section [10.2](https://docs.ogc.org/is/22-047r1/22-047r1.html#_50c997ae-e920-4360-a3b7-d71fe186d12f) of the GeoSparql specification,
/// geometric functions working with Geometries that have Z values will ignore Z values in calculations and first project geometry onto the Z=0 level.
struct CentroidAccumulator {
    encoding: TypedFamilyEncodingRef,
    centroid_op: CentroidOperation<f64>,
    typ: PointType,
}

impl Debug for CentroidAccumulator {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CentroidAccumulator")
            .field("encoding", &self.encoding)
            .field(
                "centroid_op",
                &self.centroid_op.0.as_ref().map(|centroid_acc| {
                    (
                        format!("weight: {}", centroid_acc.weight),
                        format!("accumulated: {:?}", centroid_acc.accumulated),
                        format!("dimensions: {:?}", centroid_acc.dimensions),
                    )
                }),
            )
            .field("typ", &self.typ)
            .finish()
    }
}

impl CentroidAccumulator {
    /// Creates a new [`CentroidAccumulator`].
    pub fn new(encoding: TypedFamilyEncodingRef, typ: PointType) -> Self {
        Self {
            encoding,
            centroid_op: CentroidOperation::new(),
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
                    let geo_family_arr = GeometryFamilyArray::from_array_unchecked(array);
                    for (opt_res, crs) in geo_family_arr
                        .geometries()
                        .iter()
                        .zip(geo_family_arr.crs_iter())
                    {
                        match opt_res {
                            Some(Ok(g)) => {
                                if let Some(g) = g.try_to_geometry() {
                                    self.centroid_op.add_geometry(&to_wm(g, crs)?);
                                }
                            }
                            Some(Err(e)) => return exec_err!("{e}"),
                            _ => continue,
                        }
                    }
                }
                _ => exec_err!("Geometric centroid encountered non-geometric value")?,
            }
        }
        Ok(())
    }

    fn evaluate(&mut self) -> DFResult<ScalarValue> {
        self.centroid_op.centroid().map_or_else(
            || Ok(ScalarValue::Float64(None)),
            |centroid| {
                let arr: GeometryArray = PointBuilder::from_nullable_geometries(
                    &[Some(centroid)],
                    self.typ.clone(),
                )
                .or_else(|err| exec_err!("{err}"))?
                .finish()
                .into();
                create_scalar_from_geometry_array(
                    arr,
                    StringArray::from(vec![WEB_MERCATOR]),
                    &self.encoding,
                )
            },
        )
    }

    fn size(&self) -> usize {
        size_of_val(self)
    }

    fn state(&mut self) -> DFResult<Vec<ScalarValue>> {
        let scalars = match &self.centroid_op.0 {
            Some(acc) => {
                vec![
                    ScalarValue::from(acc.weight),
                    ScalarValue::from(acc.accumulated.x),
                    ScalarValue::from(acc.accumulated.y),
                    ScalarValue::from(match acc.dimensions {
                        Dimensions::Empty => 0,
                        Dimensions::ZeroDimensional => 1,
                        Dimensions::OneDimensional => 2,
                        Dimensions::TwoDimensional => 3,
                    }),
                ]
            }
            None => {
                vec![
                    ScalarValue::Float64(None),
                    ScalarValue::Float64(None),
                    ScalarValue::Float64(None),
                    ScalarValue::Int32(None),
                ]
            }
        };
        Ok(scalars)
    }

    fn merge_batch(&mut self, states: &[ArrayRef]) -> DFResult<()> {
        let weights = downcast_value!(states[0], Float64Array);
        let xs = downcast_value!(states[1], Float64Array);
        let ys = downcast_value!(states[2], Float64Array);
        let dimensions = downcast_value!(states[3], Int32Array);

        for (opt_w, opt_x, opt_y, opt_d) in izip!(weights, xs, ys, dimensions) {
            match (opt_w, opt_x, opt_y, opt_d) {
                (Some(w), Some(x), Some(y), Some(d)) => {
                    self.centroid_op.add_weighted_centroid(WeightedCentroid {
                        weight: w,
                        accumulated: coord! {x: x, y: y},
                        dimensions: match d {
                            0 => Dimensions::Empty,
                            1 => Dimensions::ZeroDimensional,
                            2 => Dimensions::OneDimensional,
                            3 => Dimensions::TwoDimensional,
                            _ => {
                                return exec_err!(
                                    "Dimension ({d}) of centroid outside range of 0-3"
                                );
                            }
                        },
                    });
                }
                _ => continue,
            }
        }
        Ok(())
    }
}
