use geo::Geometry;
use geo_traits::to_geo::ToGeoGeometry;
use geoarrow::array::{
    GeoArrowArrayAccessor, Geometry as ArrowGeometry, GeometryBuilder,
};
use geoarrow::datatypes::GeometryType;
use itertools::izip;
use rdf_fusion_common::{AResult, DFResult};
use rdf_fusion_encoding::typed_family::{
    DowncastTypedFamilyArray, FamilyArray, TypedFamily, TypedFamilyArray,
    TypedFamilyEncodingRef,
};
use std::iter::FromIterator;
use std::sync::Arc;

use crate::encoding::{GeometryFamily, GeometryFamilyArray};
use crate::util::projections::{Model, from_wm, project_to_common, to_wm};

/// Turns a [Vec] of [DowncastTypedFamilyArray]s into a [GeometryFamilyArray], assuming its first
/// element is a [DowncastTypedFamilyArray::Extension] with the ID [GeometryFamily::FAMILY_ID].
pub fn get_downcast_to_geo_family_arr(
    downcasts: Vec<DowncastTypedFamilyArray>,
) -> Option<GeometryFamilyArray> {
    match downcasts[0] {
        DowncastTypedFamilyArray::Extension(GeometryFamily::FAMILY_ID, ref arg_array) => {
            Some(GeometryFamilyArray::from_array_unchecked(Arc::clone(
                arg_array,
            )))
        }
        _ => None,
    }
}
/// Turns a [Vec] of [DowncastTypedFamilyArray]s into a pair of [GeometryFamilyArray]s, assuming its first and second
/// elements are [DowncastTypedFamilyArray::Extension]s with the ID [GeometryFamily::FAMILY_ID].
pub fn get_downcast_to_binary_geo_family_arr(
    downcasts: Vec<DowncastTypedFamilyArray>,
) -> Option<(GeometryFamilyArray, GeometryFamilyArray)> {
    match (&downcasts[0], &downcasts[1]) {
        (
            DowncastTypedFamilyArray::Extension(GeometryFamily::FAMILY_ID, lhs_array),
            DowncastTypedFamilyArray::Extension(GeometryFamily::FAMILY_ID, rhs_array),
        ) => Some((
            GeometryFamilyArray::from_array_unchecked(Arc::clone(lhs_array)),
            GeometryFamilyArray::from_array_unchecked(Arc::clone(rhs_array)),
        )),
        _ => None,
    }
}
/// Collect the geometries from the given [GeometryFamilyArray]
/// into an [Iterator] yielding [geoarrow::array::Geometries](ArrowGeometry),
/// or [None] if a geometry is invalid.
pub fn make_unary_arrow_geometry_args(
    downcast_arg: &GeometryFamilyArray,
) -> impl Iterator<Item = Option<ArrowGeometry<'_>>> {
    downcast_arg.geometries().iter().map(|x| match x {
        Some(Ok(x)) => Some(x),
        _ => None,
    })
}

/// Collect the geometries from the given [GeometryFamilyArray]
/// into an [Iterator] yielding pairs of [geoarrow::array::Geometries](ArrowGeometry) and their CRSs,
/// or [None] if any geometry in a pair is empty or invalid.
pub fn make_unary_arrow_geometry_args_with_crs(
    downcast_arg: &GeometryFamilyArray,
) -> impl Iterator<Item = Option<(ArrowGeometry<'_>, &str)>> {
    downcast_arg
        .geometries()
        .iter()
        .zip(downcast_arg.crs_iter())
        .map(|p| match p {
            (Some(Ok(x)), crs) => Some((x, crs)),
            _ => None,
        })
}

/// Collect the geometries from the given [GeometryFamilyArray]
/// into an [Iterator] yielding [geo::Geometries](geo::Geometry) projected to a common CRS, and the [Model] for said CRS,
/// or [None] if a geometry is empty or invalid.
pub fn make_unary_geometry_model_args(
    downcast_arg: &GeometryFamilyArray,
) -> impl Iterator<Item = Option<DFResult<(Geometry, Model)>>> {
    downcast_arg
        .geometries()
        .iter()
        .zip(downcast_arg.crs_iter())
        .map(|p| match p {
            (Some(Ok(x)), crs) => x.try_to_geometry().map(|g| project_to_common(g, crs)),
            _ => None,
        })
}

/// Collect the geometries from the given [GeometryFamilyArray]
/// into an [Iterator] yielding pairs of [geo::Geometries](geo::Geometry) projected to [EPSG:3857](to_wm) and their original CRS,
/// or [None] if a geometry is empty or invalid.
pub fn make_unary_wm_geometry_args_with_crs(
    downcast_arg: &GeometryFamilyArray,
) -> impl Iterator<Item = Option<DFResult<(Geometry, &str)>>> {
    downcast_arg
        .geometries()
        .iter()
        .zip(downcast_arg.crs_iter())
        .map(|p| match p {
            (Some(Ok(x)), crs) => x.try_to_geometry().map(|g| Ok((to_wm(g, crs)?, crs))),
            _ => None,
        })
}

