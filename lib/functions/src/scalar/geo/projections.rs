use datafusion::arrow::array::Array;
use datafusion::arrow::buffer::NullBuffer;
use datafusion::common::exec_err;
use geo::Geometry;
use geo_traits::to_geo::ToGeoGeometry;
use geoarrow::array::{GeoArrowArray, GeoArrowArrayAccessor, GeometryBuilder};
use geoarrow::datatypes::GeometryType;
use proj::Transform;
use rdf_fusion_common::DFResult;
use rdf_fusion_encoding::typed_family::GeometryFamilyArray;
use std::sync::Arc;
/*
use uom::si::area::Area;
use uom::si::length::Length;

pub fn transform_uom(value: f64, unit_from: &str, unit_to: &str) -> f64 {
    let l = Length::new::<>()
} */

pub fn iri_to_proj(iri: &str) -> DFResult<&str> {
    Ok(match iri {
        "http://www.opengis.net/def/crs/OGC/1.3/CRS84" => "EPSG:4979", // CRS84
        "http://www.opengis.net/def/crs/EPSG/0/4326" => "EPSG:4326",   // WGS84
        "http://www.opengis.net/def/crs/EPSG/0/25832" => "EPSG:25832", // UTM zone 32N
        "http://www.opengis.net/def/crs/EPSG/0/3857" => "EPSG:3857",   // Web Mercator
        _ => exec_err!("Unsupported CRS: {iri}")?,
    })
}

pub fn transform_crs(g: Geometry, crs_from: &str, crs_to: &str) -> DFResult<Geometry> {
    if crs_from == crs_to {
        Ok(g)
    } else {
        g.transformed_crs_to_crs(iri_to_proj(crs_from)?, iri_to_proj(crs_to)?)
            .or_else(|err| exec_err!("CRS conversion failed: {err}"))
    }
}

pub fn align_crs(
    lhs: &GeometryFamilyArray,
    rhs: GeometryFamilyArray,
) -> DFResult<GeometryFamilyArray> {
    let array = GeometryBuilder::from_nullable_geometries(
        (0..lhs.geometries().len())
            .zip(rhs.geometries().iter())
            .map(|(i, g)| match g {
                Some(Ok(g)) if lhs.is_valid(i) && rhs.is_valid(i) => g
                    .try_to_geometry()
                    .and_then(|g| transform_crs(g, rhs.crs(i), lhs.crs(i)).ok()),
                _ => None,
            })
            .collect::<Vec<Option<Geometry>>>()
            .as_slice(),
        GeometryType::new(Arc::clone(lhs.geometries().data_type().metadata())),
    )
    .map(|b| b.finish())
    .or_else(|err| exec_err!("Failed to create GeometryArray: {err}"))?;

    GeometryFamilyArray::try_new(
        array,
        lhs.crs_array().clone(),
        NullBuffer::new_valid(lhs.crs_array().len()),
    )
    .or_else(|err| exec_err!("Failed to create GeometryFamilyArray: {err}"))
}

pub fn project_output<T>(
    f: &impl Fn(T) -> Geometry,
    crs_from: &str,
    crs_to: &str,
) -> impl Fn(T) -> DFResult<Geometry> {
    |x| transform_crs(f(x), crs_from, crs_to)
}

pub fn align_inputs<U>(
    f: &impl Fn((Geometry, Geometry)) -> U,
    crs_from: &str,
    crs_to: &str,
) -> impl Fn((Geometry, Geometry)) -> DFResult<U> {
    |(a, b)| transform_crs(b, crs_from, crs_to).map(|b| f((a, b)))
}
