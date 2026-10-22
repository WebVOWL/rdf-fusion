#![cfg(test)]

use geo::{Coord, CoordsIter, Polygon, coord};
use insta::assert_snapshot;
use rdf_fusion::store::{Store, StoreBuilder};
use rdf_fusion_common::RdfFormat;
use rdf_fusion_execution::results::QueryResultsFormat;
use rdf_fusion_geo::{RdfFusionGeoExt, WktLiteral, parse_wkt_literal};
use rdf_fusion_storage::rdf_files::RdfFileScanOptions;
use regex::regex;
use std::{
    error::Error,
    iter::{once, zip},
};
use wkt::Wkt;

// TODO: Always ensure first and last coordinate are different from each other
// TODO: Different winding orders will produce incorrect results. Currently, we do not detect this which silently leads to incorrect results.
const DATA: &str = r#"
@prefix ex: <http://example.com/> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .

ex:alice ex:location "<http://www.opengis.net/def/crs/EPSG/0/3857> POINT (10 20)"^^geo:wktLiteral .
ex:bob ex:location "<http://www.opengis.net/def/crs/EPSG/0/3857> POINT (5 2)"^^geo:wktLiteral .
ex:carol ex:gmlLocation "<gml:Point xmlns:gml='http://www.opengis.net/gml/3.2'><gml:pos>3 1</gml:pos></gml:Point>"^^geo:gmlLiteral .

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
    let store = StoreBuilder::new()
        .in_memory()
        .with_extension(RdfFusionGeoExt)
        .build()?;
    store
        .load_from_reader(
            DATA.as_bytes(),
            RdfFileScanOptions::with_format(RdfFormat::Turtle),
        )
        .await?;
    Ok(store)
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
    let result = query_store(store_with_data().await?, query).await?;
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
        ?s ex:shape ?o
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
        ?s ex:shape ?o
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
        ?s ex:shape ?o
    }
    ";
    let result = query_store(store_with_data().await?, query).await?;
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
        ex:park ex:shape ?park .
        ex:right ex:shape ?right .
        ex:left ex:shape ?left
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
        ex:park ex:shape ?park .
        ex:street ex:shape ?street .
        ex:left ex:shape ?left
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
        ex:park ex:shape ?park .
        ex:sep_pcs ex:shape ?sep_pcs .
        ex:left ex:shape ?left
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
        ex:right ex:shape ?right .
        ex:left_id ex:shape ?left_id .
        ex:left ex:shape ?left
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
        ex:park ex:shape ?park .
        ex:sep_pcs ex:shape ?sep_pcs .
        ex:left ex:shape ?left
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
        ex:park ex:shape ?park .
        ex:right ex:shape ?right .
        ex:left ex:shape ?left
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
        ex:park ex:shape ?park .
        ex:right ex:shape ?right .
        ex:left ex:shape ?left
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
        ex:park ex:shape ?park .
        ex:street ex:shape ?street .
        ex:right ex:shape ?right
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
        ex:park ex:shape ?park .
        ex:sep_pcs ex:shape ?sep_pcs .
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
        ex:park ex:shape ?park .
        ex:street ex:shape ?street .
        ex:right ex:shape ?right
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
        ex:park ex:shape ?park .
        ex:left ex:shape ?left .
        ex:right ex:shape ?right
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
        ex:park ex:shape ?park .
        ex:sep_pcs ex:shape ?sep_pcs .
        ex:right ex:shape ?right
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
        ex:park ex:shape ?park .
        ex:left ex:shape ?left .
        ex:left_id ex:shape ?left_id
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
        ex:park ex:shape ?park .
        ex:left ex:shape ?left .
        ex:right ex:shape ?right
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
        ex:park ex:shape ?park .
        ex:left ex:shape ?left .
        ex:right ex:shape ?right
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
        ex:park ex:shape ?park .
        ex:sep_pcs ex:shape ?sep_pcs .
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
        ex:park ex:shape ?park .
        ex:sep_pcs ex:shape ?sep_pcs .
        ex:left ex:shape ?left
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
        ex:park ex:shape ?park .
        ex:right ex:shape ?right .
        ex:left ex:shape ?left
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
        ex:right ex:shape ?right .
        ex:left_id ex:shape ?left_id .
        ex:left ex:shape ?left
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
        ex:park ex:shape ?park .
        ex:lake ex:shape ?lake .
        ex:right ex:shape ?right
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
        ex:park ex:shape ?park .
        ex:lake ex:shape ?lake .
        ex:right ex:shape ?right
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
        ex:park ex:shape ?park .
        ex:right ex:shape ?right .
        ex:left ex:shape ?left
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
        ex:park ex:shape ?park .
        ex:street ex:shape ?street .
        ex:right ex:shape ?right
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
        ex:park ex:shape ?park .
        ex:street ex:shape ?street .
        ex:right ex:shape ?right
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
        ex:park ex:shape ?shape .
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
    let context = store.context();
    let registry = context.functions();
    registry.register_udf(Arc::new(get_x_udf(context.encodings().clone())?))?;
    registry.register_udf(sf_within_udf(context.encodings().clone())?)?;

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
