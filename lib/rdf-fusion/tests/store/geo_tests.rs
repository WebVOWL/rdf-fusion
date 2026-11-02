#![cfg(test)]

use datafusion::logical_expr::AggregateUDF;
use futures::StreamExt;
use rdf_fusion::execution::results::QueryResults;
use rdf_fusion::store::Store;
use rdf_fusion_common::{RdfFormat, Term};
use rdf_fusion_execution::results::QueryResultsFormat;
use rdf_fusion_functions::aggregates::spatial::SpatialUDAF;
use rdf_fusion_functions::scalar::geo::coordinate::{get_x_udf, get_y_udf};
use rdf_fusion_functions::scalar::geo::simple_features::sf_within_udf;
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

ex:geojson_alice ex:location
  """{"type":"Point","coordinates":[10,20]}"""
  ^^geo:geoJSONLiteral .

ex:geojson_bob ex:location
  """{"type":"Point","coordinates":[5,2]}"""
  ^^geo:geoJSONLiteral .

ex:geojson_park ex:shape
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

ex:kml_park ex:shape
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

ex:wkt_park ex:shape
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


async fn store_with_data(input: &'static str) -> Result<Store, Box<dyn Error>> {
    let store = Store::new_in_memory().await;
    let context = store.context();
    let registry = context.functions();
    registry.register_udf(Arc::new(get_x_udf(context.encodings().clone())?))?;
    registry.register_udf(Arc::new(get_y_udf(context.encodings().clone())?))?;
    registry.register_udf(sf_within_udf(context.encodings().clone())?)?;
    store
        .load_from_reader(
            input.as_bytes(),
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
async fn test_geo_spatial_union() -> Result<(), Box<dyn Error>> {
    let store = store_with_data(DATA).await?;

    let context = store.context();
    let registry = context.functions();
    let udaf = AggregateUDF::new_from_impl(SpatialUDAF::new(Arc::clone(
        context.encodings().typed_family(),
    )));
    registry.register_udaf(Arc::new(udaf))?;

    let query = "
    SELECT (geof:union(?s) AS ?geo)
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

    println!("{result}");

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_get_x_and_get_y_of_point() -> Result<(), Box<dyn Error>> {
    let store = store_with_data(DATA).await?;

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
    let store = store_with_data(DATA).await?;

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
    let store = store_with_data(DATA).await?;

    let rows = select(
        &store,
        "SELECT ?s WHERE {
            ?s ?p ?geom .
            FILTER(geof:getX(?geom) > 5)
        }",
        &["s"],
    )
    .await?;

    assert_eq!(rows.len(), 2);
    assert_eq!(
        rows[0][0].as_ref().map(ToString::to_string).as_deref(),
        Some("<http://example.com/alice>")
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_who_is_in_the_park() -> Result<(), Box<dyn Error>> {
    let store = store_with_data(DATA).await?;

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

    assert_eq!(rows.len(), 2);
    assert_eq!(
        rows[0][0].as_ref().map(ToString::to_string).as_deref(),
        Some("<http://example.com/bob>")
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_sf_within_returns_boolean() -> Result<(), Box<dyn Error>> {
    let store = store_with_data(DATA).await?;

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

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn test_get_x_from_geojson_point() -> Result<(), Box<dyn Error>> {
    let store = store_with_data(DATA).await?;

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
    let store = store_with_data(FEATURE_DATA).await?;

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
    let store = store_with_data(DATA).await?;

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
    let store = store_with_data(DATA).await?;

    let rows = select(
        &store,
        "SELECT ?inside WHERE {
            ex:geojson_bob ex:location ?point .
            ex:geojson_park ex:shape ?park .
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
    let store = store_with_data(KML_POINT_DATA).await?;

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
    let store = store_with_data(KML_WITHIN_DATA).await?;

    let rows = select(
        &store,
        "SELECT ?inside WHERE {
            ex:kml_bob ex:location ?point .
            ex:kml_park ex:shape ?park .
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
    let store = store_with_data(KML_POINT_WKT_PARK_DATA).await?;

    let rows = select(
        &store,
        "SELECT ?inside WHERE {
            ex:kml_bob ex:location ?point .
            ex:wkt_park ex:shape ?park .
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
    let store = store_with_data(MIXED_POINT_DATA).await?;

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
