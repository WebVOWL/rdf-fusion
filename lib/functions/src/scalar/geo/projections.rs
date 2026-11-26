use datafusion::common::exec_err;
use geo::Geometry;
use proj::Transform;
use rdf_fusion_common::DFResult;

const EPSG4979: &str = "EPSG:4979";
const EPSG4326: &str = "EPSG:4326";
const EPSG25832: &str = "EPSG:25832";
const EPSG3857: &str = "EPSG:3857";

pub fn iri_to_proj(iri: &str) -> DFResult<&str> {
    Ok(match iri {
        "http://www.opengis.net/def/crs/OGC/1.3/CRS84" => EPSG4979, // CRS84
        "http://www.opengis.net/def/crs/EPSG/0/4326" => EPSG4326,   // WGS84
        "http://www.opengis.net/def/crs/EPSG/0/25832" => EPSG25832, // UTM zone 32N
        "http://www.opengis.net/def/crs/EPSG/0/3857" => EPSG3857,   // Web Mercator
        _ => exec_err!("Unsupported CRS: {iri}")?,
    })
}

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

/// Converts a geometry to a given CRS from Web Mercator
pub fn from_wm(g: Geometry, crs_to: &str) -> DFResult<Geometry> {
    transform_crs(g, EPSG3857, iri_to_proj(crs_to)?)
}

/// Converts a geometry from a given CRS to Web Mercator
pub fn to_wm(g: Geometry, crs_from: &str) -> DFResult<Geometry> {
    transform_crs(g, iri_to_proj(crs_from)?, EPSG3857)
}
