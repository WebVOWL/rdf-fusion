/* How to find elements of a given class, given as an IRI in a triple pattern:
First, lookup the IRI's subclasses.
Then, lookup which properties' domains and ranges the IRI and its subclasses belong to.
For each ocurrence of rdf:type, retrieve the subject if the object matches the IRI or a subclass of it.
For each property with a relevant domain, retrieve its subjects.
For each property with a relevant range, retrieve its objects.
Union everything together and deduplicate.
*/

// Did you know that GeoSPARQL 1.1 uses gml:SurfacePatch in their example for how to implement this,
// while gml:SurfacePatch is not defined in the ontology they refer to? Not fun to figure out.

/*
geo!(Geometry
    sf:Geometry
        sf:Curve
            sf:LineString
                sf:Line
                sf:LinearRing
        sf:GeometryCollection
            sf:MultiCurve
                sf:MultiLineString
            sf:MultiPoint
            sf:MultiSurface
                sf:MultiPolygon
        sf:Point
        sf:Surface
            sf:Polygon
                sf:Envelope
                sf:Triangle
            sf:PolyhedralSurface
                sf:TIN
 */

use rdf_fusion_common::NamedNode;
use rdf_fusion_execution::reasoning::{RdfsEntailmentScheme, scheme_table_entry};
use std::collections::HashSet;

macro_rules! geo_nodes {
    ($($e:expr),* $(,)?) => {
        [$(NamedNode::new_unchecked(geo!($e)),)*]
    };
}

macro_rules! sf_nodes {
    ($($e:expr),* $(,)?) => {
        [$(NamedNode::new_unchecked(sf!($e)),)*]
    };
}

macro_rules! gml_nodes {
    ($($e:expr),* $(,)?) => {
        [$(NamedNode::new_unchecked(gml!($e)),)*]
    };
}

