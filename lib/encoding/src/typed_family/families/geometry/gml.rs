//! Parsing and writing of `geo:gmlLiteral` values.
//! 
use super::CRS84;
use geo_traits::{
    CoordTrait, Dimensions, GeometryCollectionTrait, GeometryTrait, GeometryType,
    LineStringTrait, MultiLineStringTrait, MultiPointTrait, MultiPolygonTrait, PointTrait,
    PolygonTrait,
};
use quick_xml::Reader;
use std::fmt::{self, Write};
use wkt::Wkt;
use wkt::types::{
    Coord, Dimension, GeometryCollection, LineString, MultiLineString, MultiPoint,
    MultiPolygon, Point, Polygon,
};

/// The namespace of the written GML.
const GML_NAMESPACE: &str = "http://www.opengis.net/gml/3.2";

/// Properties that any GML object may have. They do not describe the geometry and are skipped.
const GML_OBJECT_PROPERTIES: [&str; 5] = [
    "metaDataProperty",
    "description",
    "descriptionReference",
    "identifier",
    "name",
];

/// Parses the lexical form of a `geo:gmlLiteral`. An empty literal is an empty geometry.
///
/// TODO: Only accepts the CRS84 coordinate reference system (need fix to support other coordinate
/// systems). A missing `srsName` defaults to CRS84.
pub fn parse_gml(lexical: &str) -> Option<Wkt<f64>> {
    None
    // let lexical = lexical.trim();
    // if lexical.is_empty() {
    //     return Some(Wkt::GeometryCollection(GeometryCollection::empty(
    //         Dimension::XY,
    //     )));
    // }

    // let root = Element::parse(lexical)?;
    // if !root.uses_only_crs84() {
    //     return None;
    // }
    // parse_geometry(&root, 2)
}
