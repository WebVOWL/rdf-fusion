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
use geo::algorithm::unary_union;
use geo::{Geometry, MultiPolygon};
use geo_traits::to_geo::ToGeoGeometry;
use geoarrow::array::Geometry as ArrowGeometry;
use geoarrow::array::{GeoArrowArrayAccessor, GeometryArray, MultiPolygonBuilder};
use geoarrow::datatypes::{Dimension, MultiPolygonType};
use itertools::izip;
use rdf_fusion_common::DFResult;
use rdf_fusion_encoding::RdfFusionEncodings;
use rdf_fusion_encoding::typed_family::{
    DowncastTypedFamilyArray, FamilyArray, TypedFamily,
};
use rdf_fusion_encoding::{TermEncoding, typed_family::TypedFamilyEncodingRef};
use std::iter::once;
use std::sync::Arc;

use crate::aggregate::SpatialAggregate;
use crate::constants::crs::WEB_MERCATOR;
use crate::encoding::{GeometryFamily, GeometryFamilyArray};
use crate::util::create_scalar_from_geometry_array;
use crate::util::projections::to_wm;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UnionUDAF {
    encoding: TypedFamilyEncodingRef,
    name: String,
    signature: Signature,
    typ: MultiPolygonType,
}

impl UnionUDAF {
    pub fn new(encoding: RdfFusionEncodings) -> Self {
        let family = encoding.typed_family();
        Self {
            encoding: Arc::clone(family),
            name: SpatialAggregate::Union.to_string(),
            signature: Signature::exact(
                vec![family.data_type().clone()],
                Volatility::Immutable,
            ),
            typ: MultiPolygonType::new(Dimension::XY, Default::default()),
        }
    }
}

impl AggregateUDFImpl for UnionUDAF {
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
        Ok(vec![Arc::new(Field::new(
            format_state_name(args.name, "union"),
            self.encoding.data_type().clone(),
            true,
        ))])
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
                    let multipolygons = izip!(
                        geo_family_array.geometries().iter(),
                        geo_family_array.crs_iter()
                    )
                    .map(|p| match p {
                        (Some(Ok(ArrowGeometry::Polygon(p))), crs) => {
                            p.try_to_geometry().map(|g| to_wm(g, crs))
                        }
                        (Some(Ok(ArrowGeometry::MultiPolygon(mp))), crs) => {
                            mp.try_to_geometry().map(|g| to_wm(g, crs))
                        }
                        _ => None,
                    })
                    .filter_map(|opt_res| {
                        opt_res.map(|res| {
                            res.map(|g| match g {
                                Geometry::Polygon(p) => MultiPolygon::from(p),
                                Geometry::MultiPolygon(mp) => mp,
                                _ => panic!("Expected Polygon or MultiPolygon"),
                            })
                        })
                    })
                    .collect::<DFResult<Vec<_>>>()?;
                    // We pass the existing union to unary_union in addition to the new MultiPolygons,
                    // which allows this function to be called by both update_batch and merge_batch.
                    // TODO: Consider if the user should be responsible for a correct winding order or if RDF Fusion is.
                    self.union =
                        unary_union(once(&self.union).chain(multipolygons.iter()));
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
            StringArray::from(vec![WEB_MERCATOR]),
            &self.encoding,
        )?])
    }

    fn merge_batch(&mut self, states: &[ArrayRef]) -> DFResult<()> {
        self.acc_union(&states[0], true)
    }
}
#[cfg(test)]
mod tests {
    use datafusion::arrow::array::{Array, ArrayRef, RecordBatch, StringArray};
    use datafusion::arrow::datatypes::{Field, Schema};
    use datafusion::datasource::MemTable;
    use datafusion::logical_expr::col;
    use datafusion::physical_plan::displayable;
    use datafusion::prelude::SessionContext;
    use rdf_fusion_encoding::EncodingArray;
    use rdf_fusion_encoding::plain_term::PlainTermArray;
    use rdf_fusion_encoding::typed_family::TypedFamilyEncodingRef;
    use std::sync::Arc;

    use crate::aggregate::geo_union_udaf;
    use crate::constants::GEO_WKT_LITERAL;
    use crate::test_utils::create_default_encodings;

    fn wkt_literals(encoding: &TypedFamilyEncodingRef, values: &[&str]) -> ArrayRef {
        let input = PlainTermArray::try_new_literals(
            StringArray::from(values.to_vec()),
            StringArray::from(vec![GEO_WKT_LITERAL; values.len()]),
            StringArray::new_null(values.len()),
            None,
        )
        .unwrap();
        encoding
            .cast_from_plain_term_array(&input)
            .unwrap()
            .into_array_ref()
    }

    #[tokio::test]
    async fn test_union_with_separate_partial_and_final_phases() {
        let encodings = create_default_encodings();
        let encoding = Arc::clone(encodings.typed_family());

        let left = wkt_literals(&encoding, &["POLYGON((0 0, 0 4, 4 4, 4 0, 0 0))"]);
        let right = wkt_literals(&encoding, &["POLYGON((4 0, 4 4, 8 4, 8 0, 4 0))"]);
        let schema = Arc::new(Schema::new(vec![Field::new(
            "g",
            left.data_type().clone(),
            true,
        )]));
        let partitions = [left, right]
            .into_iter()
            .map(|array| {
                vec![RecordBatch::try_new(Arc::clone(&schema), vec![array]).unwrap()]
            })
            .collect();
        let table = MemTable::try_new(schema, partitions).unwrap();

        let df = SessionContext::new()
            .read_table(Arc::new(table))
            .unwrap()
            .aggregate(vec![], vec![geo_union_udaf(encodings).call(vec![col("g")])])
            .unwrap();

        let plan = df.clone().create_physical_plan().await.unwrap();
        let plan = displayable(plan.as_ref()).indent(true).to_string();
        assert!(plan.contains("mode=Partial"), "{plan}");

        let batches = df.collect().await.unwrap();
        assert_eq!(batches.iter().map(|b| b.num_rows()).sum::<usize>(), 1);
    }
}