/// Get all classes and subclasses required for GeoSPARQL reasoning.
fn geo_subclasses() -> [(NamedNode, HashSet<NamedNode>); 70] {
    [
        // SF
        scheme_table_entry!(
            geo!("Geometry"),
            sf_nodes!(
                "Geometry",
                "Curve",
                "GeometryCollection",
                "Point",
                "Surface",
            )
        ),
        scheme_table_entry!(sf!("Curve"), sf_nodes!("LineString")),
        scheme_table_entry!(sf!("LineString"), sf_nodes!("Line", "LinearRing")),
        scheme_table_entry!(sf!("Line")),
        scheme_table_entry!(sf!("LinearRing")),
        scheme_table_entry!(
            sf!("GeometryCollection"),
            sf_nodes!("MultiCurve", "MultiPoint", "MultiSurface")
        ),
        scheme_table_entry!(sf!("MultiCurve"), sf_nodes!("MultiLineString")),
        scheme_table_entry!(sf!("MultiLineString")),
        scheme_table_entry!(sf!("MultiSurface"), sf_nodes!("MultiPolygon")),
        scheme_table_entry!(sf!("MultiPolygon")),
        scheme_table_entry!(sf!("Surface"), sf_nodes!("Polygon", "PolyhedralSurface")),
        scheme_table_entry!(sf!("Polygon"), sf_nodes!("Triangle", "Envelope")),
        scheme_table_entry!(sf!("PolyhedralSurface"), sf_nodes!("TIN")),
        scheme_table_entry!(sf!("Envelope")),
        scheme_table_entry!(sf!("Triangle")),
        scheme_table_entry!(sf!("TIN")),
        // GML
        scheme_table_entry!(
            gml!("AbstractGeometricPrimitive"),
            gml_nodes!(
                "Point",
                "Curve",
                "OrientableCurve",
                "OrientableSurface",
                "Solid",
                "Surface"
            )
        ),
        scheme_table_entry!(gml!("Point")),
        scheme_table_entry!(gml!("Curve")),
        scheme_table_entry!(
            gml!("AbstractParametricCurveSurface"),
            gml_nodes!("AbstractGriddedSurface")
        ),
        scheme_table_entry!(gml!("Surface"), gml_nodes!("PolyhedralSurface", "Polygon")),
        scheme_table_entry!(gml!("Polygon")),
        scheme_table_entry!(gml!("ArcString"), gml_nodes!("Arc")),
        scheme_table_entry!(gml!("SplineCurve"), gml_nodes!("PolynomialSpline")),
        scheme_table_entry!(
            gml!("MultiGeometry"),
            gml_nodes!("MultiCurve", "MultiPoint", "MultiSolid", "MultiSurface")
        ),
        scheme_table_entry!(gml!("MultiSolid")),
        scheme_table_entry!(gml!("MultiCurve")),
        scheme_table_entry!(
            gml!("Composite"),
            gml_nodes!("CompositeSurface", "CompositeSolid", "CompositeCurve")
        ),
        scheme_table_entry!(gml!("CompositeSolid")),
        scheme_table_entry!(
            gml!("OrientableSurface"),
            gml_nodes!("CompositeSurface", "Surface")
        ),
        scheme_table_entry!(
            gml!("AbstractCurveSegment"),
            gml_nodes!("ArcString", "LineStringSegment")
        ),
        scheme_table_entry!(
            gml!("AbstractGriddedSurface"),
            gml_nodes!("Cylinder", "Cone", "Sphere")
        ),
        scheme_table_entry!(gml!("Cylinder")),
        scheme_table_entry!(gml!("Cone")),
        scheme_table_entry!(gml!("Sphere")),
        scheme_table_entry!(gml!("CompositeSurface"), gml_nodes!("Shell")),
        scheme_table_entry!(gml!("TriangulatedSurface"), gml_nodes!("Tin")),
        scheme_table_entry!(gml!("Shell")),
        scheme_table_entry!(gml!("Tin")),
        scheme_table_entry!(
            gml!("AbstractGeometry"),
            gml_nodes!(
                "MultiGeometry",
                "GeometricComplex",
                "AbstractGeometricPrimitive"
            )
        ),
        scheme_table_entry!(gml!("BSpline"), gml_nodes!("Bezier")),
        scheme_table_entry!(gml!("Bezier")),
        scheme_table_entry!(
            gml!("OrientableCurve"),
            gml_nodes!("Curve", "CompositeCurve")
        ),
        scheme_table_entry!(gml!("SplineCurve"), gml_nodes!("BSpline")),
        scheme_table_entry!(gml!("GeodesicString"), gml_nodes!("Geodesic")),
        scheme_table_entry!(gml!("Geodesic")),
        scheme_table_entry!(
            geo!("Geometry"),
            gml_nodes!(
                "AbstractSurfacePatch",
                "AbstractGeometry",
                "AbstractCurveSegment"
            )
        ),
        scheme_table_entry!(gml!("ArcStringByBulge"), gml_nodes!("ArcByBulge")),
        scheme_table_entry!(gml!("ArcByBulge")),
        scheme_table_entry!(gml!("ArcByCenterPoint"), gml_nodes!("CircleByCenterPoint")),
        scheme_table_entry!(gml!("CircleByCenterPoint")),
        scheme_table_entry!(
            gml!("AbstractCurveSegment"),
            gml_nodes!(
                "ArcByCenterPoint",
                "OffsetCurve",
                "SplineCurve",
                "Clothoid",
                "ArcStringByBulge",
                "GeodesicString"
            )
        ),
        scheme_table_entry!(gml!("OffsetCurve")),
        scheme_table_entry!("Clothoid"),
        scheme_table_entry!(gml!("GeometricComplex"), gml_nodes!("Composite")),
        scheme_table_entry!(gml!("LineStringSegment"), gml_nodes!("LineString")),
        scheme_table_entry!(gml!("LineString")),
        scheme_table_entry!(gml!("Arc"), gml_nodes!("Circle")),
        scheme_table_entry!(gml!("Circle")),
        scheme_table_entry!(gml!("PolyhedralSurface"), gml_nodes!("TriangulatedSurface")),
        scheme_table_entry!(gml!("PolygonPatch"), gml_nodes!("Triangle", "Rectangle")),
        scheme_table_entry!(gml!("Triangle")),
        scheme_table_entry!(gml!("Rectangle")),
        scheme_table_entry!(gml!("PolynomialSpline"), gml_nodes!("CubicSpline")),
        scheme_table_entry!("CubicSpline"),
        scheme_table_entry!(gml!("Solid"), gml_nodes!("CompositeSolid")),
        scheme_table_entry!(gml!("Ring"), gml_nodes!("LinearRing")),
        scheme_table_entry!(gml!("LinearRing")),
        scheme_table_entry!(
            gml!("AbstractSurfacePatch"),
            gml_nodes!("AbstractParametricCurveSurface", "PolygonPatch")
        ),
        scheme_table_entry!(gml!("CompositeCurve"), gml_nodes!("Ring")),
    ]
}

