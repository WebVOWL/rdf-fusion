#![cfg(test)]

use datafusion::logical_expr::AggregateUDF;
use futures::StreamExt;
use geo::{Coord, CoordsIter, Polygon, coord};
use rdf_fusion::execution::results::QueryResults;
use rdf_fusion::store::Store;
use rdf_fusion_common::{RdfFormat, Term};
use rdf_fusion_encoding::typed_family::{CRS84, TypedFamilyEncodingRef, parse_wkt};
use rdf_fusion_execution::results::QueryResultsFormat;
use rdf_fusion_functions::{
    aggregates::{
        geo_boundin_circle_udaf, geo_bounding_box_udaf, geo_centroid_udaf,
        geo_concave_hull_udaf, geo_convex_hull_udaf, geo_union_udaf,
    },
    scalar::geo::{
        coordinate::{get_x_udf, get_y_udf},
        simple_features::sf_within_udf,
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
const DATA: &str = r#"
@prefix ex: <http://example.com/> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .

ex:alice ex:location "POINT (10 20)"^^geo:wktLiteral .
ex:bob ex:location "POINT (5 2)"^^geo:wktLiteral .
ex:park ex:shape "POLYGON ((0 0, 10 0, 10 10))"^^geo:wktLiteral .

ex:right ex:shape "POLYGON((4 0, 4 4, 8 4, 8 0))"^^geo:wktLiteral .
ex:left ex:shape "POLYGON((0 0, 0 4, 4 4, 4 0))"^^geo:wktLiteral .
ex:sep_pcs ex:shape "POLYGON((14 10, 14 14, 18 14, 18 10))"^^geo:wktLiteral .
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

fn assert_close(actual: impl IntoIterator<Item = Coord>, expected: &[(f64, f64)]) {
    const TOLERANCE: f64 = 0.00003;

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
    let Wkt::Polygon(polygon) = parse_wkt(wkt_str).unwrap() else {
        panic!("expected POLYGON, got '{wkt_str}'")
    };
    polygon.into()
}

fn parse_point_str(input: &str) -> Coord {
    let regex = regex!(r"(?:POLYGON|POINT)(?:\s*)\(*[\s\d,.-]*\)*");
    let wkt_str = regex.find(input).unwrap().as_str();
    let Wkt::Point(point) = parse_wkt(wkt_str).unwrap() else {
        panic!("expected P, got '{wkt_str}'")
    };
    let c = point.coord().unwrap();
    coord! {x: c.x, y: c.y}
}

// ------------- Aggregate

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_aggregate_union() -> Result<(), Box<dyn Error>> {
    let query = "
    SELECT (geof:aggUnion(?o) AS ?union)
    WHERE {
        ?s ex:shape ?o
    }
    ";
    let result =
        query_store_with_udaf(store_with_data().await?, geo_union_udaf, query).await?;
    assert!(result.contains(
        "MULTIPOLYGON(((0 4,0 0,10 0,10 10,4 4,0 4)),((14 14,14 10,18 10,18 14,14 14)))"
    ),"unexpected union: {result}");
    assert_eq!(
        result,
        format!("union\r\n\"<{CRS84}> MULTIPOLYGON(((0 4,0 0,10 0,10 10,4 4,0 4)),((14 14,14 10,18 10,18 14,14 14)))\"\r\n"
     ) .to_string()
    );

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_aggregate_bounding_box() -> Result<(), Box<dyn Error>> {
    let query = "
    SELECT (geof:aggBoundingBox(?o) AS ?bb)
    WHERE {
        ?s ex:shape ?o
    }
    ";
    let result =
        query_store_with_udaf(store_with_data().await?, geo_bounding_box_udaf, query)
            .await?;
    assert!(
        result.contains("POLYGON((0 0,0 14,18 14,18 0,0 0))"),
        "unexpected bounding box: {result}"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_aggregate_bounding_circle() -> Result<(), Box<dyn Error>> {
    let query = "
    SELECT (geof:aggBoundingCircle(?o) AS ?bc)
    WHERE {
        ?s ex:shape ?o
    }
    ";
    let result =
        query_store_with_udaf(store_with_data().await?, geo_boundin_circle_udaf, query)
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
    SELECT (geof:aggCentroid(?o) AS ?cent)
    WHERE {
        ?s ex:shape ?o
    }
    ";
    let result =
        query_store_with_udaf(store_with_data().await?, geo_centroid_udaf, query).await?;
    let point = parse_point_str(&result);
    let expected = [(8.108108108108109, 5.135135135135135)];

    assert_close(once(point), &expected);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_aggregate_concave_hull() -> Result<(), Box<dyn Error>> {
    let query = "
    SELECT (geof:aggConcaveHull(?o) AS ?cch)
    WHERE {
        ?s ex:shape ?o
    }
    ";
    let result =
        query_store_with_udaf(store_with_data().await?, geo_concave_hull_udaf, query)
            .await?;
    assert!(
        result.contains("POLYGON((10 0,14 10,18 10,18 14,14 14,10 10,4 4,0 4,0 0,10 0))"),
        "unexpected concave hull: {result}"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_aggregate_convex() -> Result<(), Box<dyn Error>> {
    let query = "
    SELECT (geof:aggConvexHull(?o) AS ?cvh)
    WHERE {
        ?s ex:shape ?o
    }
    ";
    let result =
        query_store_with_udaf(store_with_data().await?, geo_convex_hull_udaf, query)
            .await?;
    assert!(
        result.contains("POLYGON((10 0,18 10,18 14,14 14,0 4,0 0,10 0))"),
        "unexpected convex hull: {result}"
    );
    Ok(())
}

// ------------- Scalar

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

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_who_is_in_the_park() -> Result<(), Box<dyn Error>> {
    let store = store_with_data().await?;
    let context = store.context();
    let registry = context.functions();
    let udf = sf_within_udf(context.encodings().clone())?;
    registry.register_udf(udf)?;
    let rows = select(
        &store,
        "SELECT ?person WHERE {
            ?person ex:location ?loc .
            ex:park ex:shape ?shape .
            FILTER(geof:sfWithin(?loc, ?shape))
        }",
        &["person"],
    )
    .await?;

    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0][0].as_ref().map(ToString::to_string).as_deref(),
        Some("<http://example.com/bob>")
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_sf_within_returns_boolean() -> Result<(), Box<dyn Error>> {
    let store = store_with_data().await?;
    let context = store.context();
    let registry = context.functions();
    let udf = sf_within_udf(context.encodings().clone())?;
    registry.register_udf(udf)?;

    let rows = select(
        &store,
        "SELECT ?inside WHERE {
            ex:alice ex:location ?loc .
            ex:park ex:shape ?shape .
            BIND(geof:sfWithin(?loc, ?shape) AS ?inside)
        }",
        &["inside"],
    )
    .await?;

    assert_eq!(rows.len(), 1);
    let Some(Term::Literal(literal)) = &rows[0][0] else {
        panic!("Expected a literal, got {:?}", rows[0][0]);
    };
    assert_eq!(
        literal.datatype().as_str(),
        "http://www.w3.org/2001/XMLSchema#boolean"
    );
    assert_eq!(literal.value(), "false");
    Ok(())
}
