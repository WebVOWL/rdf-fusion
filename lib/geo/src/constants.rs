/// geo:wktLiteral.
pub(crate) const GEO_WKT_LITERAL: &str =
    "http://www.opengis.net/ont/geosparql#wktLiteral";

/// geo:gmlLiteral.
pub(crate) const GEO_GML_LITERAL: &str =
    "http://www.opengis.net/ont/geosparql#gmlLiteral";

/// geo:geoJSONLiteral.
pub(crate) const GEO_GEOJSON_LITERAL: &str =
    "http://www.opengis.net/ont/geosparql#geoJSONLiteral";

/// geo:kmlLiteral.
pub(crate) const GEO_KML_LITERAL: &str =
    "http://www.opengis.net/ont/geosparql#kmlLiteral";

pub(crate) mod proj {
    /// [proj](https://proj.org/en/stable/) string for the `CRS84` coordinate reference system.
    pub const EPSG4979_PROJ: &str = "EPSG:4979";

    /// [proj](https://proj.org/en/stable/) string for the `WGS84` coordinate reference system.
    pub const EPSG4326_PROJ: &str = "EPSG:4326";

    /// [proj](https://proj.org/en/stable/) string for the `UTM zone 32N` coordinate reference system.
    pub const EPSG25832_PROJ: &str = "EPSG:25832";

    /// [proj](https://proj.org/en/stable/) string for the `Web Mercator` coordinate reference system.
    pub const EPSG3857_PROJ: &str = "EPSG:3857";
}

pub mod crs {
    /// The `CRS84` coordinate reference system (CRS).
    ///
    /// This is the default CRS used when a geometry has none.
    pub const CRS84: &str = "http://www.opengis.net/def/crs/OGC/1.3/CRS84";

    /// The `Web Mercator` coordinate reference system (CRS).
    ///
    /// This CRS is used in most algorithms.
    pub const EPSG3857: &str = "http://www.opengis.net/def/crs/EPSG/0/3857";
}
