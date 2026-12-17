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

use std::{
    collections::{HashMap, HashSet},
    sync::LazyLock,
};

macro_rules! sf_vec {
    ($($e:expr),* $(,)?) => {
        vec![$(sf!($e),)*]
    };
}

macro_rules! gml_vec {
    ($($e:expr),* $(,)?) => {
        vec![$(gml!($e),)*]
    };
}

/// Get the IRIs for the immediate subclasses of the given IRI.
pub static IMMEDIATE_SUBCLASSES: LazyLock<HashMap<&str, Vec<&str>>> =
    LazyLock::new(|| {
        HashMap::from([
            // SF
            (
                geo!("Geometry"),
                sf_vec!(
                    "Geometry",
                    "Curve",
                    "GeometryCollection",
                    "Point",
                    "Surface",
                ),
            ),
            (sf!("Curve"), sf_vec!("LineString")),
            (sf!("LineString"), sf_vec!("Line", "LinearRing")),
            (
                sf!("GeometryCollection"),
                sf_vec!("MultiCurve", "MultiPoint", "MultiSurface"),
            ),
            (sf!("MultiCurve"), sf_vec!("MultiLineString")),
            (sf!("MultiSurface"), sf_vec!("MultiPolygon")),
            (sf!("Surface"), sf_vec!("Polygon", "PolyhedralSurface")),
            (sf!("Polygon"), sf_vec!("Triangle", "Envelope")),
            (sf!("PolyhedralSurface"), sf_vec!("TIN")),
            // GML
            (
                gml!("AbstractGeometricPrimitive"),
                gml_vec!(
                    "Point",
                    "Curve",
                    "OrientableCurve",
                    "OrientableSurface",
                    "Solid",
                    "Surface"
                ),
            ),
            (
                gml!("AbstractParametricCurveSurface"),
                gml_vec!("AbstractGriddedSurface"),
            ),
            (gml!("Surface"), gml_vec!("PolyhedralSurface", "Polygon")),
            (gml!("ArcString"), gml_vec!("Arc")),
            (gml!("SplineCurve"), gml_vec!("PolynomialSpline")),
            (
                gml!("MultiGeometry"),
                gml_vec!("MultiCurve", "MultiPoint", "MultiSolid", "MultiSurface"),
            ),
            (
                gml!("Composite"),
                gml_vec!("CompositeSurface", "CompositeSolid", "CompositeCurve"),
            ),
            (
                gml!("OrientableSurface"),
                gml_vec!("CompositeSurface", "Surface"),
            ),
            (
                gml!("AbstractCurveSegment"),
                gml_vec!("ArcString", "LineStringSegment"),
            ),
            (
                gml!("AbstractGriddedSurface"),
                gml_vec!("Cylinder", "Cone", "Sphere"),
            ),
            (gml!("CompositeSurface"), gml_vec!("Shell")),
            (gml!("TriangulatedSurface"), gml_vec!("Tin")),
            (
                gml!("AbstractGeometry"),
                gml_vec!(
                    "MultiGeometry",
                    "GeometricComplex",
                    "AbstractGeometricPrimitive"
                ),
            ),
            (gml!("BSpline"), gml_vec!("Bezier")),
            (gml!("OrientableCurve"), gml_vec!("Curve", "CompositeCurve")),
            (gml!("SplineCurve"), gml_vec!("BSpline")),
            (gml!("GeodesicString"), gml_vec!("Geodesic")),
            (
                geo!("Geometry"),
                gml_vec!(
                    "AbstractSurfacePatch",
                    "AbstractGeometry",
                    "AbstractCurveSegment"
                ),
            ),
            (gml!("ArcStringByBulge"), gml_vec!("ArcByBulge")),
            (gml!("ArcByCenterPoint"), gml_vec!("CircleByCenterPoint")),
            (
                gml!("AbstractCurveSegment"),
                gml_vec!(
                    "ArcByCenterPoint",
                    "OffsetCurve",
                    "SplineCurve",
                    "Clothoid",
                    "ArcStringByBulge",
                    "GeodesicString"
                ),
            ),
            (gml!("GeometricComplex"), gml_vec!("Composite")),
            (gml!("LineStringSegment"), gml_vec!("LineString")),
            (gml!("Arc"), gml_vec!("Circle")),
            (gml!("PolyhedralSurface"), gml_vec!("TriangulatedSurface")),
            (gml!("PolygonPatch"), gml_vec!("Triangle", "Rectangle")),
            (gml!("PolynomialSpline"), gml_vec!("CubicSpline")),
            (gml!("Solid"), gml_vec!("CompositeSolid")),
            (gml!("Ring"), gml_vec!("LinearRing")),
            (
                gml!("AbstractSurfacePatch"),
                gml_vec!("AbstractParametricCurveSurface", "PolygonPatch"),
            ),
            (gml!("CompositeCurve"), gml_vec!("Ring")),
        ])
    });

