use datafusion::logical_expr::ScalarUDF;
use geo::{Distance, Euclidean, Geometry};
use rdf_fusion_common::{AResult, DFResult};
use rdf_fusion_encoding::RdfFusionEncodings;
use rdf_fusion_encoding::typed_family::NumericFamilyArray;
use rdf_fusion_encoding::typed_family::{
    DowncastTypedFamilyArray, GeometryFamilyArray, TypedFamilyArray,
    TypedFamilyEncodingRef,
};

use crate::scalar::extension_helpers::modular::ModularScalarUDF;
use crate::scalar::geo::non_topological::{
    get_downcast_to_binary_geo_family_arr, make_binary_geometry_args,
};
use crate::scalar::{
    extension_helpers::modular::ModularUDFTrait,
    geo::non_topological::non_topological::NonTopological,
};
use std::fmt::{Debug, Display, Formatter};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct MetricDistance {}
impl Display for MetricDistance {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(&NonTopological::MetricDistance.to_string())
    }
}

impl ModularUDFTrait for MetricDistance {
    const ARITY: usize = 2;
    type DowncastArgs = (GeometryFamilyArray, GeometryFamilyArray);
    type Args<'a> = Option<(Geometry, Geometry)>;
    type Return = Option<f64>;

    fn get_closure(&self) -> impl Fn(Self::Args<'_>) -> Self::Return + '_ {
        |args| args.map(|(a, b)| Euclidean.distance(&a, &b))
    }

    fn get_downcast_args(
        downcasts: Vec<DowncastTypedFamilyArray>,
    ) -> Option<Self::DowncastArgs> {
        get_downcast_to_binary_geo_family_arr(downcasts)
    }

    fn make_args(
        downcast_args: &Self::DowncastArgs,
    ) -> impl Iterator<Item = Self::Args<'_>> {
        make_binary_geometry_args(downcast_args)
    }

    fn results_to_tf(
        results: Vec<Self::Return>,
        tf_encoding: &TypedFamilyEncodingRef,
    ) -> AResult<TypedFamilyArray> {
        tf_encoding
            .create_array_from_family(NumericFamilyArray::new_doubles(results.into()))
    }
}

pub fn geo_metric_distance_udf(encodings: RdfFusionEncodings) -> DFResult<ScalarUDF> {
    Ok(ScalarUDF::new_from_impl(ModularScalarUDF::new(
        encodings.clone(),
        MetricDistance {},
    )))
}
