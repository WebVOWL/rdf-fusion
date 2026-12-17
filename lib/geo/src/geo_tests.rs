#![cfg(test)]

use crate::constants::crs::{CRS84, WGS84};
use crate::util::projections::to_wm;
use crate::{
    ENTAILMENT, NO_OPTS, REWRITING, RdfFusionGeoExt, RdfFusionGeoExtConfig, WktLiteral,
    parse_wkt_literal,
};
use futures::StreamExt;
use geo::{Coord, CoordsIter, Polygon, coord, point};
use geo_traits::to_geo::ToGeoGeometry;
use insta::assert_snapshot;
use rdf_fusion::execution::results::QueryResults;
use rdf_fusion::store::Store;
use rdf_fusion_common::vocab::xsd;
use rdf_fusion_common::{RdfFormat, Term};
use rdf_fusion_execution::RdfFusionContextBuilder;
use rdf_fusion_execution::results::QueryResultsFormat;
use rdf_fusion_storage::rdf_files::RdfFileScanOptions;
use regex::regex;
use std::{
    error::Error,
    iter::{once, zip},
};
use wkt::Wkt;

// TODO: Always ensure first and last coordinate are different from each other
const XSD_DOUBLE: &str = "http://www.w3.org/2001/XMLSchema#double";

const GEO_WKT_LITERAL: &str = "http://www.opengis.net/ont/geosparql#wktLiteral";
const GEO_GML_LITERAL: &str = "http://www.opengis.net/ont/geosparql#gmlLiteral";
const GEO_GEOJSON_LITERAL: &str = "http://www.opengis.net/ont/geosparql#geoJSONLiteral";
const GEO_KML_LITERAL: &str = "http://www.opengis.net/ont/geosparql#kmlLiteral";

const DATA: &str = r#"
@prefix ex: <http://example.com/> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .

ex:alice ex:location "<http://www.opengis.net/def/crs/EPSG/0/3857> POINT (10 20)"^^geo:wktLiteral .
ex:bob ex:location "<http://www.opengis.net/def/crs/EPSG/0/3857> POINT (5 2)"^^geo:wktLiteral .
ex:carol ex:gmlLocation "<gml:Point xmlns:gml='http://www.opengis.net/gml/3.2'><gml:pos>3 1</gml:pos></gml:Point>"^^geo:gmlLiteral .

ex:street geo:asWKT "<http://www.opengis.net/def/crs/EPSG/0/3857> LINESTRING(8 6, 14 2)"^^geo:wktLiteral .

# Geometry with counterclockwise winding order
# ex:park ex:shape "<http://www.opengis.net/def/crs/EPSG/0/3857> POLYGON ((0 0, 10 0, 10 10))"^^geo:wktLiteral .
# Same geometry with clockwise winding order (like all other polygons here, except ex:lake)
ex:park ex:shape "<http://www.opengis.net/def/crs/EPSG/0/3857> POLYGON ((0 0, 10 10, 10 0))"^^geo:wktLiteral .

ex:lake geo:asWKT "<http://www.opengis.net/def/crs/EPSG/0/3857> POLYGON ((6 2, 8 2, 8 4, 6 4))"^^geo:wktLiteral .

ex:right geo:asWKT "<http://www.opengis.net/def/crs/EPSG/0/3857> POLYGON((4 0, 4 4, 8 4, 8 0))"^^geo:wktLiteral .
ex:left geo:asWKT "<http://www.opengis.net/def/crs/EPSG/0/3857> POLYGON((0 0, 0 4, 4 4, 4 0))"^^geo:wktLiteral .
ex:left_id geo:asWKT "<http://www.opengis.net/def/crs/EPSG/0/3857> POLYGON((0 0, 0 4, 4 4, 4 0))"^^geo:wktLiteral .
ex:sep_pcs geo:asWKT "<http://www.opengis.net/def/crs/EPSG/0/3857> POLYGON((14 10, 14 14, 18 14, 18 10))"^^geo:wktLiteral .
"#;

const GEOJSON_DATA: &str = r#"
@prefix ex: <http://example.com/> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .

ex:geojson_alice ex:location
  """{"type":"Point","coordinates":[10,20]}"""
  ^^geo:geoJSONLiteral .

ex:geojson_bob ex:location
  """{"type":"Point","coordinates":[5,2]}"""
  ^^geo:geoJSONLiteral .

ex:geojson_park geo:asWKT
  """{
    "type": "Polygon",
    "coordinates": [
      [
        [0, 0],
        [10, 0],
        [10, 10],
        [0, 0]
      ]
    ]
  }"""
  ^^geo:geoJSONLiteral .
"#;

const FEATURE_DATA: &str = r#"
@prefix ex: <http://example.com/> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .

ex:geojson_feature_alice ex:location
  """{
    "type": "Feature",
    "properties": {
      "name": "Alice"
    },
    "geometry": {
      "type": "Point",
      "coordinates": [12, 34]
    }
  }"""
  ^^geo:geoJSONLiteral .
"#;

const KML_POINT_DATA: &str = r#"
@prefix ex: <http://example.com/> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .

ex:kml_alice ex:location
  """<Point>
       <coordinates>10,20,0</coordinates>
     </Point>"""
  ^^geo:kmlLiteral .
"#;

const KML_WITHIN_DATA: &str = r#"
@prefix ex: <http://example.com/> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .

ex:kml_bob ex:location
  """<Point>
       <coordinates>5,2,0</coordinates>
     </Point>"""
  ^^geo:kmlLiteral .

ex:kml_park geo:asWKT
  """<Polygon>
       <outerBoundaryIs>
         <LinearRing>
           <coordinates>
             0,0,0 10,0,0 10,10,0 0,0,0
           </coordinates>
         </LinearRing>
       </outerBoundaryIs>
     </Polygon>"""
  ^^geo:kmlLiteral .
"#;

const KML_POINT_WKT_PARK_DATA: &str = r#"
@prefix ex: <http://example.com/> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .

ex:kml_bob ex:location
  """<Point><coordinates>5,2,0</coordinates></Point>"""
  ^^geo:kmlLiteral .

ex:wkt_park geo:asWKT
  "POLYGON ((0 0, 10 0, 10 10, 0 0))"
  ^^geo:wktLiteral .
"#;

const MIXED_POINT_DATA: &str = r#"
@prefix ex: <http://example.com/> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .

ex:wkt_person ex:location
  "POINT (5 2)"
  ^^geo:wktLiteral .

ex:geojson_person ex:location
  """{"type":"Point","coordinates":[5,2]}"""
  ^^geo:geoJSONLiteral .

ex:kml_person ex:location
  """<Point><coordinates>5,2,0</coordinates></Point>"""
  ^^geo:kmlLiteral .
"#;

const PREFIXES: &str = r#"
PREFIX ex:   <http://example.com/>
PREFIX geo:  <http://www.opengis.net/ont/geosparql#>
PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
"#;

async fn store_with_data() -> Result<Store, Box<dyn Error>> {
    store_with(DATA).await
}

async fn rewriting_store_with_data() -> Result<Store, Box<dyn Error>> {
    store_with_config(DATA, REWRITING).await
}

async fn entailment_store_with_data() -> Result<Store, Box<dyn Error>> {
    store_with_config(DATA, ENTAILMENT).await
}

