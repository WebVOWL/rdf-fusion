#![cfg(test)]

use datafusion::logical_expr::{AggregateUDF, ScalarUDF};
use futures::StreamExt;
use geo::{Coord, CoordsIter, Polygon, coord};
use insta::assert_snapshot;
use rdf_fusion::execution::results::QueryResults;
use rdf_fusion::store::Store;
use rdf_fusion_common::{RdfFormat, Term};
use rdf_fusion_encoding::{
    RdfFusionEncodings,
    typed_family::{TypedFamilyEncodingRef, WktLiteral, parse_wkt_literal},
};
use rdf_fusion_execution::results::QueryResultsFormat;
use rdf_fusion_functions::{
    aggregates::{
        geo_bounding_box_udaf, geo_bounding_circle_udaf, geo_centroid_udaf,
        geo_concave_hull_udaf, geo_convex_hull_udaf, geo_union_udaf,
    },
    scalar::{
        error::SparqlUDFCreationError,
        geo::{
            coordinate::{get_x_udf, get_y_udf},
            egenhofer::{
                eh_contains_udf, eh_covered_by_udf, eh_covers_udf, eh_disjoint_udf,
                eh_equals_udf, eh_inside_udf, eh_meet_udf, eh_overlap_udf,
            },
            region_connection_calc::{
                rcc_dc_udf, rcc_ec_udf, rcc_eq_udf, rcc_ntpp_udf, rcc_ntppi_udf,
                rcc_po_udf, rcc_tpp_udf, rcc_tppi_udf,
            },
            simple_features::{
                sf_contains_udf, sf_crosses_udf, sf_disjoint_udf, sf_equals_udf,
                sf_intersects_udf, sf_overlaps_udf, sf_touches_udf, sf_within_udf,
            },
        },
    },
};
use rdf_fusion_storage::rdf_files::RdfFileScanOptions;
use regex::regex;
use std::{
    error::Error,
    iter::{once, zip},
    sync::Arc,
};
use wkt::Wkt;

const XSD_DOUBLE: &str = "http://www.w3.org/2001/XMLSchema#double";

// TODO: Always ensure first and last coordinate are different from each other
// TODO: Different winding orders will produce incorrect results. Currently, we do not detect this which silently leads to incorrect results.
const DATA: &str = r#"
@prefix ex: <http://example.com/> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .

ex:alice ex:location "<http://www.opengis.net/def/crs/EPSG/0/3857> POINT (10 20)"^^geo:wktLiteral .
ex:bob ex:location "<http://www.opengis.net/def/crs/EPSG/0/3857> POINT (5 2)"^^geo:wktLiteral .

ex:street ex:shape "<http://www.opengis.net/def/crs/EPSG/0/3857> LINESTRING(8 6, 14 2)"^^geo:wktLiteral .

# Geometry with clockwise winding order (all other here are counterclockwise)
# ex:park ex:shape "<http://www.opengis.net/def/crs/EPSG/0/3857> POLYGON ((0 0, 10 0, 10 10))"^^geo:wktLiteral .
# Same geometry with counterclockwise winding order
ex:park ex:shape "<http://www.opengis.net/def/crs/EPSG/0/3857> POLYGON ((0 0, 10 10, 10 0))"^^geo:wktLiteral .



ex:lake ex:shape "<http://www.opengis.net/def/crs/EPSG/0/3857> POLYGON ((6 2, 8 2, 8 4, 6 4))"^^geo:wktLiteral .

ex:right ex:shape "<http://www.opengis.net/def/crs/EPSG/0/3857> POLYGON((4 0, 4 4, 8 4, 8 0))"^^geo:wktLiteral .
ex:left ex:shape "<http://www.opengis.net/def/crs/EPSG/0/3857> POLYGON((0 0, 0 4, 4 4, 4 0))"^^geo:wktLiteral .
ex:left_id ex:shape "<http://www.opengis.net/def/crs/EPSG/0/3857> POLYGON((0 0, 0 4, 4 4, 4 0))"^^geo:wktLiteral .
ex:sep_pcs ex:shape "<http://www.opengis.net/def/crs/EPSG/0/3857> POLYGON((14 10, 14 14, 18 14, 18 10))"^^geo:wktLiteral .
"#;

