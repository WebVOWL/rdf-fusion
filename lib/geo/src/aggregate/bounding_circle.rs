use datafusion::arrow::array::{ArrayRef, StringArray};
use datafusion::arrow::datatypes::{Field, FieldRef};
use datafusion::logical_expr::AggregateUDF;
use datafusion::logical_expr::function::StateFieldsArgs;
use datafusion::logical_expr::utils::format_state_name;
use datafusion::scalar::ScalarValue;
use datafusion::{
    arrow::datatypes::DataType,
    logical_expr::{
        Accumulator, AggregateUDFImpl, Signature, Volatility, function::AccumulatorArgs,
    },
};
use geo::CoordsIter;
use geo_traits::to_geo::ToGeoGeometry;
use geoarrow::array::{GeoArrowArrayAccessor, GeometryArray, PolygonBuilder};
use geoarrow::datatypes::{Dimension, PolygonType};

use rdf_fusion_common::DFResult;
use rdf_fusion_encoding::RdfFusionEncodings;
use rdf_fusion_encoding::typed_family::{
    DowncastTypedFamilyArray, FamilyArray, TypedFamily,
};
use rdf_fusion_encoding::{TermEncoding, typed_family::TypedFamilyEncodingRef};

use std::sync::Arc;

use crate::aggregate::{SpatialAggregate, geo_convex_hull_udaf};
use crate::constants::crs::WEB_MERCATOR;
use crate::encoding::{GeometryFamily, GeometryFamilyArray};
use crate::util::create_scalar_from_geometry_array;
use crate::util::welzl::welzl;

// NOTE: The approach in this file is based on https://doi.org/10.15388/22-INFOR477
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BoundingCircleUDAF {
    encoding: TypedFamilyEncodingRef,
    name: String,
    signature: Signature,
    typ: PolygonType,
    inner: Arc<AggregateUDF>,
}

impl BoundingCircleUDAF {
    pub fn new(encoding: RdfFusionEncodings) -> Self {
        let family = encoding.typed_family();
        Self {
            encoding: Arc::clone(family),
            name: SpatialAggregate::BoundingCircle.to_string(),
            signature: Signature::exact(
                vec![family.data_type().clone()],
                Volatility::Immutable,
            ),
            typ: PolygonType::new(Dimension::XY, Default::default()),
            inner: geo_convex_hull_udaf(encoding.clone()),
        }
    }
}

impl AggregateUDFImpl for BoundingCircleUDAF {
    fn name(&self) -> &str {
        &self.name
    }

    fn signature(&self) -> &Signature {
        &self.signature
    }

    fn return_type(&self, _arg_types: &[DataType]) -> DFResult<DataType> {
        Ok(self.encoding.data_type().clone())
    }

    fn accumulator(&self, acc_args: AccumulatorArgs) -> DFResult<Box<dyn Accumulator>> {
        Ok(Box::new(BoundingCircleAccumulator::new(
            Arc::clone(&self.encoding),
            self.typ.clone(),
            self.inner.accumulator(acc_args)?,
        )))
    }

    fn state_fields(&self, args: StateFieldsArgs) -> DFResult<Vec<FieldRef>> {
        Ok(vec![
            Arc::new(Field::new(
                format_state_name(args.name, "center_x"),
                DataType::Float64,
                false,
            )),
            Arc::new(Field::new(
                format_state_name(args.name, "center_y"),
                DataType::Float64,
                false,
            )),
            Arc::new(Field::new(
                format_state_name(args.name, "radius"),
                DataType::Float64,
                false,
            )),
        ])
    }
}

#[derive(Debug)]
/// Per section [10.2](https://docs.ogc.org/is/22-047r1/22-047r1.html#_50c997ae-e920-4360-a3b7-d71fe186d12f) of the GeoSparql specification,
/// geometric functions working with Geometries that have Z values will ignore Z values in calculations and first project geometry onto the Z=0 level.
/// Thus, this accumulator only needs to track a pair of sums along with the count.
struct BoundingCircleAccumulator {
    encoding: TypedFamilyEncodingRef,
    typ: PolygonType,
    inner: Box<dyn Accumulator>,
}

impl BoundingCircleAccumulator {
    /// Creates a new [`BoundingCircleAccumulator`].
    pub fn new(
        encoding: TypedFamilyEncodingRef,
        typ: PolygonType,
        inner: Box<dyn Accumulator>,
    ) -> Self {
        Self {
            encoding,
            typ,
            inner,
        }
    }
}

impl Accumulator for BoundingCircleAccumulator {
    fn update_batch(&mut self, values: &[ArrayRef]) -> DFResult<()> {
        self.inner.update_batch(values)
    }

    fn evaluate(&mut self) -> DFResult<ScalarValue> {
        self.inner
            .evaluate()
            .and_then(|scalar| scalar.to_array())
            .and_then(|arr| self.encoding.try_new_array(arr))?
            .non_empty_children()
            .iter()
            .filter_map(|child| match child.as_downcast_array() {
                DowncastTypedFamilyArray::Extension(GeometryFamily::FAMILY_ID, arr) => {
                    Some(GeometryFamilyArray::from_array_unchecked(arr))
                }
                _ => None,
            })
            .next() // The convex hull function returns 0 or 1 polygon
            .and_then(|family| {
                family
                    .geometries()
                    .polygon_child(self.typ.dimension())
                    .get(0)
                    .expect("Expected valid polygon")
                    .and_then(|g| {
                        g.try_to_geometry()
                            .map(|g| g.coords_iter().collect::<Vec<_>>())
                    })
            })
            .map_or_else(
                || Ok(ScalarValue::Null),
                |vec| {
                    create_scalar_from_geometry_array(
                        GeometryArray::from(
                            PolygonBuilder::from_nullable_polygons(
                                &[Some(welzl(vec))],
                                self.typ.clone(),
                            )
                            .finish(),
                        ),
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
        self.inner.state()
    }

    fn merge_batch(&mut self, states: &[ArrayRef]) -> DFResult<()> {
        self.inner.merge_batch(states)
    }
}