/// Creates a store with the GeoSPARQL extension and the given Turtle data.
async fn store_with(data: &str) -> Result<Store, Box<dyn Error>> {
    store_with_config(data, NO_OPTS).await
}

/// Creates a store with the GeoSPARQL extension, the given Turtle data, and the given configuration.
async fn store_with_config(
    data: &str,

    config: RdfFusionGeoExtConfig,
) -> Result<Store, Box<dyn Error>> {
    let store: Store = RdfFusionContextBuilder::new()
        .in_memory()
        .with_geo(config)?
        .try_into()?;
    store
        .load_from_reader(
            std::io::Cursor::new(data.to_owned().into_bytes()),
            RdfFileScanOptions::with_format(RdfFormat::Turtle),
        )
        .await?;
    Ok(store)
}

/// Returns the bindings of the variables for each solution of the query.
async fn select(
    store: &Store,
    query: &str,
    vars: &[&str],
) -> Result<Vec<Vec<Option<Term>>>, Box<dyn Error>> {
    let QueryResults::Solutions(mut solutions) =
        store.query(&format!("{PREFIXES}{query}")).await?
    else {
        panic!("Expected QueryResults::Solutions");
    };

    let mut rows = Vec::new();
    while let Some(solution) = solutions.next().await {
        let solution = solution?;
        rows.push(vars.iter().map(|v| solution.get(*v).cloned()).collect());
    }
    Ok(rows)
}

fn assert_double(term: &Option<Term>, expected: f64) {
    let Some(Term::Literal(literal)) = term else {
        panic!("Expected a literal, got {term:?}");
    };
    assert_eq!(literal.datatype().as_str(), XSD_DOUBLE);
    assert_eq!(literal.value().parse::<f64>().unwrap(), expected);
}

async fn query_store(store: Store, query: &str) -> Result<String, Box<dyn Error>> {
    let result = store.query(format!("{PREFIXES}\n{query}").as_str()).await?;
    let mut result_buffer = Vec::new();
    result
        .write(&mut result_buffer, QueryResultsFormat::Csv)
        .await?;
    let result = String::from_utf8(result_buffer)?;
    Ok(result)
}

async fn query_store_xml(store: Store, query: &str) -> Result<String, Box<dyn Error>> {
    let result = store.query(format!("{PREFIXES}\n{query}").as_str()).await?;
    let mut result_buffer = Vec::new();
    result
        .write(&mut result_buffer, QueryResultsFormat::Xml)
        .await?;
    let result = String::from_utf8(result_buffer)?;
    Ok(result)
}

fn assert_close(actual: impl IntoIterator<Item = Coord>, expected: &[(f64, f64)]) {
    // FIXME: Projections introduce error. However, if all input geometries are of the same CRS,
    // we can skip the projection (which we don't do right now).
    const TOLERANCE: f64 = 0.05;

    zip(actual, expected).for_each(|(actual, (e_x, e_y))| {
        assert!(
            (actual.x - e_x).abs() < TOLERANCE && (actual.y - e_y).abs() < TOLERANCE,
            "{actual:?} is not within {TOLERANCE} of ({e_x}, {e_y})"
        );
    });
}

fn parse_polygon_str(input: &str) -> Polygon {
    let regex = regex!(r"(?:POLYGON|POINT)(?:\s*)\(*[\s\d,.-]*\)*");
    let wkt_str = regex.find(input).unwrap().as_str();
    let WktLiteral {
        crs: _,
        geometry: Wkt::Polygon(polygon),
    } = parse_wkt_literal(wkt_str).unwrap()
    else {
        panic!("expected POLYGON, got '{wkt_str}'")
    };
    polygon.into()
}

