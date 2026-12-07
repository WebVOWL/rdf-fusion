mod buffer;
mod distance;
mod geometries_to_geometry;
mod geometry_to_boolean;
mod geometry_to_geometry;
mod geometry_to_iri;
mod geometry_to_numeric;
mod nth;
mod transform;

use std::fmt::{Display, Formatter};

use crate::{
    geo_modular_udf,
    scalar::non_topological::{
        buffer::{Buffer, MetricBuffer},
        distance::{Distance, MetricDistance},
        geometries_to_geometry::GeometriesToGeometry,
        geometry_to_boolean::GeometryToBoolean,
        geometry_to_geometry::GeometryToGeometry,
        geometry_to_iri::GetSrid,
        geometry_to_numeric::{
            GeometryAndUnitToFloat, GeometryToExtent, GeometryToFloat, GeometryToInt,
        },
    },
};

geo_modular_udf!(geo_metric_buffer_udf, MetricBuffer);
geo_modular_udf!(geo_buffer_udf, Buffer);
geo_modular_udf!(geo_metric_distance_udf, MetricDistance);
geo_modular_udf!(geo_distance_udf, Distance);
geo_modular_udf!(geo_difference_udf, GeometriesToGeometry::Difference);
geo_modular_udf!(geo_intersection_udf, GeometriesToGeometry::Intersection);
geo_modular_udf!(
    geo_symmetric_difference_udf,
    GeometriesToGeometry::SymDifference
);
geo_modular_udf!(geo_union_udf, GeometriesToGeometry::Union);
geo_modular_udf!(geo_is_3d_udf, GeometryToBoolean::Is3D);
geo_modular_udf!(geo_is_empty_udf, GeometryToBoolean::IsEmpty);
geo_modular_udf!(geo_is_measured_udf, GeometryToBoolean::IsMeasured);
geo_modular_udf!(geo_is_simple_udf, GeometryToBoolean::IsSimple);
geo_modular_udf!(geo_boundary_udf, GeometryToGeometry::Boundary);
geo_modular_udf!(geo_bounding_circle_udf, GeometryToGeometry::BoundingCircle);
geo_modular_udf!(geo_centroid_udf, GeometryToGeometry::Centroid);
geo_modular_udf!(geo_concave_hull_udf, GeometryToGeometry::ConcaveHull);
geo_modular_udf!(geo_convex_hull_udf, GeometryToGeometry::ConvexHull);
geo_modular_udf!(geo_envelope_udf, GeometryToGeometry::Envelope);
geo_modular_udf!(geo_get_srid_udf, GetSrid);
geo_modular_udf!(geo_metric_area_udf, GeometryToFloat::MetricArea);
geo_modular_udf!(geo_metric_length_udf, GeometryToFloat::MetricLength);
geo_modular_udf!(geo_metric_perimeter_udf, GeometryToFloat::MetricPerimeter);
geo_modular_udf!(
    geo_coordinate_dimension_udf,
    GeometryToInt::CoordinateDimension
);
geo_modular_udf!(geo_dimension_udf, GeometryToInt::Dimension);
geo_modular_udf!(geo_num_geometries_udf, GeometryToInt::NumGeometries);
geo_modular_udf!(geo_spatial_dimension_udf, GeometryToInt::SpatialDimension);
geo_modular_udf!(geo_area_udf, GeometryAndUnitToFloat::Area);
geo_modular_udf!(geo_length_udf, GeometryAndUnitToFloat::Length);
geo_modular_udf!(geo_perimeter_udf, GeometryAndUnitToFloat::Perimeter);
geo_modular_udf!(geo_max_x_udf, GeometryToExtent::MaxX);
geo_modular_udf!(geo_max_y_udf, GeometryToExtent::MaxY);
geo_modular_udf!(geo_max_z_udf, GeometryToExtent::MaxZ);
geo_modular_udf!(geo_min_x_udf, GeometryToExtent::MinX);
geo_modular_udf!(geo_min_y_udf, GeometryToExtent::MinY);
geo_modular_udf!(geo_min_z_udf, GeometryToExtent::MinZ);
geo_modular_udf!(geo_geometry_n_udf, nth::GeometryN);
geo_modular_udf!(geo_transform_udf, transform::Transform);

// TODO Implement UoM-conversions!
// TODO Respect coordinate reference systems!
enum NonTopological {
    /// Geometry, Double -> MultiPolygon
    MetricBuffer,
    /// Geometry, Double -> MultiPolygon
    ///
    /// Same as MetricBuffer but unit of measurement is dictated by argument
    Buffer,
    /// Geometry, Geometry -> Double
    MetricDistance,
    /// Geometry, Geometry -> Double
    ///
    /// Same as MetricDistance but unit of measurement is dictated by argument
    Distance,
    /// GeometryCollection, Integer -> Geometry
    ///
    /// Return the Nth geometry in a GeometryCollection
    GeometryN,
    /// Geometry, IRI -> Geometry
    ///
    /// Convert geometry to the type identified by the given IRI (SRID). Literal type should be preserved if relevant
    Transform,
    /// Returns the IRI corresponding to the SRS of the given geometry
    GetSRID,
    /// Returns the IRI corresponding to the type of the geometry
    ///
    /// Needs plain term encoding to give accurate results
    GeometryType,
    GeometryToBoolean(GeometryToBoolean),
    GeometryToFloat(GeometryToFloat),
    GeometryAndUnitToFloat(GeometryAndUnitToFloat),
    GeometryToInt(GeometryToInt),
    GeometryToExtent(GeometryToExtent),
    GeometryToGeometry(GeometryToGeometry),
    GeometriesToGeometry(GeometriesToGeometry),
}