/// Collect pairs of geometries from the given [GeometryFamilyArrays](GeometryFamilyArray)
/// into an [Iterator] yielding pairs of [geo::Geometries](geo::Geometry) projected to [EPSG:3857](to_wm),
/// or [None] if any geometry in a pair is empty or invalid.
pub fn make_binary_wm_geometry_args(
    downcast_args: &(GeometryFamilyArray, GeometryFamilyArray),
) -> impl Iterator<Item = Option<DFResult<(Geometry, Geometry)>>> {
    let (lhs, rhs) = downcast_args;
    izip!(
        lhs.geometries().iter(),
        lhs.crs_iter(),
        rhs.geometries().iter(),
        rhs.crs_iter()
    )
    .map(|t| match t {
        (Some(Ok(x)), crs_x, Some(Ok(y)), crs_y) => x.try_to_geometry().and_then(|x| {
            y.try_to_geometry()
                .map(|y| Ok((to_wm(x, crs_x)?, to_wm(y, crs_y)?)))
        }),
        _ => None,
    })
}

/// Collect pairs of geometries from the given [GeometryFamilyArrays](GeometryFamilyArray)
/// into an [Iterator] yielding triples of [geo::Geometries](geo::Geometry) projected to [EPSG:3857](to_wm) and the original CRS of the first [geo::Geometry],
/// returning [None] if any geometries are empty or invalid.
pub fn make_binary_wm_geometry_args_with_crs(
    downcast_args: &(GeometryFamilyArray, GeometryFamilyArray),
) -> impl Iterator<Item = Option<DFResult<(Geometry, Geometry, &str)>>> {
    let (lhs, rhs) = downcast_args;
    izip!(
        lhs.geometries().iter(),
        lhs.crs_iter(),
        rhs.geometries().iter(),
        rhs.crs_iter(),
    )
    .map(|t| match t {
        (Some(Ok(x)), crs_x, Some(Ok(y)), crs_y) => x.try_to_geometry().and_then(|x| {
            y.try_to_geometry()
                .map(|y| Ok((to_wm(x, crs_x)?, to_wm(y, crs_y)?, crs_x)))
        }),
        _ => None,
    })
}

/// Turn a [Vec] of [Optional](Option) [Geometries](Geometry) projected to [EPSG:3857](to_wm) and their [CRSs](str)
/// into a [GeometryFamilyArray] using the given [TypedFamilyEncodingRef].
pub fn results_to_geo_family_arr(
    results: Vec<Option<(Geometry, &str)>>,
    tf_encoding: &TypedFamilyEncodingRef,
) -> AResult<TypedFamilyArray> {
    let (geoms, crss): (Vec<_>, Vec<_>) = results.into_iter().map(|p| p.unzip()).unzip();
    let builder = GeometryBuilder::from_nullable_geometries(
        geoms.as_slice(),
        GeometryType::new(Default::default()),
    )?;
    tf_encoding.create_array_from_family(GeometryFamilyArray::from((
        builder.finish(),
        crss.into(),
    )))
}

/// Given an [IntoIterator] of [Optional](Option) [DFResults](DFResult) collect its items into a [FromIterator] of [Options](Option)
/// or return a [DataFusionError](datafusion::error::DataFusionError) if any of the results are [Err].
///
/// For an example of use, see the implementation of [wm_results_to_geo_family_arr].
pub fn transpose_results<T, U, V>(results: U) -> DFResult<V>
where
    U: IntoIterator<Item = Option<DFResult<T>>>,
    V: FromIterator<Option<T>>,
{
    results
        .into_iter()
        .map(|opt_res: Option<DFResult<T>>| opt_res.transpose())
        .collect()
}

/// Turn an [Iterator] of [Optional](Option) [DFResults](DFResult) with [Geometries](Geometry) projected to [EPSG:3857](to_wm) and their [CRSs](str)
/// into a [GeometryFamilyArray] using the given [TypedFamilyEncodingRef].
pub fn wm_results_to_geo_family_arr<'a>(
    results: impl Iterator<Item = Option<DFResult<(Geometry, &'a str)>>>,
    tf_encoding: &TypedFamilyEncodingRef,
) -> AResult<TypedFamilyArray> {
    results_to_geo_family_arr(transpose_results(results_from_wm(results))?, tf_encoding)
}

/// Given an [Iterator] of [Optional](Option) [DFResults](DFResult) with [Geometries](Geometry) projected to [EPSG:3857](to_wm) and their [CRSs](str),
/// [project](from_wm) all the [Geometries](Geometry) to their [CRS](str).
pub fn results_from_wm<'a>(
    results: impl Iterator<Item = Option<DFResult<(Geometry, &'a str)>>>,
) -> impl Iterator<Item = Option<DFResult<(Geometry, &'a str)>>> {
    results.map(|opt_res_p| {
        opt_res_p.map(|res_p| res_p.and_then(|(g, crs)| Ok((from_wm(g, crs)?, crs))))
    })
}
