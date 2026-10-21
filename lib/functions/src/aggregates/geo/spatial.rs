use datafusion::arrow::array::ArrayRef;
use datafusion::arrow::compute::concat;
use datafusion::arrow::datatypes::FieldRef;
use datafusion::common::exec_err;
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
use geo::algorithm::unary_union;
use geo::orient::Direction;
use geo::{MultiPolygon, Orient};
use geo_traits::to_geo::ToGeoMultiPolygon;
use geoarrow::array::{
    GeoArrowArray, GeoArrowArrayAccessor, GeometryArray, IntoArrow, MultiPolygonArray,
    MultiPolygonBuilder,
};
use geoarrow::datatypes::{Dimension, MultiPolygonType};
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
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
                "http://www.opengis.net/def/function/geosparql/aggBoundingBox"
            }
            Self::BoundingCircle => {
                "http://www.opengis.net/def/function/geosparql/aggBoundingCircle"
            }
            Self::Centroid => "http://www.opengis.net/def/function/geosparql/aggCentroid",
            Self::ConcaveHull => {
                "http://www.opengis.net/def/function/geosparql/aggConcaveHull"
            }
            Self::ConvexHull => {
                "http://www.opengis.net/def/function/geosparql/aggConvexHull"
            }
            Self::Union => "http://www.opengis.net/def/function/geosparql/aggUnion",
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
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SpatialUDAF {
    encoding: TypedFamilyEncodingRef,
    name: String,
    signature: Signature,
    typ: MultiPolygonType,
}

impl SpatialUDAF {
    pub fn new(encoding: TypedFamilyEncodingRef) -> Self {
        let data_type = encoding.data_type().clone();
        Self {
            encoding,
            name: SpatialAggregate::Union.to_string(),
            signature: Signature::exact(vec![data_type.clone()], Volatility::Immutable),
            typ: MultiPolygonType::new(Dimension::XY, Default::default()), //TODO: Capture metadata!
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
        Ok(Box::new(UnionAccumulator::new(
            Arc::clone(&self.encoding),
            self.typ.clone(),
        )))
    }

    fn state_fields(&self, args: StateFieldsArgs) -> DFResult<Vec<FieldRef>> {
        let field = self
            .typ
            .to_field(format_state_name(args.name, "multipolygon"), false);
        Ok(vec![Arc::new(field)])
    }
}

#[derive(Debug)]
pub(crate) struct UnionAccumulator {
    union: MultiPolygon,
    encoding: TypedFamilyEncodingRef,
    typ: MultiPolygonType,
}

impl UnionAccumulator {
    /// Creates a new [`UnionAccumulator`].
    pub fn new(encoding: TypedFamilyEncodingRef, typ: MultiPolygonType) -> Self {
        UnionAccumulator {
            union: MultiPolygon::empty(),
            encoding,
            typ,
        }
    }
    fn acc_union(&mut self, values: &ArrayRef, ignore_nulls: bool) -> DFResult<()> {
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
                    let geo_family_array =
                        GeometryFamilyArray::from_array_unchecked(array);
                    let geo_array = geo_family_array.geometries();

                    let mut builder = MultiPolygonBuilder::new(self.typ.clone());
                    let polygon_arr = geo_array.polygon_child(self.typ.dimension());
                    for i in 0..polygon_arr.len() {
                        let polygon = polygon_arr
                            .value(i)
                            .or_else(|err| exec_err!("{}", err.to_string()))?;
                        builder
                            .push_polygon(Some(&polygon))
                            .or_else(|err| exec_err!("{}", err.to_string()))?;
                    }
                    let polygons = builder.finish();

                    let multipolygons =
                        geo_array.multi_polygon_child(self.typ.dimension());

                    // GeoArrow arrays are immutable but we would like to pass all MultiPolygons to unary_union at once,
                    // so we merge the arrays through Arrow and then restore the extension type
                    let arrow_array = concat(&[
                        polygons.to_array_ref().as_ref(),
                        multipolygons.to_array_ref().as_ref(),
                    ])?;
                    let merged = MultiPolygonArray::try_from((
                        arrow_array.as_ref(),
                        multipolygons.extension_type().clone(),
                    ))
                    .or_else(|err| exec_err!("{}", err.to_string()))?;

                    // With the arrays merged we filter out invalid values and turn the valid ones into geo::MultiPolygons.
                    // The panic! should never be reached since we filter out anything that would match its pattern.
                    let geo_polygons = merged
                        .iter()
                        .filter(|x| x.as_ref().is_some_and(|x| x.is_ok()))
                        .map(|x| match x {
                            Some(Ok(y)) => {
                                // TODO: Consider if the user should be responsible for a correct winding order or if RDF Fusion is.
                                y.to_multi_polygon().orient(Direction::Default)
                            }
                            _ => panic!("Argument was not Some(Ok(_))"),
                        })
                        .collect::<Vec<_>>();

                    // We pass the existing union to unary_union in addition to the new MultiPolygons,
                    // which allows this function to be called by both update_batch and merge_batch.
                    self.union =
                        unary_union(once(&self.union).chain(geo_polygons.iter()));
                }
                _ => exec_err!("Geometric union encountered non-geometric value")?,
            }
        }
        Ok(())
    }
}

impl Accumulator for UnionAccumulator {
    fn update_batch(&mut self, values: &[ArrayRef]) -> DFResult<()> {
        self.acc_union(&values[0], true)
    }

    fn evaluate(&mut self) -> DFResult<ScalarValue> {
        Ok(self.state()?[0].clone())
    }

    fn size(&self) -> usize {
        size_of_val(self)
    }

    fn state(&mut self) -> DFResult<Vec<ScalarValue>> {
        let mut builder: MultiPolygonBuilder = MultiPolygonBuilder::new(self.typ.clone());
        builder
            .push_multi_polygon(Some(&self.union))
            .or_else(|err| exec_err!("{}", err.to_string()))?;
        let arr: GeometryArray = builder.finish().into();
        Ok(vec![create_scalar_from_geometry_array(
            arr,
            &self.encoding,
        )?])
    }

    fn merge_batch(&mut self, states: &[ArrayRef]) -> DFResult<()> {
        self.acc_union(&states[0], true)
    }
}

pub fn geo_union_udaf(encoding: TypedFamilyEncodingRef) -> AggregateUDF {
    AggregateUDF::new_from_impl(SpatialUDAF::new(encoding))
}
