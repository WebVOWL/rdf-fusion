use datafusion::common::exec_err;
use geo::Geometry;
use proj::Transform;
use rdf_fusion_common::DFResult;

use crate::constants::{
    crs::EPSG3857,
    proj::{EPSG3857_PROJ, EPSG4326_PROJ, EPSG4979_PROJ, EPSG25832_PROJ},
};

/// Converts a supported CRS IRI to the equivalent [proj](https://proj.org/en/stable/) string.
///
/// The CRS'es in the body of this function are the only ones supported by this crate.
///
/// # Errors
/// If any other CRS is encountered besides the supported ones (in function body).
pub fn iri_to_proj(iri: &str) -> DFResult<&str> {
    Ok(match iri {
        "http://www.opengis.net/def/crs/OGC/1.3/CRS84" => EPSG4979_PROJ, // CRS84
        "http://www.opengis.net/def/crs/EPSG/0/4326" => EPSG4326_PROJ,   // WGS84
        "http://www.opengis.net/def/crs/EPSG/0/25832" => EPSG25832_PROJ, // UTM zone 32N
        "http://www.opengis.net/def/crs/EPSG/0/3857" => EPSG3857_PROJ,   // Web Mercator
        _ => exec_err!("Unsupported CRS: {iri}")?,
    })
}

/// Transforms the coordinate reference system of `g` from `crs_from` to `crs_to`.
///
/// # Errors
/// If the transformation failed.
pub fn transform_crs(
    mut g: Geometry,
    crs_from: &str,
    crs_to: &str,
) -> DFResult<Geometry> {
    if crs_from == crs_to {
        Ok(g)
    } else {
        g.transform_crs_to_crs(crs_from, crs_to)
            .or_else(|err| exec_err!("CRS conversion failed: {err}"))?;
        Ok(g)
    }
}

/// Converts a geometry to a given CRS from `Web Mercator`.
pub fn from_wm(g: Geometry, crs_to: &str) -> DFResult<Geometry> {
    transform_crs(g, EPSG3857, iri_to_proj(crs_to)?)
}

/// Converts a geometry from a given CRS to `Web Mercator`.
pub fn to_wm(g: Geometry, crs_from: &str) -> DFResult<Geometry> {
    transform_crs(g, iri_to_proj(crs_from)?, EPSG3857)
}