const PREFIXES: &str = r#"
PREFIX ex:   <http://example.com/>
PREFIX geo:  <http://www.opengis.net/ont/geosparql#>
PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
"#;

async fn store_with_data() -> Result<Store, Box<dyn Error>> {
    let store = Store::new_in_memory().await;
    store
        .load_from_reader(
            DATA.as_bytes(),
            RdfFileScanOptions::with_format(RdfFormat::Turtle),
        )
        .await?;
    Ok(store)
}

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

async fn query_store_with_udaf(
    store: Store,
    udaf: impl Fn(TypedFamilyEncodingRef) -> AggregateUDF,
    query: &str,
) -> Result<String, Box<dyn Error>> {
    let context = store.context();
    let registry = context.functions();
    registry.register_udaf(Arc::new(udaf(Arc::clone(
        context.encodings().typed_family(),
    ))))?;
    let result = store.query(format!("{PREFIXES}\n{query}").as_str()).await?;
    let mut result_buffer = Vec::new();
    result
        .write(&mut result_buffer, QueryResultsFormat::Csv)
        .await?;
    let result = String::from_utf8(result_buffer)?;
    Ok(result)
}

async fn query_store_with_udf(
    store: Store,
    udaf: impl Fn(RdfFusionEncodings) -> Result<Arc<ScalarUDF>, SparqlUDFCreationError>,
    query: &str,
) -> Result<String, Box<dyn Error>> {
    let context = store.context();
    let registry = context.functions();
    registry.register_udf(udaf(context.encodings().clone())?)?;
    let result = store.query(format!("{PREFIXES}\n{query}").as_str()).await?;
    let mut result_buffer = Vec::new();
    result
        .write(&mut result_buffer, QueryResultsFormat::Csv)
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

// ------------- Aggregate

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_aggregate_union() -> Result<(), Box<dyn Error>> {
    let query = "
    SELECT (geof:aggUnion(?o) AS ?r1)
    WHERE {
        ?s ex:shape ?o
    }
    ";
    let result =
        query_store_with_udaf(store_with_data().await?, geo_union_udaf, query).await?;
    assert_snapshot!(result, @"
    r1
    \"<http://www.opengis.net/def/crs/EPSG/0/3857> MULTIPOLYGON(((0 4,0 0,10 0,10 10,4 4,0 4)),((14 14,14 10,18 10,18 14,14 14)))\"
    ");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_aggregate_bounding_box() -> Result<(), Box<dyn Error>> {
    let query = "
    SELECT (geof:aggBoundingBox(?o) AS ?r1)
    WHERE {
        ?s ex:shape ?o
    }
    ";
    let result =
        query_store_with_udaf(store_with_data().await?, geo_bounding_box_udaf, query)
            .await?;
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
        ?s ex:shape ?o
    }
    ";
    let result =
        query_store_with_udaf(store_with_data().await?, geo_bounding_circle_udaf, query)
            .await?;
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
        ?s ex:shape ?o
    }
    ";
    let result =
        query_store_with_udaf(store_with_data().await?, geo_centroid_udaf, query).await?;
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
        ?s ex:shape ?o
    }
    ";
    let result =
        query_store_with_udaf(store_with_data().await?, geo_concave_hull_udaf, query)
            .await?;
    assert_snapshot!(result, @"
    r1
    \"<http://www.opengis.net/def/crs/EPSG/0/3857> POLYGON((10 0,14 2,14 10,18 10,18 14,14 14,10 10,8 6,6 4,4 4,0 4,0 0,4 0,8 0,10 0))\"
    ");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_aggregate_convex() -> Result<(), Box<dyn Error>> {
    let query = "
    SELECT (geof:aggConvexHull(?o) AS ?r1)
    WHERE {
        ?s ex:shape ?o
    }
    ";
    let result =
        query_store_with_udaf(store_with_data().await?, geo_convex_hull_udaf, query)
            .await?;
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
        ex:park ex:shape ?park .
        ex:right ex:shape ?right .
        ex:left ex:shape ?left
    }
    ";
    let result =
        query_store_with_udf(store_with_data().await?, sf_contains_udf, query).await?;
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
        ex:park ex:shape ?park .
        ex:street ex:shape ?street .
        ex:left ex:shape ?left
    }
    ";
    let result =
        query_store_with_udf(store_with_data().await?, sf_crosses_udf, query).await?;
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
        ex:park ex:shape ?park .
        ex:sep_pcs ex:shape ?sep_pcs .
        ex:left ex:shape ?left
    }
    ";
    let result =
        query_store_with_udf(store_with_data().await?, sf_disjoint_udf, query).await?;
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
        ex:right ex:shape ?right .
        ex:left_id ex:shape ?left_id .
        ex:left ex:shape ?left
    }
    ";
    let result =
        query_store_with_udf(store_with_data().await?, sf_equals_udf, query).await?;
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
        ex:park ex:shape ?park .
        ex:sep_pcs ex:shape ?sep_pcs .
        ex:left ex:shape ?left
    }
    ";
    let result =
        query_store_with_udf(store_with_data().await?, sf_intersects_udf, query).await?;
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
        ex:park ex:shape ?park .
        ex:right ex:shape ?right .
        ex:left ex:shape ?left
    }
    ";
    let result =
        query_store_with_udf(store_with_data().await?, sf_overlaps_udf, query).await?;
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
        ex:park ex:shape ?park .
        ex:right ex:shape ?right .
        ex:left ex:shape ?left
    }
    ";
    let result =
        query_store_with_udf(store_with_data().await?, sf_touches_udf, query).await?;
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
        ex:park ex:shape ?park .
        ex:street ex:shape ?street .
        ex:right ex:shape ?right
    }
    ";
    let result =
        query_store_with_udf(store_with_data().await?, sf_within_udf, query).await?;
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
        ex:park ex:shape ?park .
        ex:sep_pcs ex:shape ?sep_pcs .
        ex:bob ex:location ?bob
    }
    ";
    let result =
        query_store_with_udf(store_with_data().await?, eh_contains_udf, query).await?;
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
        ex:park ex:shape ?park .
        ex:street ex:shape ?street .
        ex:right ex:shape ?right
    }
    ";
    let result =
        query_store_with_udf(store_with_data().await?, eh_covered_by_udf, query).await?;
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
        ex:park ex:shape ?park .
        ex:left ex:shape ?left .
        ex:right ex:shape ?right
    }
    ";
    let result =
        query_store_with_udf(store_with_data().await?, eh_covers_udf, query).await?;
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
        ex:park ex:shape ?park .
        ex:sep_pcs ex:shape ?sep_pcs .
        ex:right ex:shape ?right
    }
    ";
    let result =
        query_store_with_udf(store_with_data().await?, eh_disjoint_udf, query).await?;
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
        ex:park ex:shape ?park .
        ex:left ex:shape ?left .
        ex:left_id ex:shape ?left_id
    }
    ";
    let result =
        query_store_with_udf(store_with_data().await?, eh_equals_udf, query).await?;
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
        ex:park ex:shape ?park .
        ex:left ex:shape ?left .
        ex:right ex:shape ?right
    }
    ";
    let result =
        query_store_with_udf(store_with_data().await?, eh_meet_udf, query).await?;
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
        ex:park ex:shape ?park .
        ex:left ex:shape ?left .
        ex:right ex:shape ?right
    }
    ";
    let result =
        query_store_with_udf(store_with_data().await?, eh_overlap_udf, query).await?;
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
        ex:park ex:shape ?park .
        ex:sep_pcs ex:shape ?sep_pcs .
        ex:bob ex:location ?bob
    }
    ";
    let result =
        query_store_with_udf(store_with_data().await?, eh_inside_udf, query).await?;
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
        ex:park ex:shape ?park .
        ex:sep_pcs ex:shape ?sep_pcs .
        ex:left ex:shape ?left
    }
    ";
    let result =
        query_store_with_udf(store_with_data().await?, rcc_dc_udf, query).await?;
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
        ex:park ex:shape ?park .
        ex:right ex:shape ?right .
        ex:left ex:shape ?left
    }
    ";
    let result =
        query_store_with_udf(store_with_data().await?, rcc_ec_udf, query).await?;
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
        ex:right ex:shape ?right .
        ex:left_id ex:shape ?left_id .
        ex:left ex:shape ?left
    }
    ";
    let result =
        query_store_with_udf(store_with_data().await?, rcc_eq_udf, query).await?;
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
        ex:park ex:shape ?park .
        ex:lake ex:shape ?lake .
        ex:right ex:shape ?right
    }
    ";
    let result =
        query_store_with_udf(store_with_data().await?, rcc_ntpp_udf, query).await?;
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
        ex:park ex:shape ?park .
        ex:lake ex:shape ?lake .
        ex:right ex:shape ?right
    }
    ";
    let result =
        query_store_with_udf(store_with_data().await?, rcc_ntppi_udf, query).await?;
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
        ex:park ex:shape ?park .
        ex:right ex:shape ?right .
        ex:left ex:shape ?left
    }
    ";
    let result =
        query_store_with_udf(store_with_data().await?, rcc_po_udf, query).await?;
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
        ex:park ex:shape ?park .
        ex:street ex:shape ?street .
        ex:right ex:shape ?right
    }
    ";
    let result =
        query_store_with_udf(store_with_data().await?, rcc_tpp_udf, query).await?;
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
        ex:park ex:shape ?park .
        ex:street ex:shape ?street .
        ex:right ex:shape ?right
    }
    ";
    let result =
        query_store_with_udf(store_with_data().await?, rcc_tppi_udf, query).await?;
    assert_snapshot!(result, @"
    r1,r2
    true,false
    ");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_get_x_and_get_y_of_point() -> Result<(), Box<dyn Error>> {
    let store = store_with_data().await?;
    let context = store.context();
    let registry = context.functions();
    let udf_x = get_x_udf(context.encodings().clone())?;
    let udf_y = get_y_udf(context.encodings().clone())?;
    registry.register_udf(Arc::new(udf_x))?;
    registry.register_udf(Arc::new(udf_y))?;

    let rows = select(
        &store,
        "SELECT ?x ?y WHERE {
            ex:alice ex:location ?loc .
            BIND(geof:getX(?loc) AS ?x)
            BIND(geof:getY(?loc) AS ?y)
        }",
        &["x", "y"],
    )
    .await?;

    assert_eq!(rows.len(), 1);
    assert_double(&rows[0][0], 10.0);
    assert_double(&rows[0][1], 20.0);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_get_x_of_unsuppored_geometry_is_unbound() -> Result<(), Box<dyn Error>> {
    let store = store_with_data().await?;
    let context = store.context();
    let registry = context.functions();
    let udf = get_x_udf(context.encodings().clone())?;
    registry.register_udf(Arc::new(udf))?;

    let rows = select(
        &store,
        "SELECT ?x WHERE {
            ex:park ex:shape ?shape .
            BIND(geof:getX(?shape) AS ?x)
        }",
        &["x"],
    )
    .await?;

    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0][0], None);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_filter_on_coordinate() -> Result<(), Box<dyn Error>> {
    let store = store_with_data().await?;
    let context = store.context();
    let registry = context.functions();
    let udf = get_x_udf(context.encodings().clone())?;
    registry.register_udf(Arc::new(udf))?;

    let rows = select(
        &store,
        "SELECT ?s WHERE {
            ?s ?p ?geom .
            FILTER(geof:getX(?geom) > 5)
        }",
        &["s"],
    )
    .await?;

    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0][0].as_ref().map(ToString::to_string).as_deref(),
        Some("<http://example.com/alice>")
    );
    Ok(())
}
