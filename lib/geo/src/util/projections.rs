use std::{collections::HashMap, sync::LazyLock};

use datafusion::common::exec_err;
use geo::{Coord, Geometry, MapCoordsInPlace};
use proj::Transform;
use rdf_fusion_common::DFResult;

use crate::constants::{
    crs::{CRS84, UTM_ZONE_32N, WEB_MERCATOR, WGS84},
    proj::{EPSG3857_PROJ, EPSG4326_PROJ, EPSG4979_PROJ, EPSG25832_PROJ},
};

// Whether or not the axis order or coordinates should be normalized
#[derive(Debug, PartialEq, Clone, Copy)]
pub enum AxisOrder {
    Standard, // (X,Y), (Lon,Lat)   <-  Don't normalize when projecting
    Reversed, // (Y,X), (Lat,Lon)   <-  Do normalize when projecting
}

// What kind of mathematical model should be used for calculations
#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Model {
    Plane,
    Sphere,
    Ellipsoid,
}

// For each CRS, we store the corresponding Proj code, its axis order, and its model.
pub type CrsData = (&'static str, AxisOrder, Model);

static SUPPORTED_CRS: LazyLock<HashMap<&str, CrsData>> = LazyLock::new(|| {
    HashMap::from([
        (
            CRS84, // CRS84
            EPSG4979_PROJ,
        ),
        (
            WGS84, // WGS84
            EPSG4326_PROJ,
        ),
        (
            UTM_ZONE_32N, // UTM zone 32N
            EPSG25832_PROJ,
        ),
        (
            WEB_MERCATOR, // Web Mercator
            EPSG3857_PROJ,
        ),
    ])
});

/// Converts a supported CRS IRI to the equivalent [CrsData].
///
/// Errors if given a CRS that is not supported.
pub fn lookup_crs(iri: &str) -> DFResult<&CrsData> {
    SUPPORTED_CRS
        .get(iri)
        .map_or_else(|| exec_err!("Unsupported CRS: {iri}"), Ok)
}

/// Reverses the axis order of all coordinates in a geometry in-place.
fn flip_axis_order(g: &mut Geometry) {
    g.map_coords_in_place(|c| Coord { x: c.y, y: c.x });
}

/// Transforms the coordinate reference system of `g` from `crs_from` to `crs_to`.
///
/// # Errors
/// If the transformation failed.
fn transform_crs(
    mut g: Geometry,
    crs_from: &CrsData,
    crs_to: &CrsData,
) -> DFResult<Geometry> {
    if crs_from == crs_to {
        Ok(g)
    } else {
        // if crs_from.1 == AxisOrder::Reversed {
        //     flip_axis_order(&mut g);
        // }
        g.transform_crs_to_crs(crs_from.0, crs_to.0)
            .or_else(|err| {
                exec_err!(
                    "CRS conversion from '{:?}' to '{:?}' failed: {err}",
                    crs_from,
                    crs_to
                )
            })?;
        // if crs_to.1 == AxisOrder::Reversed {
        //     flip_axis_order(&mut g);
        // }
        Ok(g)
    }
}

/// Transforms the coordinate reference system of `g` from `iri_from` to `iri_to`.
///
/// # Errors
/// If the transformation failed or if the given IRIs do not describe supported coordinate reference systems.
pub fn project(g: Geometry, iri_from: &str, iri_to: &str) -> DFResult<Geometry> {
    transform_crs(g, lookup_crs(iri_from)?, lookup_crs(iri_to)?)
}

/// Transforms the coordinate reference system of `g` from `iri_from` into a CRS for which we have implemented algorithms,
/// while preserving and exposing the mathematical model.
pub fn project_to_common(g: Geometry, iri_from: &str) -> DFResult<(Geometry, Model)> {
    let crs_from = lookup_crs(iri_from)?;
    Ok(match crs_from.2 {
        Model::Plane => (g, Model::Plane),  // NOTE This assumes planar geometry works for this CRS
        Model::Sphere | //TODO Find a CRS that models the Earth as a sphere
        Model::Ellipsoid => (
            transform_crs(g, crs_from, &EPSG4979_PROJ)?,
            Model::Ellipsoid,
        ),
    })
}

/// Transforms the coordinate reference systems of `lhs` and `rhs` into the same common CRS for which we have implemented algorithms,
/// while preserving and exposing their mathematical model.
pub fn align_to_common(
    fst: Geometry,
    snd: Geometry,
    iri_fst: &str,
    iri_snd: &str,
) -> DFResult<(Geometry, Geometry, Model)> {
    let crs_fst = lookup_crs(iri_fst)?;
    let crs_snd = lookup_crs(iri_snd)?;
    Ok(match crs_fst.2 {
        Model::Plane => (fst, transform_crs(snd, crs_snd,crs_fst)?, Model::Plane),  // NOTE This assumes planar geometry works for this CRS
        Model::Sphere | //TODO Find a CRS that models the Earth as a sphere
        Model::Ellipsoid => (
            transform_crs(fst, crs_fst, &EPSG4979_PROJ)?, transform_crs(snd, crs_snd, &EPSG4979_PROJ)?,
            Model::Ellipsoid,
        ),
    })
}

/// Converts a geometry to a given CRS from `Web Mercator`.
pub fn from_wm(g: Geometry, crs_to: &str) -> DFResult<Geometry> {
    transform_crs(g, &EPSG3857_PROJ, lookup_crs(crs_to)?)
}

/// Converts a geometry from a given CRS to `Web Mercator`.
pub fn to_wm(g: Geometry, crs_from: &str) -> DFResult<Geometry> {
    transform_crs(g, lookup_crs(crs_from)?, &EPSG3857_PROJ)
}
