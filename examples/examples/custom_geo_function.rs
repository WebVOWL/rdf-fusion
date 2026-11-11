use anyhow::Context;
use rdf_fusion::common::RdfFormat;
use rdf_fusion::execution::results::QueryResultsFormat;
use rdf_fusion::functions::geo_relation_udf;
use rdf_fusion::functions::scalar::geo::relation::GeoRelationOp;
use rdf_fusion::storage::rdf_files::RdfFileScanOptions;
use rdf_fusion::store::Store;
use std::fmt::{Debug, Display, Formatter};

#[tokio::main]
pub async fn main() -> anyhow::Result<()> {
    // Load data from a file.
    let store = Store::new_in_memory().await;
    let file = tokio::fs::File::open("./examples/data/park.ttl")
        .await
        .context("Could not find park.ttl")?;
    println!("Loading");
    store
        .load_from_reader(file, RdfFileScanOptions::with_format(RdfFormat::Turtle))
        .await?;

    // Make our custom functions.
    geo_relation_udf!(custom_geo_function1, CustomGeoFunctions::Within);
    geo_relation_udf!(custom_geo_function2, CustomGeoFunctions::Intersect);

    // Register our custom functions.
    let context = store.context();
    let registry = context.functions();
    registry.register_udf(custom_geo_function1(context.encodings().clone())?)?;
    registry.register_udf(custom_geo_function2(context.encodings().clone())?)?;

    // Run the SPARQL query.
    // Checks whether Alice or Bob are in the park.
    let query = "
    PREFIX ex:   <http://example.org/>

    SELECT ?person WHERE {
        ?person ex:location ?loc .
        ex:park ex:shape ?shape .
        FILTER(ex:within(?loc, ?shape))
    }
    ";
    println!("{query}");
    let result = store.query(query).await?;

    // Serialize the result
    let mut result_buffer = Vec::new();
    result
        .write(&mut result_buffer, QueryResultsFormat::Csv)
        .await?;
    let result = String::from_utf8(result_buffer)?;

    // Print the results.
    println!("People in the park:");
    print!("{result}");

    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum CustomGeoFunctions {
    Within,
    Intersect,
}

impl Display for CustomGeoFunctions {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            // How to call the functions in SPARQL.
            Self::Within => "http://example.org/within",
            Self::Intersect => "http://example.org/intersect",
        };
        f.write_str(name)
    }
}

impl GeoRelationOp for CustomGeoFunctions {
    fn get_specs(&self) -> &[&'static str] {
        match self {
            // Checks whether a geometry is within another geometry.
            Self::Within => &["T*F**F***"],
            // Checks whether two geometries intersects.
            Self::Intersect => &["T********", "*T*******", "***T*****", "****T****"],
        }
    }
}
