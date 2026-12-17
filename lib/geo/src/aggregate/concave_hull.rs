use datafusion::arrow::array::{ArrayRef, StringArray};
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
use geo::{ConcaveHull, CoordsIter, MultiPoint, Point};
use geo_traits::to_geo::ToGeoGeometry;
use geoarrow::array::{
    GeoArrowArrayAccessor, GeometryArray, GeometryBuilder, MultiPointBuilder,
};
use geoarrow::datatypes::{Dimension, GeometryType, MultiPointType, PolygonType};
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
pub struct ConcaveHullUDAF {
    encoding: TypedFamilyEncodingRef,
    name: String,
    signature: Signature,
    typ: PolygonType,
}

impl ConcaveHullUDAF {
    pub fn new(encoding: RdfFusionEncodings) -> Self {
        let family = encoding.typed_family();
        Self {
            encoding: Arc::clone(family),
            name: SpatialAggregate::ConcaveHull.to_string(),
            signature: Signature::exact(
                vec![family.data_type().clone()],
                Volatility::Immutable,
            ),
            typ: PolygonType::new(Dimension::XY, Default::default()),
        }
    }
}

impl AggregateUDFImpl for ConcaveHullUDAF {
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
        Ok(Box::new(ConcaveHullAccumulator::new(
            Arc::clone(&self.encoding),
            self.typ.clone(),
        )))
    }

    fn state_fields(&self, args: StateFieldsArgs) -> DFResult<Vec<FieldRef>> {
        Ok(vec![Arc::new(Field::new(
            format_state_name(args.name, "multipoint"),
            self.encoding.data_type().clone(),
            true,
        ))])
    }
}

#[derive(Debug)]
pub(crate) struct ConcaveHullAccumulator {
    encoding: TypedFamilyEncodingRef,
    typ: PolygonType,
    mp: MultiPoint,
}

impl ConcaveHullAccumulator {
    /// Creates a new [`ConcaveHullAccumulator`].
    pub fn new(encoding: TypedFamilyEncodingRef, typ: PolygonType) -> Self {
        Self {
            encoding,
            typ,
            mp: MultiPoint::empty(),
        }
    }

    fn acc_mp(&mut self, values: &ArrayRef, ignore_nulls: bool) -> DFResult<()> {
        let arr = self.encoding.try_new_array(Arc::clone(values))?;
        let typed_arrays = arr.non_empty_children();
        for child in typed_arrays {
            match child.as_downcast_array() {
                DowncastTypedFamilyArray::Null(_) if ignore_nulls => continue,
                DowncastTypedFamilyArray::Null(_) => {
                    exec_err!(
                        "Geometric hull encountered Null value with ignore_nulls = false"
                    )?;
                }
                DowncastTypedFamilyArray::Extension(GeometryFamily::FAMILY_ID, array) => {
                    let geo_family_arr = GeometryFamilyArray::from_array_unchecked(array);
                    self.mp.0.extend(
                        geo_family_arr
                            .geometries()
                            .iter()
                            .zip(geo_family_arr.crs_iter())
                            .filter_map(|p| match p {
                                (Some(Ok(g)), crs) => Some((g.try_to_geometry()?, crs)),
                                _ => None,
                            })
                            .map(|(g, crs)| to_wm(g, crs))
                            .collect::<DFResult<Vec<_>>>()?
                            .iter()
                            .flat_map(|g| g.coords_iter().map(Point::from)),
                    );
                }
                _ => exec_err!("Geometric hull encountered non-geometric value")?,
            }
        }
        Ok(())
    }
}

/// Sorts the points and removes duplicates. The concave hull breaks ties by the order of the
/// points, and the rows arrive in no particular order, so sorting makes the hull deterministic.
fn sort_and_dedup(points: &mut Vec<Point>) {
    // Adding 0.0 turns -0.0 into 0.0. Otherwise, `dedup` (for which they are equal) would keep
    // whichever comes first, and the hull could contain either.
    for point in points.iter_mut() {
        point.0.x += 0.0;
        point.0.y += 0.0;
    }
    points.sort_unstable_by(|a, b| a.x().total_cmp(&b.x()).then(a.y().total_cmp(&b.y())));
    points.dedup();
}

impl Accumulator for ConcaveHullAccumulator {
    fn update_batch(&mut self, values: &[ArrayRef]) -> DFResult<()> {
        self.acc_mp(&values[0], true)
    }

    fn evaluate(&mut self) -> DFResult<ScalarValue> {
        sort_and_dedup(&mut self.mp.0);
        let arr = GeometryBuilder::from_nullable_geometries(
            &[self.mp.concave_hull().try_to_geometry()],
            GeometryType::new(Default::default()),
        )
        .or_else(|err| exec_err!("{err}"))?
        .finish();
        create_scalar_from_geometry_array(
            arr,
            StringArray::from(vec![WEB_MERCATOR]),
            &self.encoding,
        )
    }

    fn size(&self) -> usize {
        size_of_val(self)
    }

    fn state(&mut self) -> DFResult<Vec<ScalarValue>> {
        sort_and_dedup(&mut self.mp.0);
        let mut builder = MultiPointBuilder::new(MultiPointType::new(
            self.typ.dimension(),
            Default::default(),
        ));
        builder
            .push_multi_point(Some(&self.mp))
            .or_else(|err| exec_err!("{}", err.to_string()))?;
        let arr: GeometryArray = builder.finish().into();
        Ok(vec![create_scalar_from_geometry_array(
            arr,
            StringArray::from(vec![WEB_MERCATOR]),
            &self.encoding,
        )?])
    }

    fn merge_batch(&mut self, states: &[ArrayRef]) -> DFResult<()> {
        self.acc_mp(&states[0], true)
    }
}

#[cfg(test)]
mod tests {
    use geo::{Point, point};

    use super::sort_and_dedup;

    #[test]
    fn sort_and_dedup_turns_negative_zero_into_zero() {
        let mut points = vec![
            point!(x: -0.0, y: 5.0),
            point!(x: -0.0, y: 7.0),
            point!(x: 0.0, y: 5.0),
        ];
        sort_and_dedup(&mut points);
        // `==` considers -0.0 and 0.0 equal, so the bits are compared.
        let bits = |p: &Point| (p.x().to_bits(), p.y().to_bits());
        assert_eq!(
            points.iter().map(bits).collect::<Vec<_>>(),
            [point!(x: 0.0, y: 5.0), point!(x: 0.0, y: 7.0)]
                .iter()
                .map(bits)
                .collect::<Vec<_>>()
        );
    }
}
