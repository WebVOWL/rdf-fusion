use anyhow::Context;
use rdf_fusion::execution::results::QueryResultsFormat;
use rdf_fusion::storage::rdf_files::RdfFileScanOptions;
use rdf_fusion::store::Store;
use rdf_fusion::{common::RdfFormat, execution::RdfFusionContextBuilder};
use rdf_fusion_geo::{
    GeoRelationOp, RdfFusionGeoExt, RdfFusionGeoExtConfig, geo_modular_udf,
};
use std::fmt::{Debug, Display, Formatter};

// Make our custom functions.
geo_modular_udf!(custom_geo_function1, CustomGeoFunctions::Within);
geo_modular_udf!(custom_geo_function2, CustomGeoFunctions::Intersect);

#[tokio::main]
pub async fn main() -> anyhow::Result<()> {
    // Create a store with the GeoSPARQL extension, which provides the geometry type
    // our functions operate on, and register our custom functions.
    let store: Store = RdfFusionContextBuilder::new()
        .in_memory()
        .with_geo(RdfFusionGeoExtConfig::no_opts())?
        .with_scalar_functions(
            vec![custom_geo_function1, custom_geo_function2]
                .into_iter()
                .map(Box::new)
                .collect(),
        )
        .try_into()?;

    // Load data from a file.
    let file = tokio::fs::File::open("./examples/data/park.ttl")
        .await
        .context("Could not find park.ttl")?;
    println!("Loading");
    store
        .load_from_reader(file, RdfFileScanOptions::with_format(RdfFormat::Turtle))
        .await?;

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
    let result = store.query(query).await?;

    // Serialize the result
    let mut result_buffer = Vec::new();
    result
        .write(&mut result_buffer, QueryResultsFormat::Csv)
        .await?;
    let result = String::from_utf8(result_buffer)?;

    // Print the results.
    println!("People in the park:\n\t{result}");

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
