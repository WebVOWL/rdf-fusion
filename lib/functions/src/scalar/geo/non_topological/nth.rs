use crate::scalar::extension_helpers::modular::ModularScalarUDF;
use crate::scalar::extension_helpers::modular::ModularUDFTrait;
use crate::scalar::geo::non_topological::{
    non_topological::NonTopological, results_to_geo_family_arr,
};
use datafusion::arrow::datatypes::ArrowNativeType;
use datafusion::logical_expr::ScalarUDF;
use geo::Geometry;
use geo_traits::to_geo::ToGeoGeometry;
use geoarrow::array::GeoArrowArrayAccessor;
use rdf_fusion_common::{AResult, DFResult, Integer, Numeric};
use rdf_fusion_encoding::RdfFusionEncodings;
use rdf_fusion_encoding::typed_family::{
    DowncastTypedFamilyArray, FamilyArray, GeometryFamilyArray, TypedFamily,
    TypedFamilyArray, TypedFamilyEncodingRef,
};
use rdf_fusion_encoding::typed_family::{GeometryFamily, NumericFamilyArray};
use std::fmt::{Debug, Display, Formatter};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct GeometryN {}
impl Display for GeometryN {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(&NonTopological::GeometryN.to_string())
    }
}

impl ModularUDFTrait for GeometryN {
    const ARITY: usize = 2;
    type DowncastArgs = (GeometryFamilyArray, NumericFamilyArray);
    type Args<'a> = (Geometry, usize);
    type Return = Option<Geometry>;

    fn get_closure(&self) -> impl Fn(Self::Args<'_>) -> Self::Return + '_ {
        |(g, n)| match g {
            Geometry::GeometryCollection(g) => g.into_iter().nth(n),
            _ => None,
        }
    }

    fn get_downcast_args(
        downcasts: Vec<DowncastTypedFamilyArray>,
    ) -> Option<Self::DowncastArgs> {
        match (&downcasts[0], &downcasts[1]) {
            (
                DowncastTypedFamilyArray::Extension(GeometryFamily::FAMILY_ID, lhs_array),
                DowncastTypedFamilyArray::Numeric(rhs_array),
            ) => Some((
                GeometryFamilyArray::from_array_unchecked(Arc::clone(lhs_array)),
                rhs_array.clone(),
            )),
            _ => None,
        }
    }

    fn make_args(downcast_args: &Self::DowncastArgs) -> Option<Vec<Self::Args<'_>>> {
        let (lhs, rhs) = downcast_args;
        lhs.geometries()
            .iter()
            .zip(0..rhs.len())
            .map(|p| match p {
                (Some(Ok(g)), u) => g.try_to_geometry().and_then(|g| {
                    rhs.get_numeric_opt(u).and_then(|n| {
                        Some(match n {
                            // Indices may be given as i32 or i64
                            Numeric::Int(i) => (g, Integer::from(i).as_i64().as_usize()),
                            Numeric::Integer(i) => (g, i.as_i64().as_usize()),
                            _ => None?,
                        })
                    })
                }),
                _ => None,
            })
            .collect::<Option<Vec<Self::Args<'_>>>>()
    }

    fn results_to_tf(
        results: Vec<Self::Return>,
        tf_encoding: &TypedFamilyEncodingRef,
    ) -> AResult<TypedFamilyArray> {
        results_to_geo_family_arr(results, tf_encoding)
    }
}

pub fn geo_geometry_n_udf(encodings: RdfFusionEncodings) -> DFResult<ScalarUDF> {
    Ok(ScalarUDF::new_from_impl(ModularScalarUDF::new(
        encodings.clone(),
        GeometryN {},
    )))
}