/// Get the IRIs for all subclasses of the given IRI, computed via depth-first search.
static SUBCLASS_INDEX: LazyLock<HashMap<&str, HashSet<&str>>> = LazyLock::new(|| {
    let mut subclass_index = HashMap::new();
    // Assuming the subClassOf-relationships are acyclic, we can do a simple memoized DFS:
    fn dfs(node: &'static str, cache: &mut HashMap<&str, HashSet<&str>>) {
        if cache.contains_key(node) {
            return; // No need to visit the same node twice
        }
        // Compute the transitive closure for each child and extend the current closure with them
        let mut closure = HashSet::new();
        if let Some(children) = IMMEDIATE_SUBCLASSES.get(node) {
            for &child in children {
                closure.insert(child);

                dfs(child, cache);

                if let Some(descendants) = cache.get(child) {
                    closure.extend(descendants.iter().copied());
                }
            }
        }
        cache.insert(node, closure);
    }
    for node in IMMEDIATE_SUBCLASSES.keys() {
        dfs(node, &mut subclass_index);
    }
    subclass_index
});

/// Get the IRIs for all subclasses of the given IRI.
fn get_subclasses(iri: &str) -> Option<Vec<&str>> {
    SUBCLASS_INDEX
        .get(iri)
        .map(|set| set.into_iter().copied().collect())
}

/// Get the functions for which the given IRI is the rdfs:domain.
///
/// The domain of a property tells us about the subject's type.
pub fn properties_with_domain(iri: &str) -> &[&str] {
    match iri {
        geo!("SpatialObject") => &[
            geo!("hasSize"),
            geo!("hasMetricSize"),
            geo!("hasLength"),
            geo!("hasMetricLength"),
            geo!("hasPerimeterLength"),
            geo!("hasMetricPerimeterLength"),
            geo!("hasArea"),
            geo!("hasMetricArea"),
            geo!("hasVolume "),
            geo!("hasMetricVolume"),
        ],
        geo!("feature") => &[
            geo!("hasGeometry"),
            geo!("hasDefaultGeometry"),
            geo!("hasCentroid"),
            geo!("hasBoundingBox"),
        ],
        geo!("Geometry") => &[
            geo!("dimension"),
            geo!("coordinateDimension"),
            geo!("spatialDimension"),
            geo!("hasSpatialResolution"),
            geo!("hasMetricSpatialResolution"),
            geo!("hasSpatialAccuracy"),
            geo!("hasMetricSpatialAccuracy"),
            geo!("isEmpty"),
            geo!("isSimple "),
            geo!("hasSerialization"),
            geo!("asWKT"),
            geo!("asGML"),
            geo!("asGeoJSON"),
            geo!("asKML"),
            geo!("asDGGS"),
        ],
        _ => &[],
    }
}

/// Get the functions for which the given IRI is the rdfs:range.
///
/// The range of a property tells us about the object's type.
pub fn properties_with_range(iri: &str) -> &[&str] {
    match iri {
        xsd!("double") => &[
            geo!("hasMetricSize"),
            geo!("hasMetricLength"),
            geo!("hasMetricPerimeterLength"),
            geo!("hasMetricArea"),
            geo!("hasMetricVolume"),
            geo!("hasMetricSize"),
            geo!("hasMetricSpatialResolution"),
            geo!("hasMetricSpatialAccuracy"),
        ],
        geo!("Geometry") => &[
            geo!("hasGeometry"),
            geo!("hasDefaultGeometry"),
            geo!("hasBoundingBox"),
            geo!("hasCentroid"),
        ],
        xsd!("integer") => &[
            geo!("dimension"),
            geo!("hasCoordinateDimension"),
            geo!("spatialDimension"),
        ],
        xsd!("boolean") => &[geo!("isEmpty"), geo!("isSimple")],
        rdfs!("Literal") => &[geo!("hasSerialization")],
        geo!("wktLiteral") => &[geo!("asWKT")],
        geo!("gmlLiteral") => &[geo!("asGML")],
        geo!("geoJSONLiteral") => &[geo!("asGeoJSON")],
        geo!("kmlLiteral") => &[geo!("asKML")],
        geo!("dggsLiteral") => &[geo!("asDGGS")],
        _ => &[],
    }
}

/// Get the IRIs for all subproperties of the given property
pub fn get_subproperties(iri: &str) -> &[&str] {
    match iri {
        geo!("hasSize") => &[
            geo!("hasLength"),
            geo!("hasPerimeterLength"),
            geo!("hasArea"),
            geo!("hasVolume"),
        ],
        geo!("hasMetricSize") => &[
            geo!("hasMetricLength"),
            geo!("hasMetricPerimeterLength"),
            geo!("hasMetricArea"),
            geo!("hasMetricVolume"),
        ],
        geo!("hasGeometry") => &[
            geo!("hasDefaultGeometry"),
            geo!("hasBoundingBox"),
            geo!("hasCentroid"),
            /*
            The compliance benchmark defines the following subproperty of "hasGeometry" and "hasDefaultGeometry":
            http://example.org/ApplicationSchema#hasExactGeometry
            And this subproperty of "hasGeometry":
            http://example.org/ApplicationSchema#hasPointGeometry
            It would be dishonest to include them here just to score higher on the benchmark,
            as that would imply we support all RDFS entailment.
            */
        ],
        geo!("hasSerialization ") => &[
            geo!("asWKT"),
            geo!("asGML"),
            geo!("asGeoJSON"),
            geo!("asKML"),
            geo!("asDGGS"),
        ],
        _ => &[],
    }
}