// Mega Display-implementation is allowed to exist as it acts as a centralized overview of sorts.
impl Display for NonTopological {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            Self::MetricBuffer => {
                "http://www.opengis.net/def/function/geosparql/metricBuffer"
            }
            Self::Buffer => "http://www.opengis.net/def/function/geosparql/buffer",
            Self::MetricDistance => {
                "http://www.opengis.net/def/function/geosparql/metricDistance"
            }
            Self::Distance => "http://www.opengis.net/def/function/geosparql/distance",

            Self::GeometryN => "http://www.opengis.net/def/function/geosparql/geometryN",

            Self::Transform => "http://www.opengis.net/def/function/geosparql/transform",
            Self::GetSRID => "http://www.opengis.net/def/function/geosparql/getSRID",

            Self::GeometryType => {
                "http://www.opengis.net/def/function/geosparql/geometryType"
            }
            Self::GeometryToBoolean(op) => match op {
                GeometryToBoolean::Is3D => {
                    "http://www.opengis.net/def/function/geosparql/is3D"
                }
                GeometryToBoolean::IsEmpty => {
                    "http://www.opengis.net/def/function/geosparql/isEmpty"
                }
                GeometryToBoolean::IsMeasured => {
                    "http://www.opengis.net/def/function/geosparql/isMeasured"
                }
                GeometryToBoolean::IsSimple => {
                    "http://www.opengis.net/def/function/geosparql/isSimple"
                }
            },
            Self::GeometryToFloat(op) => match op {
                GeometryToFloat::MetricArea => {
                    "http://www.opengis.net/def/function/geosparql/metricArea"
                }
                GeometryToFloat::MetricLength => {
                    "http://www.opengis.net/def/function/geosparql/metricLength"
                }
                GeometryToFloat::MetricPerimeter => {
                    "http://www.opengis.net/def/function/geosparql/metricPerimeter"
                }
            },
            Self::GeometryAndUnitToFloat(op) => match op {
                GeometryAndUnitToFloat::Area => {
                    "http://www.opengis.net/def/function/geosparql/area"
                }
                GeometryAndUnitToFloat::Length => {
                    "http://www.opengis.net/def/function/geosparql/length"
                }
                GeometryAndUnitToFloat::Perimeter => {
                    "http://www.opengis.net/def/function/geosparql/perimeter"
                }
            },
            Self::GeometryToInt(op) => match op {
                GeometryToInt::CoordinateDimension => {
                    "http://www.opengis.net/def/function/geosparql/coordinateDimension"
                }
                GeometryToInt::Dimension => {
                    "http://www.opengis.net/def/function/geosparql/dimension"
                }
                GeometryToInt::NumGeometries => {
                    "http://www.opengis.net/def/function/geosparql/numGeometries"
                }
                GeometryToInt::SpatialDimension => {
                    "http://www.opengis.net/def/function/geosparql/spatialDimension"
                }
            },
            Self::GeometryToExtent(op) => match op {
                GeometryToExtent::MaxX => {
                    "http://www.opengis.net/def/function/geosparql/maxX"
                }
                GeometryToExtent::MaxY => {
                    "http://www.opengis.net/def/function/geosparql/maxY"
                }
                GeometryToExtent::MaxZ => {
                    "http://www.opengis.net/def/function/geosparql/maxZ"
                }
                GeometryToExtent::MinX => {
                    "http://www.opengis.net/def/function/geosparql/minX"
                }
                GeometryToExtent::MinY => {
                    "http://www.opengis.net/def/function/geosparql/minY"
                }
                GeometryToExtent::MinZ => {
                    "http://www.opengis.net/def/function/geosparql/minZ"
                }
            },
            Self::GeometryToGeometry(op) => match op {
                GeometryToGeometry::Boundary => {
                    "http://www.opengis.net/def/function/geosparql/boundary"
                }
                GeometryToGeometry::BoundingCircle => {
                    "http://www.opengis.net/def/function/geosparql/boundingCircle"
                }

                GeometryToGeometry::Centroid => {
                    "http://www.opengis.net/def/function/geosparql/centroid"
                }
                GeometryToGeometry::ConvexHull => {
                    "http://www.opengis.net/def/function/geosparql/convexHull"
                }
                GeometryToGeometry::ConcaveHull => {
                    "http://www.opengis.net/def/function/geosparql/concaveHull"
                }
                GeometryToGeometry::Envelope => {
                    "http://www.opengis.net/def/function/geosparql/envelope"
                }
            },
            Self::GeometriesToGeometry(op) => match op {
                GeometriesToGeometry::Intersection => {
                    "http://www.opengis.net/def/function/geosparql/intersection"
                }
                GeometriesToGeometry::Difference => {
                    "http://www.opengis.net/def/function/geosparql/difference"
                }
                GeometriesToGeometry::SymDifference => {
                    "http://www.opengis.net/def/function/geosparql/symDifference"
                }
                GeometriesToGeometry::Union => {
                    "http://www.opengis.net/def/function/geosparql/union"
                }
            },
        };
        f.write_str(name)
    }
}