/// Get all domains required for GeoSPARQL reasoning.
pub fn geo_domains() -> [(NamedNode, HashSet<NamedNode>); 3] {
    [
        scheme_table_entry!(
            geo!("SpatialObject"),
            geo_nodes!(
                "hasSize",
                "hasMetricSize",
                "hasLength",
                "hasMetricLength",
                "hasPerimeterLength",
                "hasMetricPerimeterLength",
                "hasArea",
                "hasMetricArea",
                "hasVolume ",
                "hasMetricVolume"
            )
        ),
        scheme_table_entry!(
            geo!("feature"),
            geo_nodes!(
                "hasGeometry",
                "hasDefaultGeometry",
                "hasCentroid",
                "hasBoundingBox"
            )
        ),
        scheme_table_entry!(
            geo!("Geometry"),
            geo_nodes!(
                "dimension",
                "coordinateDimension",
                "spatialDimension",
                "hasSpatialResolution",
                "hasMetricSpatialResolution",
                "hasSpatialAccuracy",
                "hasMetricSpatialAccuracy",
                "isEmpty",
                "isSimple ",
                "hasSerialization",
                "asWKT",
                "asGML",
                "asGeoJSON",
                "asKML",
                "asDGGS"
            )
        ),
    ]
}

/// Get all ranges required for GeoSPARQL reasoning.
pub fn geo_ranges() -> [(NamedNode, HashSet<NamedNode>); 10] {
    [
        scheme_table_entry!(
            xsd!("double"),
            geo_nodes!(
                "hasMetricSize",
                "hasMetricLength",
                "hasMetricPerimeterLength",
                "hasMetricArea",
                "hasMetricVolume",
                "hasMetricSize",
                "hasMetricSpatialResolution",
                "hasMetricSpatialAccuracy"
            )
        ),
        scheme_table_entry!(
            geo!("Geometry"),
            geo_nodes!(
                "hasGeometry",
                "hasDefaultGeometry",
                "hasBoundingBox",
                "hasCentroid"
            )
        ),
        scheme_table_entry!(xsd!("integer"), {
            geo_nodes!("dimension", "hasCoordinateDimension", "spatialDimension")
        }),
        scheme_table_entry!(xsd!("boolean"), geo_nodes!("isEmpty", "isSimple")),
        scheme_table_entry!(rdfs!("Literal"), geo_nodes!("hasSerialization")),
        scheme_table_entry!(geo!("wktLiteral"), geo_nodes!("asWKT")),
        scheme_table_entry!(geo!("gmlLiteral"), geo_nodes!("asGML")),
        scheme_table_entry!(geo!("geoJSONLiteral"), geo_nodes!("asGeoJSON")),
        scheme_table_entry!(geo!("kmlLiteral"), geo_nodes!("asKML")),
        scheme_table_entry!(geo!("dggsLiteral"), geo_nodes!("asDGGS")),
    ]
}

/// Get all properties and subproperties required for GeoSPARQL reasoning.
fn geo_subproperties() -> [(NamedNode, HashSet<NamedNode>); 3] {
    [
        scheme_table_entry!(
            geo!("hasSize"),
            geo_nodes!("hasLength", "hasPerimeterLength", "hasArea", "hasVolume")
        ),
        scheme_table_entry!(
            geo!("hasMetricSize"),
            geo_nodes!(
                "hasMetricLength",
                "hasMetricPerimeterLength",
                "hasMetricArea",
                "hasMetricVolume"
            )
        ),
        scheme_table_entry!(
            geo!("hasGeometry"),
            geo_nodes!("hasDefaultGeometry", "hasBoundingBox", "hasCentroid")
        ),
    ]
}

/// Get the reasoning scheme required by GeoSPARQL's RDFS Entailment Extension.
pub fn geo_entailment_scheme() -> RdfsEntailmentScheme {
    RdfsEntailmentScheme::new(
        geo_subclasses(),
        geo_subproperties(),
        geo_domains(),
        geo_ranges(),
    )
}
