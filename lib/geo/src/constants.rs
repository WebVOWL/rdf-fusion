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
    use crate::util::projections::{AxisOrder, CrsData, Model};

    /// [proj](https://proj.org/en/stable/) string for the `CRS84` coordinate reference system.
    pub const EPSG4979_PROJ: CrsData =
        ("EPSG:4979", AxisOrder::Standard, Model::Ellipsoid);

    /// [proj](https://proj.org/en/stable/) string for the `WGS84` coordinate reference system.
    pub const EPSG4326_PROJ: CrsData =
        ("EPSG:4326", AxisOrder::Reversed, Model::Ellipsoid);

    /// [proj](https://proj.org/en/stable/) string for the `UTM zone 32N` coordinate reference system.
    pub const EPSG25832_PROJ: CrsData =
        ("EPSG:25832", AxisOrder::Standard, Model::Ellipsoid);

    /// [proj](https://proj.org/en/stable/) string for the `Web Mercator` coordinate reference system.
    pub const EPSG3857_PROJ: CrsData = ("EPSG:3857", AxisOrder::Standard, Model::Plane);
}

pub mod crs {
    /// The `CRS84` coordinate reference system (CRS).
    ///
    /// This is the default CRS used when a geometry has none.
    pub const CRS84: &str = "http://www.opengis.net/def/crs/OGC/1.3/CRS84";

    /// The `World Geodetic System` 84 coordinate reference system (CRS).
    ///
    /// Similar to [`CRS84`], except longitude and lattitude are reversed.
    pub const WGS84: &str = "http://www.opengis.net/def/crs/EPSG/0/4326";

    /// The `Web Mercator` coordinate reference system (CRS).
    ///
    /// This CRS is used in most algorithms.
    pub const WEB_MERCATOR: &str = "http://www.opengis.net/def/crs/EPSG/0/3857";

    /// UTM zone 32N is a map grid for the Northern Hemisphere between 6°E and 12°E,
    /// using coordinates in metres (easting, northing).
    pub const UTM_ZONE_32N: &str = "http://www.opengis.net/def/crs/EPSG/0/25832";
}

pub mod serialization {
    /// geof:asWKT
    pub const GEOF_AS_WKT: &str = "http://www.opengis.net/def/function/geosparql/asWKT";

    /// geof:asGML
    pub const GEOF_AS_GML: &str = "http://www.opengis.net/def/function/geosparql/asGML";

    /// geof:asGeoJSON
    pub const GEOF_AS_GEOJSON: &str =
        "http://www.opengis.net/def/function/geosparql/asGeoJSON";

    /// geof:asKML
    pub const GEOF_AS_KML: &str = "http://www.opengis.net/def/function/geosparql/asKML";

    /// The supported values of the `gmlProfile` argument of `geof:asGML`. Geometries are written as
    /// GML 3.2 elements of the simple features profile with `gml:id`s, which conforms to the schemas
    /// of all of these versions.
    pub const GML_PROFILES: [&str; 3] = ["3.2", "3.2.1", "3.2.2"];
}

pub mod encoding {
    use std::f64::consts::{FRAC_PI_2, TAU};

    /// The namespace of the written GML.
    pub const GML_NAMESPACE: &str = "http://www.opengis.net/gml/3.2";

    /// The maximal angle between two consecutive points of a linearized arc, i.e., 32 segments per
    /// quarter circle like the default of PostGIS' `ST_CurveToLine`.
    pub const MAX_ARC_STEP: f64 = FRAC_PI_2 / 32.0;

    /// The maximum number of points that the arcs of a literal are linearized into (about 48 MB).
    /// Literals with more are rejected, as an arc becomes up to 129 points regardless of its size, so
    /// many small arcs would otherwise take hundreds of times the size of the literal.
    pub const MAX_ARC_POINTS: usize = 1_000_000;

    /// The radius in metres of the sphere on which a nautical mile is an arc minute.
    pub const EARTH_RADIUS: f64 = 360.0 * 60.0 * 1852.0 / TAU;
}

pub mod math {
    // The absolute difference between two points must be smaller than this value for the points to be considered equal.
    pub const POINT_EQUALITY_THRESHOLD: f64 = 1e-6;
}
