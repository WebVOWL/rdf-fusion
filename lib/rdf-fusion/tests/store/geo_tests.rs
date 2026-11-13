#![cfg(test)]

use futures::StreamExt;
use rdf_fusion::execution::results::QueryResults;
use rdf_fusion::store::Store;
use rdf_fusion_common::{RdfFormat, Term};
use rdf_fusion_encoding::typed_family::CRS84;
use rdf_fusion_execution::results::QueryResultsFormat;
use rdf_fusion_functions::{
    aggregates::{
        geo_boundin_box_udaf2, geo_boundin_circle_udaf, geo_bounding_box_udaf,
        geo_centroid_udaf, geo_concave_hull_udaf, geo_convex_hull_udaf, geo_union_udaf,
    },
    scalar::geo::{
        coordinate::{get_x_udf, get_y_udf},
        simple_features::sf_within_udf,
    },
};
use rdf_fusion_storage::rdf_files::RdfFileScanOptions;
use std::{error::Error, sync::Arc};

const XSD_DOUBLE: &str = "http://www.w3.org/2001/XMLSchema#double";

const DATA: &str = r#"
@prefix ex: <http://example.com/> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .

ex:alice ex:location "POINT (10 20)"^^geo:wktLiteral .
ex:bob ex:location "POINT (5 2)"^^geo:wktLiteral .
ex:park ex:shape "POLYGON ((0 0, 10 0, 10 10, 0 0))"^^geo:wktLiteral .

ex:right ex:shape "POLYGON((4 0, 4 4, 8 4, 8 0, 4 0))"^^geo:wktLiteral .
ex:left ex:shape "POLYGON((0 0, 0 4, 4 4, 4 0, 0 0))"^^geo:wktLiteral .
ex:sep_pcs ex:shape "POLYGON((14 10, 14 14, 18 14, 18 10, 14 10))"^^geo:wktLiteral .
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

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_aggregate_union() -> Result<(), Box<dyn Error>> {
    let store = store_with_data().await?;

    let context = store.context();
    let registry = context.functions();
    let udaf = geo_union_udaf(Arc::clone(context.encodings().typed_family()));
    registry.register_udaf(Arc::new(udaf))?;

    let query = "
    SELECT (geof:aggUnion(?o) AS ?union)
    WHERE {
        ?s ex:shape ?o
    }
    ";
    let result = store.query(format!("{PREFIXES}\n{query}").as_str()).await?;

    let mut result_buffer = Vec::new();
    result
        .write(&mut result_buffer, QueryResultsFormat::Csv)
        .await?;
    let result = String::from_utf8(result_buffer)?;
    assert_eq!(
        result,
        format!("union\r\n\"<{CRS84}> MULTIPOLYGON(((0 4,0 0,10 0,10 10,4 4,0 4)),((14 14,14 10,18 10,18 14,14 14)))\"\r\n"
     ) .to_string()
    );

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_geo_aggregate_bounding_box() -> Result<(), Box<dyn Error>> {
    let store = store_with_data().await?;

    let context = store.context();
    let registry = context.functions();
    let udaf = geo_bounding_box_udaf(Arc::clone(context.encodings().typed_family()));
    registry.register_udaf(Arc::new(udaf))?;

    let query = "
    SELECT (geof:aggBoundingBox(?o) AS ?bb)
    WHERE {
        ?s ex:shape ?o
    }
    ";
    let result = store.query(format!("{PREFIXES}\n{query}").as_str()).await?;

    let mut result_buffer = Vec::new();
    result
        .write(&mut result_buffer, QueryResultsFormat::Csv)
        .await?;
    let result = String::from_utf8(result_buffer)?;
    assert!(
        result.contains("POLYGON((0 0,0 14,18 14,18 0,0 0))"),
        "unexpected bounding box: {result}"
    );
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