fn parse_point_str(input: &str) -> Coord {
    let regex = regex!(r"(?:POLYGON|POINT)(?:\s*)\(*[\s\d,.-]*\)*");
    let wkt_str = regex.find(input).unwrap().as_str();
    let WktLiteral {
        crs: _,
        geometry: Wkt::Point(point),
    } = parse_wkt_literal(wkt_str).unwrap()
    else {
        panic!("expected P, got '{wkt_str}'")
    };
    let c = point.coord().unwrap();
    coord! {x: c.x, y: c.y}
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_r12() -> Result<(), Box<dyn Error>> {
    let p1 = point!(x: 10.0, y:20.0);
    let p2 = point!(x: 20.0, y:10.0);
    let p1_wm = to_wm(p1.to_geometry(), CRS84)?;
    let p2_wm = to_wm(p2.to_geometry(), WGS84)?;

    assert_eq!(p1_wm, p2_wm);

    Ok(())
}

// ------------- Aggregate

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_aggregate_union() -> Result<(), Box<dyn Error>> {
    let query = "
    SELECT (geof:aggUnion(?o) AS ?r1)
    WHERE {
        ?s geo:asWKT ?o
    }
    ";
    let result = query_store(store_with_data().await?, query).await?;
    assert_snapshot!(result, @"
    r1
    \"<http://www.opengis.net/def/crs/EPSG/0/3857> MULTIPOLYGON(((0 4,0 0,10 0,10 10,4 4,0 4)),((14 14,14 10,18 10,18 14,14 14)))\"
    ");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_aggregate_union_of_mixed_winding_orders() -> Result<(), Box<dyn Error>>
{
    // The outer square is clockwise and the inner square counterclockwise.
    let store = store_with(
        r#"@prefix ex: <http://example.com/> .
        @prefix geo: <http://www.opengis.net/ont/geosparql#> .
        ex:outer ex:shape "<http://www.opengis.net/def/crs/EPSG/0/3857> POLYGON((0 0, 0 4, 4 4, 4 0, 0 0))"^^geo:wktLiteral .
        ex:inner ex:shape "<http://www.opengis.net/def/crs/EPSG/0/3857> POLYGON((1 1, 2 1, 2 2, 1 2, 1 1))"^^geo:wktLiteral ."#,
    )
    .await?;
    let query = "
    SELECT (geof:aggUnion(?o) AS ?r1)
    WHERE {
        ?s ex:shape ?o
    }
    ";
    let result = query_store(store, query).await?;
    assert_snapshot!(result, @"
    r1
    \"<http://www.opengis.net/def/crs/EPSG/0/3857> MULTIPOLYGON(((0 4,0 0,4 0,4 4,0 4)))\"
    ");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_difference_of_multipolygon_and_polygon() -> Result<(), Box<dyn Error>> {
    let store = store_with(
        r#"@prefix ex: <http://example.com/> .
        @prefix geo: <http://www.opengis.net/ont/geosparql#> .
        ex:left ex:shape "<http://www.opengis.net/def/crs/EPSG/0/3857> MULTIPOLYGON(((0 0, 4 0, 4 4, 0 4, 0 0)))"^^geo:wktLiteral .
        ex:right ex:shape "<http://www.opengis.net/def/crs/EPSG/0/3857> POLYGON((2 0, 6 0, 6 4, 2 4, 2 0))"^^geo:wktLiteral ."#,
    )
    .await?;
    let query = "
    SELECT (geof:difference(?l, ?r) AS ?left_minus_right) (geof:difference(?r, ?l) AS ?right_minus_left)
    WHERE {
        ex:left ex:shape ?l .
        ex:right ex:shape ?r .
    }
    ";
    let result = query_store(store, query).await?;
    assert_snapshot!(result, @r#"
    left_minus_right,right_minus_left
    "<http://www.opengis.net/def/crs/EPSG/0/3857> MULTIPOLYGON(((0 4,0 0,2 0,2 4,0 4)))","<http://www.opengis.net/def/crs/EPSG/0/3857> MULTIPOLYGON(((4 4,4 0,6 0,6 4,4 4)))"
    "#);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_aggregate_bounding_box() -> Result<(), Box<dyn Error>> {
    let query = "
    SELECT (geof:aggBoundingBox(?o) AS ?r1)
    WHERE {
        ?s geo:asWKT ?o
    }
    ";
    let result = query_store(store_with_data().await?, query).await?;
    assert_snapshot!(result, @"
    r1
    \"<http://www.opengis.net/def/crs/EPSG/0/3857> POLYGON((0 0,0 14,18 14,18 0,0 0))\"
    ");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_aggregate_bounding_circle() -> Result<(), Box<dyn Error>> {
    let query = "
    SELECT (geof:aggBoundingCircle(?o) AS ?r1)
    WHERE {
        ?s geo:asWKT ?o
    }
    ";
    let result = query_store(store_with_data().await?, query).await?;
    let polygon = parse_polygon_str(&result);
    let expected = [
        (21.26966, 7.0),
        (17.67596, 15.67596),
        (9.0, 19.26966),
        (0.32403, 15.675960577113536),
        (-3.2696611147682653, 7.000000000000002),
        (0.3240394228864627, -1.6759605771135337),
        (8.999999999999998, -5.269661114768265),
        (17.675960577113532, -1.6759605771135373),
        (21.269661114768265, 7.0),
    ];
    assert_close(polygon.coords_iter(), &expected);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_aggregate_centroid() -> Result<(), Box<dyn Error>> {
    let query = "
    SELECT (geof:aggCentroid(?o) AS ?r1)
    WHERE {
        ?s geo:asWKT ?o
    }
    ";
    let result = query_store(store_with_data().await?, query).await?;
    let point = parse_point_str(&result);
    let expected = [(6.615331179393388, 3.995232291833339)];
    assert_close(once(point), &expected);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_aggregate_concave_hull() -> Result<(), Box<dyn Error>> {
    let query = "
    SELECT (geof:aggConcaveHull(?o) AS ?r1)
    WHERE {
        ?s geo:asWKT ?o
    }
    ";
    let result = query_store(store_with_data().await?, query).await?;
    assert_snapshot!(result, @"
    r1
    \"<http://www.opengis.net/def/crs/EPSG/0/3857> POLYGON((10 0,14 2,14 10,18 10,18 14,14 14,10 10,8 6,6 4,4 4,0 4,0 0,8 0,10 0))\"
    ");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_aggregate_convex() -> Result<(), Box<dyn Error>> {
    let query = "
    SELECT (geof:aggConvexHull(?o) AS ?r1)
    WHERE {
        ?s geo:asWKT ?o
    }
    ";
    let result = query_store(store_with_data().await?, query).await?;
    assert_snapshot!(result, @"
    r1
    \"<http://www.opengis.net/def/crs/EPSG/0/3857> POLYGON((10 0,14 2,18 10,18 14,14 14,0 4,0 0,10 0))\"
    ");
    Ok(())
}

// ------------- Scalar

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_sf_contains() -> Result<(), Box<dyn Error>> {
    let query = "
    SELECT 
        (geof:sfContains(?park, ?right) AS ?r1)
        (geof:sfContains(?park, ?left) AS ?r2)
    WHERE {
        ex:park geo:asWKT ?park .
        ex:right geo:asWKT ?right .
        ex:left geo:asWKT ?left
    }
    ";
    let result = query_store(store_with_data().await?, query).await?;
    assert_snapshot!(result, @"
    r1,r2
    true,false
    ");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_sf_crosses() -> Result<(), Box<dyn Error>> {
    let query = "
    SELECT 
        (geof:sfCrosses(?street, ?park) AS ?r1)
        (geof:sfCrosses(?street, ?left) AS ?r2)
    WHERE {
        ex:park geo:asWKT ?park .
        ex:street geo:asWKT ?street .
        ex:left geo:asWKT ?left
    }
    ";
    let result = query_store(store_with_data().await?, query).await?;
    assert_snapshot!(result, @"
    r1,r2
    true,false
    ");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_sf_disjoint() -> Result<(), Box<dyn Error>> {
    let query = "
    SELECT 
        (geof:sfDisjoint(?sep_pcs, ?park) AS ?r1)
        (geof:sfDisjoint(?left, ?left) AS ?r2)
    WHERE {
        ex:park geo:asWKT ?park .
        ex:sep_pcs geo:asWKT ?sep_pcs .
        ex:left geo:asWKT ?left
    }
    ";
    let result = query_store(store_with_data().await?, query).await?;
    assert_snapshot!(result, @"
    r1,r2
    true,false
    ");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_sf_equals() -> Result<(), Box<dyn Error>> {
    let query = "
    SELECT 
        (geof:sfEquals(?left, ?left_id) AS ?r1)
        (geof:sfEquals(?left, ?right) AS ?r2)
    WHERE {
        ex:right geo:asWKT ?right .
        ex:left_id geo:asWKT ?left_id .
        ex:left geo:asWKT ?left
    }
    ";
    let result = query_store(store_with_data().await?, query).await?;
    assert_snapshot!(result, @"
    r1,r2
    true,false
    ");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_sf_intersects() -> Result<(), Box<dyn Error>> {
    let query = "
    SELECT 
        (geof:sfIntersects(?left, ?park) AS ?r1)
        (geof:sfIntersects(?sep_pcs, ?left) AS ?r2)
    WHERE {
        ex:park geo:asWKT ?park .
        ex:sep_pcs geo:asWKT ?sep_pcs .
        ex:left geo:asWKT ?left
    }
    ";
    let result = query_store(store_with_data().await?, query).await?;
    assert_snapshot!(result, @"
    r1,r2
    true,false
    ");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_sf_overlaps() -> Result<(), Box<dyn Error>> {
    let query = "
    SELECT 
        (geof:sfOverlaps(?left, ?park) AS ?r1)
        (geof:sfOverlaps(?right, ?left) AS ?r2)
    WHERE {
        ex:park geo:asWKT ?park .
        ex:right geo:asWKT ?right .
        ex:left geo:asWKT ?left
    }
    ";
    let result = query_store(store_with_data().await?, query).await?;
    assert_snapshot!(result, @"
    r1,r2
    true,false
    ");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_sf_touches() -> Result<(), Box<dyn Error>> {
    let query = "
    SELECT 
        (geof:sfTouches(?left, ?right) AS ?r1)
        (geof:sfTouches(?park, ?left) AS ?r2)
    WHERE {
        ex:park geo:asWKT ?park .
        ex:right geo:asWKT ?right .
        ex:left geo:asWKT ?left
    }
    ";
    let result = query_store(store_with_data().await?, query).await?;
    assert_snapshot!(result, @"
    r1,r2
    true,false
    ");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_sf_within() -> Result<(), Box<dyn Error>> {
    let query = "
    SELECT 
        (geof:sfWithin(?right, ?park) AS ?r1)
        (geof:sfWithin(?street, ?park) AS ?r2)
    WHERE {
        ex:park geo:asWKT ?park .
        ex:street geo:asWKT ?street .
        ex:right geo:asWKT ?right
    }
    ";
    let result = query_store(store_with_data().await?, query).await?;
    assert_snapshot!(result, @"
    r1,r2
    true,false
    ");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_eh_contains() -> Result<(), Box<dyn Error>> {
    let query = "
    SELECT 
        (geof:ehContains(?park, ?bob) AS ?r1)
        (geof:ehContains(?park, ?sep_pcs) AS ?r2)
    WHERE {
        ex:park geo:asWKT ?park .
        ex:sep_pcs geo:asWKT ?sep_pcs .
        ex:bob ex:location ?bob
    }
    ";
    let result = query_store(store_with_data().await?, query).await?;
    assert_snapshot!(result, @"
    r1,r2
    true,false
    ");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_eh_covered_by() -> Result<(), Box<dyn Error>> {
    let query = "
    SELECT 
        (geof:ehCoveredBy(?right, ?park) AS ?r1)
        (geof:ehCoveredBy(?street, ?park) AS ?r2)
    WHERE {
        ex:park geo:asWKT ?park .
        ex:street geo:asWKT ?street .
        ex:right geo:asWKT ?right
    }
    ";
    let result = query_store(store_with_data().await?, query).await?;
    assert_snapshot!(result, @"
    r1,r2
    true,false
    ");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_eh_covers() -> Result<(), Box<dyn Error>> {
    let query = "
    SELECT 
        (geof:ehCovers(?park, ?right) AS ?r1)
        (geof:ehCovers(?left, ?park) AS ?r2)
    WHERE {
        ex:park geo:asWKT ?park .
        ex:left geo:asWKT ?left .
        ex:right geo:asWKT ?right
    }
    ";
    let result = query_store(store_with_data().await?, query).await?;
    assert_snapshot!(result, @"
    r1,r2
    true,false
    ");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_eh_disjoint() -> Result<(), Box<dyn Error>> {
    let query = "
    SELECT 
        (geof:ehDisjoint(?sep_pcs, ?park) AS ?r1)
        (geof:ehDisjoint(?right, ?park) AS ?r2)
    WHERE {
        ex:park geo:asWKT ?park .
        ex:sep_pcs geo:asWKT ?sep_pcs .
        ex:right geo:asWKT ?right
    }
    ";
    let result = query_store(store_with_data().await?, query).await?;
    assert_snapshot!(result, @"
    r1,r2
    true,false
    ");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_eh_equals() -> Result<(), Box<dyn Error>> {
    let query = "
    SELECT 
        (geof:ehEquals(?left_id, ?left) AS ?r1)
        (geof:ehEquals(?left, ?park) AS ?r2)
    WHERE {
        ex:park geo:asWKT ?park .
        ex:left geo:asWKT ?left .
        ex:left_id geo:asWKT ?left_id
    }
    ";
    let result = query_store(store_with_data().await?, query).await?;
    assert_snapshot!(result, @"
    r1,r2
    true,false
    ");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_eh_meet() -> Result<(), Box<dyn Error>> {
    let query = "
    SELECT 
        (geof:ehMeet(?right, ?left) AS ?r1)
        (geof:ehMeet(?right, ?park) AS ?r2)
    WHERE {
        ex:park geo:asWKT ?park .
        ex:left geo:asWKT ?left .
        ex:right geo:asWKT ?right
    }
    ";
    let result = query_store(store_with_data().await?, query).await?;
    assert_snapshot!(result, @"
    r1,r2
    true,false
    ");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_eh_overlap() -> Result<(), Box<dyn Error>> {
    let query = "
    SELECT 
        (geof:ehOverlap(?left, ?park) AS ?r1)
        (geof:ehOverlap(?right, ?park) AS ?r2)
    WHERE {
        ex:park geo:asWKT ?park .
        ex:left geo:asWKT ?left .
        ex:right geo:asWKT ?right
    }
    ";
    let result = query_store(store_with_data().await?, query).await?;
    assert_snapshot!(result, @"
    r1,r2
    true,false
    ");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_eh_inside() -> Result<(), Box<dyn Error>> {
    let query = "
    SELECT 
        (geof:ehInside(?bob, ?park) AS ?r1)
        (geof:ehInside(?sep_pcs, ?park) AS ?r2)
    WHERE {
        ex:park geo:asWKT ?park .
        ex:sep_pcs geo:asWKT ?sep_pcs .
        ex:bob ex:location ?bob
    }
    ";
    let result = query_store(store_with_data().await?, query).await?;
    assert_snapshot!(result, @"
    r1,r2
    true,false
    ");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_rcc_diconnected() -> Result<(), Box<dyn Error>> {
    let query = "
    SELECT 
        (geof:rcc8dc(?sep_pcs, ?park) AS ?r1)
        (geof:rcc8dc(?left, ?left) AS ?r2)
    WHERE {
        ex:park geo:asWKT ?park .
        ex:sep_pcs geo:asWKT ?sep_pcs .
        ex:left geo:asWKT ?left
    }
    ";
    let result = query_store(store_with_data().await?, query).await?;
    assert_snapshot!(result, @"
    r1,r2
    true,false
    ");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_rcc_externally_connected() -> Result<(), Box<dyn Error>> {
    let query = "
    SELECT 
        (geof:rcc8ec(?left, ?right) AS ?r1)
        (geof:rcc8ec(?park, ?left) AS ?r2)
    WHERE {
        ex:park geo:asWKT ?park .
        ex:right geo:asWKT ?right .
        ex:left geo:asWKT ?left
    }
    ";
    let result = query_store(store_with_data().await?, query).await?;
    assert_snapshot!(result, @"
    r1,r2
    true,false
    ");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_rcc_equals() -> Result<(), Box<dyn Error>> {
    let query = "
    SELECT 
        (geof:rcc8eq(?left, ?left_id) AS ?r1)
        (geof:rcc8eq(?left, ?right) AS ?r2)
    WHERE {
        ex:right geo:asWKT ?right .
        ex:left_id geo:asWKT ?left_id .
        ex:left geo:asWKT ?left
    }
    ";
    let result = query_store(store_with_data().await?, query).await?;
    assert_snapshot!(result, @"
    r1,r2
    true,false
    ");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_rcc_nontangential_proper_part() -> Result<(), Box<dyn Error>> {
    let query = "
    SELECT 
        (geof:rcc8ntpp(?lake, ?park) AS ?r1)
        (geof:rcc8ntpp(?right, ?park) AS ?r2)
    WHERE {
        ex:park geo:asWKT ?park .
        ex:lake geo:asWKT ?lake .
        ex:right geo:asWKT ?right
    }
    ";
    let result = query_store(store_with_data().await?, query).await?;
    assert_snapshot!(result, @"
    r1,r2
    true,false
    ");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_rcc_nontangential_proper_part_inverse() -> Result<(), Box<dyn Error>> {
    let query = "
    SELECT 
        (geof:rcc8ntppi(?park, ?lake) AS ?r1)
        (geof:rcc8ntppi(?park, ?right) AS ?r2)
    WHERE {
        ex:park geo:asWKT ?park .
        ex:lake geo:asWKT ?lake .
        ex:right geo:asWKT ?right
    }
    ";
    let result = query_store(store_with_data().await?, query).await?;
    assert_snapshot!(result, @"
    r1,r2
    true,false
    ");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_rcc_partially_overlapping() -> Result<(), Box<dyn Error>> {
    let query = "
    SELECT 
        (geof:rcc8po(?left, ?park) AS ?r1)
        (geof:rcc8po(?right, ?left) AS ?r2)
    WHERE {
        ex:park geo:asWKT ?park .
        ex:right geo:asWKT ?right .
        ex:left geo:asWKT ?left
    }
    ";
    let result = query_store(store_with_data().await?, query).await?;
    assert_snapshot!(result, @"
    r1,r2
    true,false
    ");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_rcc_tangential_proper_part() -> Result<(), Box<dyn Error>> {
    let query = "
    SELECT 
        (geof:rcc8tpp(?right, ?park) AS ?r1)
        (geof:rcc8tpp(?street, ?park) AS ?r2)
    WHERE {
        ex:park geo:asWKT ?park .
        ex:street geo:asWKT ?street .
        ex:right geo:asWKT ?right
    }
    ";
    let result = query_store(store_with_data().await?, query).await?;
    assert_snapshot!(result, @"
    r1,r2
    true,false
    ");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_rcc_tangential_proper_part_inverse() -> Result<(), Box<dyn Error>> {
    let query = "
    SELECT 
        (geof:rcc8tppi(?park, ?right) AS ?r1)
        (geof:rcc8tppi(?park, ?street) AS ?r2)
    WHERE {
        ex:park geo:asWKT ?park .
        ex:street geo:asWKT ?street .
        ex:right geo:asWKT ?right
    }
    ";
    let result = query_store(store_with_data().await?, query).await?;
    assert_snapshot!(result, @"
    r1,r2
    true,false
    ");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_get_x_and_get_y_of_point() -> Result<(), Box<dyn Error>> {
    let query = "
    SELECT ?x ?y WHERE {
        ex:alice ex:location ?loc .
        BIND(geof:getX(?loc) AS ?x)
        BIND(geof:getY(?loc) AS ?y)
    }
    ";
    let result = query_store(store_with_data().await?, query).await?;
    assert_snapshot!(result, @"
    x,y
    10,20
    ");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_get_x_of_non_point_is_unbound() -> Result<(), Box<dyn Error>> {
    let query = "
    SELECT ?x (BOUND(?x) AS ?bound) WHERE {
        ex:park geo:asWKT ?shape .
        BIND(geof:getX(?shape) AS ?x)
    }
    ";
    let result = query_store(store_with_data().await?, query).await?;
    assert_snapshot!(result, @"
    x,bound
    ,false
    ");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_filter_on_coordinate() -> Result<(), Box<dyn Error>> {
    let query = "
    SELECT ?s WHERE {
        ?s ?p ?geom .
        FILTER(geof:getX(?geom) > 5)
    }
    ";
    let result = query_store(store_with_data().await?, query).await?;
    assert_snapshot!(result, @"
    s
    http://example.com/alice
    ");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_gml_point_within_wkt_polygon() -> Result<(), Box<dyn Error>> {
    let store = store_with_data().await?;

    let rows = select(
        &store,
        "SELECT ?x ?inside WHERE {
            ex:carol ex:gmlLocation ?loc .
            BIND(geof:getX(?loc) AS ?x)
            BIND(geof:sfWithin(?loc, \"POLYGON ((0 0, 10 0, 10 10, 0 0))\"^^geo:wktLiteral) AS ?inside)
        }",
        &["x", "inside"],
    )
    .await?;

    assert_eq!(rows.len(), 1);
    assert_double(&rows[0][0], 3.0);
    let Some(Term::Literal(literal)) = &rows[0][1] else {
        panic!("Expected a literal, got {:?}", rows[0][1]);
    };
    assert_eq!(literal.value(), "true");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geometry_keeps_its_lexical_form() -> Result<(), Box<dyn Error>> {
    let store = store_with_data().await?;

    let rows = select(
        &store,
        "SELECT ?g WHERE {
            { ex:alice ex:location ?loc } UNION { ex:carol ex:gmlLocation ?loc }
            BIND(IF(true, ?loc, ?loc) AS ?g)
        }",
        &["g"],
    )
    .await?;

    let mut values = rows
        .iter()
        .map(|row| {
            let Some(Term::Literal(literal)) = &row[0] else {
                panic!("Expected a literal, got {:?}", row[0]);
            };
            literal.value().to_owned()
        })
        .collect::<Vec<_>>();
    values.sort();
    assert_eq!(
        values,
        [
            "<gml:Point xmlns:gml='http://www.opengis.net/gml/3.2'><gml:pos>3 1</gml:pos></gml:Point>",
            "<http://www.opengis.net/def/crs/EPSG/0/3857> POINT (10 20)",
        ]
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_distinct_keeps_different_lexical_forms() -> Result<(), Box<dyn Error>> {
    let store = store_with_data().await?;

    let rows = select(
        &store,
        "SELECT DISTINCT ?g WHERE {
            VALUES ?loc { \"POINT (1 2)\"^^geo:wktLiteral \"POINT(1 2)\"^^geo:wktLiteral }
            BIND(IF(true, ?loc, ?loc) AS ?g)
        }",
        &["g"],
    )
    .await?;

    assert_eq!(rows.len(), 2);
    Ok(())
}

/// Returns the value of the literal and checks its datatype.
fn literal_value<'a>(term: &'a Option<Term>, datatype: &str) -> &'a str {
    let Some(Term::Literal(literal)) = term else {
        panic!("Expected a literal, got {term:?}");
    };
    assert_eq!(literal.datatype().as_str(), datatype);
    literal.value()
}

/// Returns the values of the `xsd:integer` literals in `rows`.
fn integer_values(rows: &[Vec<Option<Term>>]) -> Vec<Vec<&str>> {
    rows.iter()
        .map(|row| {
            row.iter()
                .map(|term| literal_value(term, xsd::INTEGER.as_str()))
                .collect()
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_converts_the_values_of_as_gml() -> Result<(), Box<dyn Error>> {
    // The arc would be linearized if the literal was written anew.
    // A GML 3.2 curve, which is returned as it is. Other GML literals would be written anew.
    let arc = "<gml:Curve gml:id='c' xmlns:gml='http://www.opengis.net/gml/3.2' srsName='http://www.opengis.net/def/crs/OGC/1.3/CRS84'><gml:segments><gml:Arc><gml:posList>1 0 0 1 -1 0</gml:posList></gml:Arc></gml:segments></gml:Curve>";
    let store = store_with(&format!(
        r#"@prefix ex: <http://example.com/> .
        @prefix geo: <http://www.opengis.net/ont/geosparql#> .
        ex:arc geo:asGML "{arc}"^^geo:gmlLiteral ."#
    ))
    .await?;

    let rows = select(
        &store,
        "SELECT ?gml ?wkt WHERE {
            ?geometry geo:asGML ?value .
            BIND(geof:asGML(?value) AS ?gml)
            BIND(geof:asWKT(?value) AS ?wkt)
        }",
        &["gml", "wkt"],
    )
    .await?;

    assert_eq!(rows.len(), 1);
    // GML literals are returned as they are.
    assert_eq!(literal_value(&rows[0][0], GEO_GML_LITERAL), arc);
    // As WKT, the half circle becomes a line string of 65 points.
    let wkt = literal_value(&rows[0][1], GEO_WKT_LITERAL);
    assert!(wkt.starts_with("LINESTRING(1 0,"), "{wkt}");
    assert!(wkt.ends_with(",-1 0)"), "{wkt}");
    assert_eq!(wkt.matches(',').count(), 64, "{wkt}");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_as_gml_function() -> Result<(), Box<dyn Error>> {
    let store = store_with_data().await?;

    let rows = select(
        &store,
        r#"SELECT ?gml ?profiled ?unsupported ?web_mercator WHERE {
            BIND("POINT (10 20)"^^geo:wktLiteral AS ?loc)
            BIND(geof:asGML(?loc) AS ?gml)
            BIND(geof:asGML(?loc, "3.2.1") AS ?profiled)
            BIND(geof:asGML(?loc, "2.1.2") AS ?unsupported)
            ex:alice ex:location ?alice .
            BIND(geof:asGML(?alice) AS ?web_mercator)
        }"#,
        &["gml", "profiled", "unsupported", "web_mercator"],
    )
    .await?;

    let expected = r#"<gml:Point gml:id="g0" xmlns:gml="http://www.opengis.net/gml/3.2" srsName="http://www.opengis.net/def/crs/OGC/1.3/CRS84"><gml:pos>10 20</gml:pos></gml:Point>"#;
    assert_eq!(rows.len(), 1);
    assert_eq!(literal_value(&rows[0][0], GEO_GML_LITERAL), expected);
    assert_eq!(literal_value(&rows[0][1], GEO_GML_LITERAL), expected);
    assert_eq!(rows[0][2], None);
    // The coordinate reference system is kept.
    assert_eq!(
        literal_value(&rows[0][3], GEO_GML_LITERAL),
        r#"<gml:Point gml:id="g0" xmlns:gml="http://www.opengis.net/gml/3.2" srsName="http://www.opengis.net/def/crs/EPSG/0/3857"><gml:pos>10 20</gml:pos></gml:Point>"#
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_as_wkt_function() -> Result<(), Box<dyn Error>> {
    let store = store_with_data().await?;

    let rows = select(
        &store,
        "SELECT ?wkt ?roundtrip ?web_mercator WHERE {
            ex:carol ex:gmlLocation ?carol .
            ex:alice ex:location ?alice .
            BIND(geof:asWKT(?carol) AS ?wkt)
            BIND(geof:asWKT(geof:asGML(\"POINT (10 20)\"^^geo:wktLiteral)) AS ?roundtrip)
            BIND(geof:asWKT(?alice) AS ?web_mercator)
        }",
        &["wkt", "roundtrip", "web_mercator"],
    )
    .await?;

    assert_eq!(rows.len(), 1);
    assert_eq!(literal_value(&rows[0][0], GEO_WKT_LITERAL), "POINT(3 1)");
    assert_eq!(literal_value(&rows[0][1], GEO_WKT_LITERAL), "POINT(10 20)");
    // WKT literals are returned as they are, including their coordinate reference system.
    assert_eq!(
        literal_value(&rows[0][2], GEO_WKT_LITERAL),
        "<http://www.opengis.net/def/crs/EPSG/0/3857> POINT (10 20)"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_as_geojson_and_as_kml_functions() -> Result<(), Box<dyn Error>> {
    let store = store_with(
        r#"@prefix ex: <http://example.com/> .
        @prefix geo: <http://www.opengis.net/ont/geosparql#> .
        ex:a geo:asWKT "POINT Z (1 2 3)"^^geo:wktLiteral .
        ex:b geo:asWKT """{"type":"Feature","properties":{},"geometry":{"type":"LineString","coordinates":[[0,0],[1,1,5]]}}"""^^geo:geoJSONLiteral .
        ex:c geo:asWKT "<Placemark><name>A</name><Point><coordinates>3,4</coordinates></Point></Placemark>"^^geo:kmlLiteral .
        ex:d geo:asWKT "POINT M (1 2 3)"^^geo:wktLiteral ."#)
    .await?;

    let rows = select(
        &store,
        "SELECT ?s ?geojson ?kml WHERE {
            ?s geo:asWKT ?shape .
            BIND(geof:asGeoJSON(?shape) AS ?geojson)
            BIND(geof:asKML(?shape) AS ?kml)
        }
        ORDER BY ?s",
        &["s", "geojson", "kml"],
    )
    .await?;

    assert_eq!(rows.len(), 4);
    let expected = [
        (
            r#"{"type":"Point","coordinates":[1,2,3]}"#,
            r#"<Point xmlns="http://www.opengis.net/kml/2.2"><coordinates>1,2,3</coordinates></Point>"#,
        ),
        // The missing Z value is 0.
        (
            r#"{"type":"LineString","coordinates":[[0,0,0],[1,1,5]]}"#,
            r#"<LineString xmlns="http://www.opengis.net/kml/2.2"><coordinates>0,0,0 1,1,5</coordinates></LineString>"#,
        ),
        (
            r#"{"type":"Point","coordinates":[3,4]}"#,
            r#"<Point xmlns="http://www.opengis.net/kml/2.2"><coordinates>3,4</coordinates></Point>"#,
        ),
    ];
    for (row, (geojson, kml)) in rows.iter().zip(expected) {
        assert_eq!(literal_value(&row[1], GEO_GEOJSON_LITERAL), geojson);
        assert_eq!(literal_value(&row[2], GEO_KML_LITERAL), kml);
    }
    // Neither format has M values.
    assert_eq!(rows[3][1..], [None, None]);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_get_x_from_geojson_point() -> Result<(), Box<dyn Error>> {
    let store = store_with(GEOJSON_DATA).await?;

    let rows = select(
        &store,
        "SELECT ?x WHERE {
            ex:geojson_alice ex:location ?loc .
            BIND(geof:getX(?loc) AS ?x)
        }",
        &["x"],
    )
    .await?;

    assert_eq!(rows.len(), 1);
    assert_double(&rows[0][0], 10.0);

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_get_x_from_geojson_feature() -> Result<(), Box<dyn Error>> {
    let store = store_with(FEATURE_DATA).await?;

    let rows = select(
        &store,
        "SELECT ?x WHERE {
            ex:geojson_feature_alice ex:location ?loc .
            BIND(geof:getX(?loc) AS ?x)
        }",
        &["x"],
    )
    .await?;

    assert_eq!(rows.len(), 1);
    assert_double(&rows[0][0], 12.0);

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_mixed_wkt_and_geojson_points() -> Result<(), Box<dyn Error>> {
    let store = store_with(&format!("{DATA}{GEOJSON_DATA}")).await?;

    let rows = select(
        &store,
        "SELECT ?person WHERE {
            ?person ex:location ?location .
            FILTER(geof:getX(?location) > 5)
        }",
        &["person"],
    )
    .await?;

    assert_eq!(rows.len(), 2);

    let people = rows
        .iter()
        .filter_map(|row| row[0].as_ref().map(ToString::to_string))
        .collect::<Vec<_>>();

    assert!(people.contains(&"<http://example.com/alice>".to_string()));
    assert!(people.contains(&"<http://example.com/geojson_alice>".to_string()));

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geojson_point_within_geojson_polygon() -> Result<(), Box<dyn Error>> {
    let store = store_with(GEOJSON_DATA).await?;

    let rows = select(
        &store,
        "SELECT ?inside WHERE {
            ex:geojson_bob ex:location ?point .
            ex:geojson_park geo:asWKT ?park .
            BIND(geof:sfWithin(?point, ?park) AS ?inside)
        }",
        &["inside"],
    )
    .await?;

    assert_eq!(rows.len(), 1);

    let Some(Term::Literal(literal)) = &rows[0][0] else {
        panic!("Expected a literal, got {:?}", rows[0][0]);
    };

    assert_eq!(literal.value(), "true");

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_get_x_from_kml_point() -> Result<(), Box<dyn Error>> {
    let store = store_with(KML_POINT_DATA).await?;

    let rows = select(
        &store,
        "SELECT ?x WHERE {
            ex:kml_alice ex:location ?location .
            BIND(geof:getX(?location) AS ?x)
        }",
        &["x"],
    )
    .await?;

    assert_eq!(rows.len(), 1);
    assert_double(&rows[0][0], 10.0);

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_kml_point_within_kml_polygon() -> Result<(), Box<dyn Error>> {
    let store = store_with(KML_WITHIN_DATA).await?;

    let rows = select(
        &store,
        "SELECT ?inside WHERE {
            ex:kml_bob ex:location ?point .
            ex:kml_park geo:asWKT ?park .
            BIND(geof:sfWithin(?point, ?park) AS ?inside)
        }",
        &["inside"],
    )
    .await?;

    assert_eq!(rows.len(), 1);

    let Some(Term::Literal(literal)) = &rows[0][0] else {
        panic!("Expected a boolean literal, got {:?}", rows[0][0]);
    };

    assert_eq!(literal.value(), "true");

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_kml_point_within_wkt_polygon() -> Result<(), Box<dyn Error>> {
    let store = store_with(KML_POINT_WKT_PARK_DATA).await?;

    let rows = select(
        &store,
        "SELECT ?inside WHERE {
            ex:kml_bob ex:location ?point .
            ex:wkt_park geo:asWKT ?park .
            BIND(geof:sfWithin(?point, ?park) AS ?inside)
        }",
        &["inside"],
    )
    .await?;

    assert_eq!(rows.len(), 1);

    let Some(Term::Literal(literal)) = &rows[0][0] else {
        panic!("Expected a boolean literal, got {:?}", rows[0][0]);
    };

    assert_eq!(literal.value(), "true");

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_mixed_wkt_geojson_and_kml_points() -> Result<(), Box<dyn Error>> {
    let store = store_with(MIXED_POINT_DATA).await?;

    let rows = select(
        &store,
        "SELECT ?person WHERE {
            ?person ex:location ?location .
            FILTER(geof:getX(?location) > 4.9)
            FILTER(geof:getX(?location) < 5.1)
        }",
        &["person"],
    )
    .await?;

    let mut people = rows
        .iter()
        .filter_map(|row| row[0].as_ref().map(ToString::to_string))
        .collect::<Vec<_>>();

    people.sort();

    assert_eq!(
        people,
        vec![
            "<http://example.com/geojson_person>",
            "<http://example.com/kml_person>",
            "<http://example.com/wkt_person>",
        ]
    );

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geometry_type_is_parsed_from_the_literal() -> Result<(), Box<dyn Error>> {
    // GeoArrow stores the collection as a point, and cannot convert an empty point.
    let store = store_with(
        r#"@prefix ex: <http://example.com/> .
        @prefix geo: <http://www.opengis.net/ont/geosparql#> .
        ex:collection geo:asWKT "GEOMETRYCOLLECTION (POINT (1 2))"^^geo:wktLiteral .
        ex:empty geo:asWKT "POINT EMPTY"^^geo:wktLiteral ."#,
    )
    .await?;

    let rows = select(
        &store,
        "SELECT ?shape ?type WHERE {
            ?s geo:asWKT ?shape .
            BIND(geof:geometryType(?shape) AS ?type)
        }
        ORDER BY ?s",
        &["shape", "type"],
    )
    .await?;

    assert_eq!(rows.len(), 2);
    assert_eq!(
        literal_value(&rows[0][1], xsd::ANY_URI.as_str()),
        "http://www.opengis.net/ont/sf#GeometryCollection"
    );
    assert_eq!(
        literal_value(&rows[1][1], xsd::ANY_URI.as_str()),
        "http://www.opengis.net/ont/sf#Point"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_get_srid_returns_any_uri_literals() -> Result<(), Box<dyn Error>> {
    // The GML literal is the one of the GeoSPARQL compliance benchmark (R20).
    let store = store_with(
        r#"@prefix ex: <http://example.com/> .
        @prefix geo: <http://www.opengis.net/ont/geosparql#> .
        ex:a geo:asWKT "POINT (-83.4 34.3)"^^geo:wktLiteral .
        ex:b geo:asWKT "<http://www.opengis.net/def/crs/EPSG/0/4326> POINT (34.3 -83.4)"^^geo:wktLiteral .
        ex:c geo:asWKT "<gml:Point xmlns:gml='http://www.opengis.net/ont/gml' srsName='http://www.opengis.net/def/crs/OGC/1.3/CRS84'><gml:pos>-83.4 34.3</gml:pos></gml:Point>"^^geo:gmlLiteral .
        ex:d geo:asWKT "garbage"^^geo:wktLiteral ."#,
    )
    .await?;

    let rows = select(
        &store,
        "SELECT ?srid WHERE {
            ?s geo:asWKT ?shape .
            BIND(geof:getSRID(?shape) AS ?srid)
        }
        ORDER BY ?s",
        &["srid"],
    )
    .await?;

    assert_eq!(rows.len(), 4);
    assert_eq!(literal_value(&rows[0][0], xsd::ANY_URI.as_str()), CRS84);
    assert_eq!(literal_value(&rows[1][0], xsd::ANY_URI.as_str()), WGS84);
    assert_eq!(literal_value(&rows[2][0], xsd::ANY_URI.as_str()), CRS84);
    // An invalid literal is unbound, and does not fail the query.
    assert_eq!(rows[3][0], None);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_invalid_geojson_and_kml_literals_are_unbound() -> Result<(), Box<dyn Error>>
{
    // The kml crate hung on an unclosed element and panicked on a point whose last coordinates
    // are empty, and the geojson crate panicked on a position with a single value.
    let store = store_with(
        r#"@prefix ex: <http://example.com/> .
        @prefix geo: <http://www.opengis.net/ont/geosparql#> .
        ex:a geo:asWKT "<Point><coordinates>1,2</coordinates>"^^geo:kmlLiteral .
        ex:b geo:asWKT "<Point><coordinates>1,2</coordinates><coordinates></coordinates></Point>"^^geo:kmlLiteral .
        ex:c geo:asWKT """{"type":"LineString","coordinates":[[1],[2,3]]}"""^^geo:geoJSONLiteral .
        ex:d geo:asWKT "<foo>bar</foo>"^^geo:kmlLiteral .
        ex:e geo:asWKT "<Point><coordinates>NaN,2</coordinates></Point>"^^geo:kmlLiteral .
        ex:f geo:asWKT "<MultiGeometry><Point><coordinates>1,2,3</coordinates></Point></MultiGeometry>"^^geo:kmlLiteral ."#
   )
    .await?;

    let rows = select(
        &store,
        "SELECT ?s ?x ?wkt ?type WHERE {
            ?s geo:asWKT ?shape .
            BIND(geof:getX(?shape) AS ?x)
            BIND(geof:asWKT(?shape) AS ?wkt)
            BIND(geof:geometryType(?shape) AS ?type)
        }
        ORDER BY ?s",
        &["s", "x", "wkt", "type"],
    )
    .await?;

    assert_eq!(rows.len(), 6);
    // The invalid literals are unbound for all functions.
    for row in &rows[..5] {
        assert_eq!(row[1..], [None, None, None], "{row:?}");
    }
    // A multi geometry with a single member stays a collection, and keeps its Z value.
    assert_eq!(
        literal_value(&rows[5][2], GEO_WKT_LITERAL),
        "GEOMETRYCOLLECTION Z(POINT Z(1 2 3))"
    );
    assert_eq!(
        literal_value(&rows[5][3], xsd::ANY_URI.as_str()),
        "http://www.opengis.net/ont/sf#GeometryCollection"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_sf_within_query_rewrite() -> Result<(), Box<dyn Error>> {
    let query1 = "
    SELECT ?s1 ?s2 WHERE {
        ?s1 geo:asWKT ?o1 .
        ?s2 geo:asWKT ?o2 .
        ?s1 geo:sfWithin ?s2 .
    } ORDER BY ?s1 ?s2
    ";
    let query2 = "
    SELECT ?s1 ?s2 WHERE {
        ?s1 geo:asWKT ?o1 .
        ?s2 geo:asWKT ?o2 .
        FILTER(geof:sfWithin(?o1, ?o2))
    } ORDER BY ?s1 ?s2
    ";
    let result1 = query_store(rewriting_store_with_data().await?, query1).await?;
    let answers1 = query_store(rewriting_store_with_data().await?, query2).await?;
    assert_eq!(result1, answers1);

    let query3 = "
    SELECT ?s1 WHERE {
        ?s1 geo:asWKT ?o1 .
        ex:right geo:sfWithin ?s1 .
    } ORDER BY ?s1
    ";
    let query4 = "
    SELECT ?s1 WHERE {
        ?s1 geo:asWKT ?o1 .
        ex:right geo:asWKT ?right .
        FILTER(geof:sfWithin(?right, ?o1))
    } ORDER BY ?s1
    ";
    let result2 = query_store(rewriting_store_with_data().await?, query3).await?;
    let answers2 = query_store(rewriting_store_with_data().await?, query4).await?;
    assert_eq!(result2, answers2);

    let query5 = "
    SELECT ?s1 WHERE {
        ?s1 geo:asWKT ?o1 .
        ?s1 geo:sfWithin ex:right .
    } ORDER BY ?s1
    ";
    let query6 = "
    SELECT ?s1 WHERE {
        ?s1 geo:asWKT ?o1 .
        ex:right geo:asWKT ?right .
        FILTER(geof:sfWithin(?o1, ?right))
    } ORDER BY ?s1
    ";
    let result3 = query_store(rewriting_store_with_data().await?, query5).await?;
    let answers3 = query_store(rewriting_store_with_data().await?, query6).await?;
    assert_eq!(result3, answers3);

    let query7 = "
    SELECT ?s1 WHERE {
        ex:right geo:sfWithin ?s1 .
    } ORDER BY ?s1
    ";
    let query8 = "
    SELECT ?s1 WHERE {
        ?s1 geo:asWKT ?o1 .
        ex:right geo:asWKT ?right .
        FILTER(geof:sfWithin(?right, ?o1))
    } ORDER BY ?s1
    ";
    let result4 = query_store(rewriting_store_with_data().await?, query7).await?;
    let answers4 = query_store(rewriting_store_with_data().await?, query8).await?;
    assert_eq!(result4, answers4);
    Ok(())
}
async fn test_dimension_functions_return_integer_literals() -> Result<(), Box<dyn Error>>
{
    let store = store_with(
        r#"@prefix ex: <http://example.com/> .
        @prefix geo: <http://www.opengis.net/ont/geosparql#> .
        ex:a ex:shape "POINT (1 2)"^^geo:wktLiteral .
        ex:b ex:shape "LINESTRING Z (0 0 0, 1 1 1)"^^geo:wktLiteral .
        ex:c ex:shape "MULTIPOLYGON (((0 0, 1 0, 1 1, 0 0)), ((2 2, 3 2, 3 3, 2 2)))"^^geo:wktLiteral .
        ex:d ex:shape "POINT M (1 2 3)"^^geo:wktLiteral ."#,
    )
    .await?;

    let rows = select(
        &store,
        "SELECT ?coordinateDimension ?dimension ?numGeometries ?spatialDimension WHERE {
            ?s ex:shape ?shape .
            BIND(geof:coordinateDimension(?shape) AS ?coordinateDimension)
            BIND(geof:dimension(?shape) AS ?dimension)
            BIND(geof:numGeometries(?shape) AS ?numGeometries)
            BIND(geof:spatialDimension(?shape) AS ?spatialDimension)
        }
        ORDER BY ?s",
        &[
            "coordinateDimension",
            "dimension",
            "numGeometries",
            "spatialDimension",
        ],
    )
    .await?;

    let values = integer_values(&rows);
    assert_eq!(
        values,
        [
            ["2", "0", "1", "2"],
            ["3", "1", "1", "3"],
            ["2", "2", "2", "2"],
            ["3", "0", "1", "2"],
        ]
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_dimension_functions_of_empty_points() -> Result<(), Box<dyn Error>> {
    let store = store_with(
        r#"@prefix ex: <http://example.com/> .
        @prefix geo: <http://www.opengis.net/ont/geosparql#> .
        ex:a ex:shape "POINT EMPTY"^^geo:wktLiteral .
        ex:b ex:shape "GEOMETRYCOLLECTION (POINT EMPTY, LINESTRING (0 0, 1 1))"^^geo:wktLiteral ."#,
    )
    .await?;

    let rows = select(
        &store,
        "SELECT ?dimension ?numGeometries WHERE {
            ?s ex:shape ?shape .
            BIND(geof:dimension(?shape) AS ?dimension)
            BIND(geof:numGeometries(?shape) AS ?numGeometries)
        }
        ORDER BY ?s",
        &["dimension", "numGeometries"],
    )
    .await?;

    let values = integer_values(&rows);
    assert_eq!(values, [["0", "1"], ["1", "2"]]);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_distance_in_qudt_but_not_ogc_units() -> Result<(), Box<dyn Error>> {
    let store = store_with(
        r#"@prefix ex: <http://example.com/> .
        @prefix geo: <http://www.opengis.net/ont/geosparql#> .
        ex:a ex:shape "<http://www.opengis.net/def/crs/EPSG/0/3857> POINT (0 0)"^^geo:wktLiteral .
        ex:b ex:shape "<http://www.opengis.net/def/crs/EPSG/0/3857> POINT (3 4)"^^geo:wktLiteral ."#,
    )
    .await?;
    let distance_query = |uom: &str| {
        format!(
            "SELECT ?distance WHERE {{
                ex:a ex:shape ?a .
                ex:b ex:shape ?b .
                BIND(geof:distance(?a, ?b, <{uom}>) AS ?distance)
            }}"
        )
    };

    let rows = select(
        &store,
        &distance_query("http://qudt.org/vocab/unit/KiloM"),
        &["distance"],
    )
    .await?;
    assert_eq!(rows.len(), 1);
    assert_double(&rows[0][0], 0.005);

    // The OGC units are rejected until distances are measured on the ground.
    let error = select(
        &store,
        &distance_query("http://www.opengis.net/def/uom/OGC/1.0/metre"),
        &["distance"],
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(error.contains("Unsupported UoM"), "{error}");
    Ok(())
}
