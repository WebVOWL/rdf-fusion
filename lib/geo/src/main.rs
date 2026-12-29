use std::path::Path;

use anyhow::{Context, bail};
use clap::Parser;
use env_logger::Env;
use glob::glob;
use jiff::ZonedDateTime;
use log::{debug, error, info, warn};
use rdf_fusion_execution::results::{
    QueryResultsFormat, QueryResultsParser, QueryResultsSerializer,
    ReaderQueryResultsParserOutput,
};
use reqwest::{StatusCode, header::ACCEPT};
use serde_json::Value;
use tokio::time::Instant;
use urlencoding::encode;

struct Database {
    server_url: String,
    from_format: QueryResultsFormat,
    to_format: QueryResultsFormat,
}

impl Database {
    pub fn new_rdf_fusion() -> Self {
        let host = "http://localhost";
        let port = 7878;
        let dataset_name = "repositories/default";

        Self {
            server_url: format!("{host}:{port}/{dataset_name}/query?query=",),
            from_format: QueryResultsFormat::Xml,
            to_format: QueryResultsFormat::Json,
        }
    }
    pub fn new_jena() -> Self {
        let host = "http://localhost";
        let port = 3030;
        let dataset_name = "ds";

        Self {
            server_url: format!("{host}:{port}/{dataset_name}/sparql?query="),
            from_format: QueryResultsFormat::Json,
            to_format: QueryResultsFormat::Json,
        }
    }
}

impl TryFrom<&str> for Database {
    type Error = anyhow::Error;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        let db = match value.to_lowercase().as_str() {
            "rdf-fusion" => Self::new_rdf_fusion(),
            "jena" => Self::new_jena(),
            e => {
                bail!("Invalid database '{e}'. Expected one of: 'rdf-fusion', 'jena'")
            }
        };
        Ok(db)
    }
}

impl TryFrom<String> for Database {
    type Error = anyhow::Error;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        value.as_str().try_into()
    }
}

/// Simple GeoSPARQL performance benchmark
#[derive(Parser, Debug)]
#[command(version, about, long_about = None)]
struct Args {
    /// Path to benchmark query files
    #[arg(short, long, default_value_t = "lib/geo/queries".to_string())]
    query_path: String,
    /// Save the benchmark results to this file
    #[arg(short, long, default_value_t = "lib/geo".to_string())]
    save_dir: String,
    /// Name of the database to test. Either 'rdf-fusion' or 'jena'.
    #[arg(short, long)]
    bench_db: String,
    /// Repeat each query this many times.
    #[arg(short, long, default_value_t = 3)]
    iterations: u32,
}

/// Convert SPARQL query results from one format to another.
fn convert_query_results(
    result: &[u8],
    from: QueryResultsFormat,
    to: QueryResultsFormat,
) -> anyhow::Result<Vec<u8>> {
    let parser = QueryResultsParser::from_format(from);
    let serializer = QueryResultsSerializer::from_format(to);

    match parser.for_reader(result)? {
        ReaderQueryResultsParserOutput::Boolean(value) => {
            // it's a boolean result, we copy it in TSV to the output buffer
            Ok(serializer.serialize_boolean_to_writer(Vec::new(), value)?)
        }
        ReaderQueryResultsParserOutput::Solutions(solutions_reader) => {
            // it's a set of solutions, we create a writer and we write to it while reading in streaming from the JSON file
            let mut solutions_serializer = serializer.serialize_solutions_to_writer(
                Vec::new(),
                solutions_reader.variables().to_vec(),
            )?;
            for solution in solutions_reader {
                solutions_serializer.serialize(&solution?)?;
            }
            Ok(solutions_serializer.finish()?)
        }
    }
}

#[derive(serde::Serialize)]
struct QueryResultRecord {
    query_path: String,
    iteration: u32,
    execution_time_secs: f32,
    results: Value,
}

impl QueryResultRecord {
    pub fn new(
        query_path: String,
        iteration: u32,
        execution_time_secs: f32,
        results: Value,
    ) -> Self {
        Self {
            query_path,
            iteration,
            execution_time_secs,
            results,
        }
    }
}

#[tokio::main]
pub async fn main() {
    env_logger::Builder::from_env(Env::default().default_filter_or("info")).init();
    let args = Args::parse();

    let db: Database = args.bench_db.as_str().try_into().unwrap();
    let client = reqwest::Client::new();

    let mut query_results = Vec::new();
    for entry in glob(format!("{}/**/*.rq", args.query_path).as_str())
        .expect("Failed to read glob pattern")
    {
        let path = entry.unwrap();
        let bytes = tokio::fs::read(path.clone()).await.unwrap();
        let query_str = String::from_utf8(bytes).unwrap();
        let encoded = encode(&query_str);
        let query = format!("{}{encoded}", db.server_url);

        debug!("{query}");

        for i in 1..args.iterations + 1 {
            info!(
                "({i}/{}) Running benchmark '{}'",
                args.iterations,
                path.display()
            );
            let req = client
                .get(&query)
                .header(ACCEPT, db.from_format.media_type())
                .build()
                .unwrap();

            let query_start_time = Instant::now();
            let query_response = client.execute(req).await.unwrap();

            let headers = query_response.headers().clone();
            let status = query_response.status();
            let reponse_txt = query_response
                .text()
                .await
                .expect("getting response text should succeed");

            let query_end_time = Instant::now()
                .checked_duration_since(query_start_time)
                .unwrap_or_default()
                .as_secs_f32();

            if status != StatusCode::OK {
                let err_msg = format!("{status}: {reponse_txt}");
                if status.is_server_error() {
                    error!("{err_msg}");
                } else {
                    warn!("{err_msg}")
                }
            }

            debug!("Header: {headers:?}\nResponse:\n{reponse_txt}\n");

            let query_result = convert_query_results(
                &reponse_txt.clone().into_bytes(),
                db.from_format,
                db.to_format,
            )
            .context(format!("\n{reponse_txt}"))
            .unwrap();

            query_results.push(QueryResultRecord::new(
                path.to_str().unwrap().to_string(),
                i,
                query_end_time,
                serde_json::from_slice(&query_result).unwrap(),
            ));
        }
    }
    let path = Path::new(&args.save_dir).join(format!(
        "{}_{}.json",
        args.bench_db,
        ZonedDateTime::now().strftime("%Y.%m.%d_%I.%M.%S")
    ));
    let json = serde_json::to_string_pretty(&query_results).unwrap();
    tokio::fs::write(path.clone(), json).await.unwrap();

    info!(
        "Benchmark results written to: {}",
        path.as_os_str().display()
    );
}

#[cfg(test)]
mod tests {
    use oxrdfio::{RdfFormat, RdfParser};
    use tokio::io::BufReader;

    #[tokio::test(flavor = "multi_thread", worker_threads = 1)]
    pub async fn test_mega_literal() {
        // This 20 MB literal spans the vertical height of roughly 1372 24 inch, 1080p monitors.
        let bytes = tokio::fs::read("mega_literal.nt").await.unwrap();

        let parser = RdfParser::from_format(RdfFormat::NTriples);
        let mut reader = parser
            .rename_blank_nodes()
            .for_tokio_async_reader(BufReader::new(bytes.as_slice()));

        while let Some(quad) = reader.next().await {
            quad.unwrap();
        }
    }
}
