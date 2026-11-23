use datafusion::arrow::array::ArrayRef;
use datafusion::arrow::datatypes::{Field, FieldRef};
use datafusion::common::exec_err;
use datafusion::logical_expr::function::StateFieldsArgs;
use datafusion::logical_expr::utils::format_state_name;
use datafusion::scalar::ScalarValue;
use datafusion::{
    arrow::datatypes::DataType,
    logical_expr::{
        Accumulator, AggregateUDFImpl, Signature, Volatility, function::AccumulatorArgs,
    },
};
use geo::{ConcaveHull, ConvexHull, CoordsIter, GeometryCollection, MultiPoint, Polygon};
use geo_traits::to_geo::ToGeoGeometry;
use geoarrow::array::{GeoArrowArrayAccessor, GeometryArray, PolygonBuilder};
use geoarrow::datatypes::{Dimension, PolygonType};
use rdf_fusion_common::DFResult;
use rdf_fusion_encoding::typed_family::{
    DowncastTypedFamilyArray, FamilyArray, GeometryFamily, GeometryFamilyArray,
    TypedFamily,
};
use rdf_fusion_encoding::{TermEncoding, typed_family::TypedFamilyEncodingRef};
use std::fmt::{Display, Formatter};
use std::iter::once;
use std::sync::Arc;

use crate::aggregates::geo::create_scalar_from_geometry_array;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Copy)]
pub enum Hull {
    Convex,
    Concave,
}

impl Display for Hull {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            Self::Convex => "http://www.opengis.net/def/function/geosparql/aggConvexHull",
            Self::Concave => {
                "http://www.opengis.net/def/function/geosparql/aggConcaveHull"
            }
        };
        f.write_str(name)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct HullUDAF {
    encoding: TypedFamilyEncodingRef,
    name: String,
    signature: Signature,
    typ: PolygonType,
    op: Hull,
}

impl HullUDAF {
    pub fn new(encoding: TypedFamilyEncodingRef, op: Hull) -> Self {
        let data_type = encoding.data_type().clone();
        Self {
            encoding,
            name: op.to_string(),
            signature: Signature::exact(vec![data_type.clone()], Volatility::Immutable),
            typ: PolygonType::new(Dimension::XY, Default::default()),
            op,
        }
    }
}

impl AggregateUDFImpl for HullUDAF {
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
        Ok(Box::new(HullAccumulator::new(
            Arc::clone(&self.encoding),
            self.typ.clone(),
            self.op,
        )))
    }

    fn state_fields(&self, args: StateFieldsArgs) -> DFResult<Vec<FieldRef>> {
        Ok(vec![Arc::new(Field::new(
            format_state_name(args.name, "hull"),
            self.encoding.data_type().clone(),
            true,
        ))])
    }
}

#[derive(Debug)]
pub(crate) struct HullAccumulator {
    hull: Polygon,
    encoding: TypedFamilyEncodingRef,
    typ: PolygonType,
    op: Hull,
}

impl HullAccumulator {
    /// Creates a new [`HullAccumulator`].
    pub fn new(encoding: TypedFamilyEncodingRef, typ: PolygonType, op: Hull) -> Self {
        HullAccumulator {
            hull: Polygon::empty(),
            encoding,
            typ,
            op,
        }
    }

    fn acc_hull(&mut self, values: &ArrayRef, ignore_nulls: bool) -> DFResult<()> {
        let arr = self.encoding.try_new_array(Arc::clone(values))?;
        let typed_arrays = arr.non_empty_children();
        for child in typed_arrays {
            match child.as_downcast_array() {
                DowncastTypedFamilyArray::Null(_) if ignore_nulls => continue,
                DowncastTypedFamilyArray::Null(_) => {
                    exec_err!(
                        "Geometric union encountered Null value with ignore_nulls = false"
                    )?;
                }
                DowncastTypedFamilyArray::Extension(GeometryFamily::FAMILY_ID, array) => {
                    let geo_family_arr = GeometryFamilyArray::from_array_unchecked(array);
                    let gc = GeometryCollection::from(
                        geo_family_arr
                            .geometries()
                            .iter()
                            .filter_map(|opt_res| {
                                opt_res.and_then(|res| {
                                    res.map(|g| g.try_to_geometry())
                                        .or_else(|err| exec_err!("{err}"))
                                        .transpose()
                                })
                            })
                            .chain(once(Ok(self.hull.to_geometry())))
                            .collect::<DFResult<Vec<_>>>()?,
                    );

                    self.hull = match self.op {
                        Hull::Convex => gc.convex_hull(),
                        Hull::Concave => {
                            MultiPoint::from_iter(gc.coords_iter()).concave_hull()
                        }
                    };
                }
                _ => exec_err!("Geometric hull encountered non-geometric value")?,
            }
        }
        Ok(())
    }
}

impl Accumulator for HullAccumulator {
    fn update_batch(&mut self, values: &[ArrayRef]) -> DFResult<()> {
        self.acc_hull(&values[0], true)
    }

    fn evaluate(&mut self) -> DFResult<ScalarValue> {
        Ok(self.state()?[0].clone())
    }

    fn size(&self) -> usize {
        size_of_val(self)
    }

    fn state(&mut self) -> DFResult<Vec<ScalarValue>> {
        let mut builder: PolygonBuilder = PolygonBuilder::new(self.typ.clone());
        builder
            .push_polygon(Some(&self.hull))
            .or_else(|err| exec_err!("{}", err.to_string()))?;
        let arr: GeometryArray = builder.finish().into();
        Ok(vec![create_scalar_from_geometry_array(
            arr,
            &self.encoding,
        )?])
    }

    fn merge_batch(&mut self, states: &[ArrayRef]) -> DFResult<()> {
        self.acc_hull(&states[0], true)
    }
}
