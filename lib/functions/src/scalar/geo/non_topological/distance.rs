use datafusion::logical_expr::ScalarUDF;
use geo::{Distance as GeoDistance, Euclidean, Geometry};
use geo_traits::to_geo::ToGeoGeometry;
use geoarrow::array::GeoArrowArrayAccessor;
use itertools::izip;
use rdf_fusion_common::{AResult, DFResult};
use rdf_fusion_encoding::RdfFusionEncodings;
use rdf_fusion_encoding::typed_family::{
    DowncastTypedFamilyArray, FamilyArray, GeometryFamily, GeometryFamilyArray,
    TypedFamily, TypedFamilyArray, TypedFamilyEncodingRef,
};
use rdf_fusion_encoding::typed_family::{IriFamilyArray, NumericFamilyArray};

use crate::scalar::extension_helpers::modular::ModularScalarUDF;
use crate::scalar::geo::non_topological::get_downcast_to_binary_geo_family_arr;
use crate::scalar::geo::projections::to_wm;
use crate::scalar::geo::uom::meters_to_uom;
use crate::scalar::{
    extension_helpers::modular::ModularUDFTrait,
    geo::non_topological::non_topological::NonTopological,
};
use std::fmt::{Debug, Display, Formatter};
use std::sync::Arc;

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
    type Args<'a> = Option<DFResult<(Geometry, Geometry)>>;
    type Return = Option<DFResult<f64>>;

    fn get_closure(&self) -> impl Fn(Self::Args<'_>) -> Self::Return + '_ {
        |args| args.map(|res| res.map(|(a, b)| Euclidean.distance(&a, &b)))
    }

    fn get_downcast_args(
        downcasts: Vec<DowncastTypedFamilyArray>,
    ) -> Option<Self::DowncastArgs> {
        get_downcast_to_binary_geo_family_arr(downcasts)
    }

    fn make_args(
        downcast_args: &Self::DowncastArgs,
    ) -> impl Iterator<Item = Self::Args<'_>> {
        let (lhs, rhs) = downcast_args;
        izip!(
            lhs.geometries().iter(),
            lhs.crs_array().iter(),
            rhs.geometries().iter(),
            rhs.crs_array().iter()
        )
        .map(|t| match t {
            (Some(Ok(x)), Some(crs_x), Some(Ok(y)), Some(crs_y)) => {
                x.try_to_geometry().and_then(|x| {
                    y.try_to_geometry()
                        .map(|y| Ok((to_wm(x, crs_x)?, to_wm(y, crs_y)?)))
                })
            }
            _ => None,
        })
    }

    fn results_to_tf(
        results: Vec<Self::Return>,
        tf_encoding: &TypedFamilyEncodingRef,
    ) -> AResult<TypedFamilyArray> {
        tf_encoding.create_array_from_family(NumericFamilyArray::new_doubles(
            results
                .into_iter()
                .map(|opt_res| opt_res.transpose())
                .collect::<DFResult<_>>()?,
        ))
    }
}

pub fn geo_metric_distance_udf(encodings: RdfFusionEncodings) -> DFResult<ScalarUDF> {
    Ok(ScalarUDF::new_from_impl(ModularScalarUDF::new(
        encodings.clone(),
        MetricDistance {},
    )))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Distance {}
impl Display for Distance {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(&NonTopological::Distance.to_string())
    }
}

impl ModularUDFTrait for Distance {
    const ARITY: usize = 3;
    type DowncastArgs = (GeometryFamilyArray, GeometryFamilyArray, IriFamilyArray);
    type Args<'a> = Option<DFResult<(Geometry, Geometry, &'a str)>>;
    type Return = Option<DFResult<f64>>;

    fn get_closure(&self) -> impl Fn(Self::Args<'_>) -> Self::Return + '_ {
        |args| {
            args.map(|res| {
                res.and_then(|(a, b, uom)| meters_to_uom(Euclidean.distance(&a, &b), uom))
            })
        }
    }

    fn get_downcast_args(
        downcasts: Vec<DowncastTypedFamilyArray>,
    ) -> Option<Self::DowncastArgs> {
        match (&downcasts[0], &downcasts[1], &downcasts[2]) {
            (
                DowncastTypedFamilyArray::Extension(GeometryFamily::FAMILY_ID, lhs_array),
                DowncastTypedFamilyArray::Extension(GeometryFamily::FAMILY_ID, rhs_array),
                DowncastTypedFamilyArray::Iri(uom_array),
            ) => Some((
                GeometryFamilyArray::from_array_unchecked(Arc::clone(lhs_array)),
                GeometryFamilyArray::from_array_unchecked(Arc::clone(rhs_array)),
                uom_array.clone(),
            )),
            _ => None,
        }
    }

    fn make_args(
        downcast_args: &Self::DowncastArgs,
    ) -> impl Iterator<Item = Self::Args<'_>> {
        let (lhs, rhs, uom) = downcast_args;
        izip!(
            lhs.geometries().iter(),
            lhs.crs_array().iter(),
            rhs.geometries().iter(),
            rhs.crs_array().iter(),
            uom.inner().iter()
        )
        .map(|t| match t {
            (Some(Ok(x)), Some(crs_x), Some(Ok(y)), Some(crs_y), Some(uom)) => {
                x.try_to_geometry().and_then(|x| {
                    y.try_to_geometry()
                        .map(|y| Ok((to_wm(x, crs_x)?, to_wm(y, crs_y)?, uom)))
                })
            }
            _ => None,
        })
    }

    fn results_to_tf(
        results: Vec<Self::Return>,
        tf_encoding: &TypedFamilyEncodingRef,
    ) -> AResult<TypedFamilyArray> {
        tf_encoding.create_array_from_family(NumericFamilyArray::new_doubles(
            results
                .into_iter()
                .map(|opt_res| opt_res.transpose())
                .collect::<DFResult<_>>()?,
        ))
    }
}

pub fn geo_distance_udf(encodings: RdfFusionEncodings) -> DFResult<ScalarUDF> {
    Ok(ScalarUDF::new_from_impl(ModularScalarUDF::new(
        encodings.clone(),
        Distance {},
    )))
}
