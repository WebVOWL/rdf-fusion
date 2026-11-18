use crate::scalar::extension_helpers::modular::ModularScalarUDF;
use crate::scalar::geo::uom::as_length;
use crate::scalar::{
    extension_helpers::modular::ModularUDFTrait,
    geo::non_topological::{non_topological::NonTopological, results_to_geo_family_arr},
};
use datafusion::logical_expr::ScalarUDF;
use geo::{Buffer as GeoBuffer, Geometry};
use geo_traits::to_geo::ToGeoGeometry;
use geoarrow::array::GeoArrowArrayAccessor;
use itertools::izip;
use rdf_fusion_common::{AResult, DFResult, Numeric};
use rdf_fusion_encoding::RdfFusionEncodings;
use rdf_fusion_encoding::typed_family::{
    DowncastTypedFamilyArray, FamilyArray, GeometryFamilyArray, IriFamilyArray,
    TypedFamily, TypedFamilyArray, TypedFamilyEncodingRef,
};
use rdf_fusion_encoding::typed_family::{GeometryFamily, NumericFamilyArray};
use std::fmt::{Debug, Display, Formatter};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct MetricBuffer {}
impl Display for MetricBuffer {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(&NonTopological::MetricBuffer.to_string())
    }
}

impl ModularUDFTrait for MetricBuffer {
    const ARITY: usize = 2;
    type DowncastArgs = (GeometryFamilyArray, NumericFamilyArray);
    type Args<'a> = Option<(Geometry, f64)>;
    type Return = Option<Geometry>;

    fn get_closure(&self) -> impl Fn(Self::Args<'_>) -> Self::Return + '_ {
        |args| args.and_then(|(g, d)| g.buffer(d).try_to_geometry())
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

    fn make_args(
        downcast_args: &Self::DowncastArgs,
    ) -> impl Iterator<Item = Self::Args<'_>> {
        let (lhs, rhs) = downcast_args;
        lhs.geometries().iter().zip(0..rhs.len()).map(|p| match p {
            (Some(Ok(g)), u) => g.try_to_geometry().and_then(|g| {
                rhs.get_numeric_opt(u).and_then(|n| {
                    Some(match n {
                        Numeric::Int(i) => (g, Into::<i32>::into(i) as f64),
                        Numeric::Integer(i) => (g, Into::<i64>::into(i) as f64),
                        Numeric::Float(f) => (g, f.into()),
                        Numeric::Double(d) => (g, d.into()),
                        _ => None?,
                    })
                })
            }),
            _ => None,
        })
    }

    fn results_to_tf(
        results: Vec<Self::Return>,
        tf_encoding: &TypedFamilyEncodingRef,
    ) -> AResult<TypedFamilyArray> {
        results_to_geo_family_arr(results, tf_encoding)
    }
}

pub fn geo_metric_buffer_udf(encodings: RdfFusionEncodings) -> DFResult<ScalarUDF> {
    Ok(ScalarUDF::new_from_impl(ModularScalarUDF::new(
        encodings.clone(),
        MetricBuffer {},
    )))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Buffer {}
impl Display for Buffer {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(&NonTopological::Buffer.to_string())
    }
}

impl ModularUDFTrait for Buffer {
    const ARITY: usize = 3;
    type DowncastArgs = (GeometryFamilyArray, NumericFamilyArray, IriFamilyArray);
    type Args<'a> = Option<(Geometry, f64, &'a str)>;
    type Return = DFResult<Option<Geometry>>;

    fn get_closure(&self) -> impl Fn(Self::Args<'_>) -> Self::Return + '_ {
        |args| {
            args.map(|(g, d, uom)| {
                as_length(d, uom).map(|d| {
                    g.buffer(d.get::<uom::si::length::meter>())
                        .try_to_geometry()
                })
            })
            .unwrap_or_else(|| Ok(None))
        }
    }

    fn get_downcast_args(
        downcasts: Vec<DowncastTypedFamilyArray>,
    ) -> Option<Self::DowncastArgs> {
        match (&downcasts[0], &downcasts[1], &downcasts[2]) {
            (
                DowncastTypedFamilyArray::Extension(GeometryFamily::FAMILY_ID, lhs_array),
                DowncastTypedFamilyArray::Numeric(rhs_array),
                DowncastTypedFamilyArray::Iri(uom_array),
            ) => Some((
                GeometryFamilyArray::from_array_unchecked(Arc::clone(lhs_array)),
                rhs_array.clone(),
                uom_array.clone(),
            )),
            _ => None,
        }
    }

    fn make_args(
        downcast_args: &Self::DowncastArgs,
    ) -> impl Iterator<Item = Self::Args<'_>> {
        let (lhs, rhs, uom) = downcast_args;
        izip!(lhs.geometries().iter(), 0..rhs.len(), uom.inner().iter()).map(
            |t| match t {
                (Some(Ok(g)), u, Some(uom)) => g.try_to_geometry().and_then(|g| {
                    rhs.get_numeric_opt(u).and_then(|n| {
                        Some(match n {
                            Numeric::Int(i) => (g, Into::<i32>::into(i) as f64, uom),
                            Numeric::Integer(i) => (g, Into::<i64>::into(i) as f64, uom),
                            Numeric::Float(f) => (g, f.into(), uom),
                            Numeric::Double(d) => (g, d.into(), uom),
                            _ => None?,
                        })
                    })
                }),
                _ => None,
            },
        )
    }

    fn results_to_tf(
        results: Vec<Self::Return>,
        tf_encoding: &TypedFamilyEncodingRef,
    ) -> AResult<TypedFamilyArray> {
        results_to_geo_family_arr(
            results.into_iter().collect::<DFResult<_>>()?,
            tf_encoding,
        )
    }
}

pub fn geo_buffer_udf(encodings: RdfFusionEncodings) -> DFResult<ScalarUDF> {
    Ok(ScalarUDF::new_from_impl(ModularScalarUDF::new(
        encodings.clone(),
        Buffer {},
    )))
}
