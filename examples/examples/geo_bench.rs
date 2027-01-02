//! RDF Fusion GeoSPARQL benchmark CLI tool.
//!
//! Benchmarks any* database server.
//!
//! This tool has two modes:
//! - benchmark a database with arbitrary, user-defined SPARQL queries.
//! - test a database for GeoSPARQL 1.0 compliance using a [compliance benchmark](https://doi.org/10.3390/ijgi10070487).
//!
//! *To use this tool with another database, simply make new entries in:
//! - [`Database`]
//! - [`DatabaseType`]
//! - and update the database docstring in [`Args`]
//!
use std::{collections::BTreeMap, io::Cursor, path::Path};

use anyhow::Context;
use clap::Parser;
use datafusion::common::runtime::SpawnedTask;
use env_logger::Env;
use glob::glob;
use jiff::ZonedDateTime;
use log::{debug, error, info, warn};
use rdf_fusion_execution::results::{
    QueryResults, QueryResultsFormat, QueryResultsParser, QueryResultsSerializer,
    ReaderQueryResultsParserOutput,
};
use rdf_fusion_testsuite::{
    geosparql::{ComplianceReport, GeoSparqlTestSuiteBuilder},
    test::{Test, TestOutcome, TestRun},
    testsuite::TestSuiteResult,
};
use reqwest::{Client, StatusCode, header::ACCEPT};
use serde_json::Value;
use strum::IntoEnumIterator;
use time::OffsetDateTime;
use tokio::{
    sync::mpsc::unbounded_channel,
    time::{Duration, Instant},
};
use urlencoding::encode;

#[tokio::main]
pub async fn main() {
    env_logger::Builder::from_env(Env::default().default_filter_or("info")).init();
    let args = Args::parse();

    let (variant, file) = if args.compliance {
        ("compliance", compliance(&args).await.unwrap())
    } else {
        ("benchmark", benchmark(args.clone()).await.unwrap())
    };

    let path = Path::new(&args.save_dir).join(format!(
        "{variant}_{}_{}.{}",
        args.bench_db,
        ZonedDateTime::now().strftime("%Y.%m.%d_%I.%M.%S"),
        file.extension
    ));
    tokio::fs::write(path.clone(), file.data).await.unwrap();

    info!(
        "Benchmark results written to: {}",
        path.as_os_str().display()
    );
}

/// Simple GeoSPARQL performance benchmark
#[derive(Parser, Debug, Clone)]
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
    bench_db: DatabaseType,
    /// Repeat each query this many times.
    #[arg(short, long, default_value_t = 3)]
    iterations: u32,
    /// Run the GeoSPARQL 1.0 compliance test suite (https://doi.org/10.3390/ijgi10070487).
    /// Disables `iterations` and `query_path`.
    ///
    /// Remember to load the dataset into the database beforehand!
    #[arg(short, long, default_value_t = false)]
    compliance: bool,
}

#[derive(Debug, Clone)]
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
            server_url: format!("{host}:{port}/{dataset_name}/query?query="),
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

impl From<DatabaseType> for Database {
    fn from(value: DatabaseType) -> Self {
        match value {
            DatabaseType::RdfFusion => Self::new_rdf_fusion(),
            DatabaseType::Jena => Self::new_jena(),
        }
    }
}

#[derive(Debug, Clone, Copy, strum::EnumIter, strum::Display)]
#[strum(serialize_all = "lowercase")]
enum DatabaseType {
    #[strum(to_string = "rdf-fusion")]
    RdfFusion,
    Jena,
}

impl DatabaseType {
    /// Pretty-print all types.
    pub fn display_all() -> String {
        Self::iter().fold(String::new(), |mut acc, item| {
            acc.push_str(format!("\n\t{item}").as_str());
            acc
        })
    }
}

impl From<&str> for DatabaseType {
    fn from(value: &str) -> Self {
        match value.to_lowercase().as_str() {
            "rdf-fusion" => Self::RdfFusion,
            "jena" => Self::Jena,
            e => {
                panic!(
                    "Invalid database '{e}'. Expected one of: {}",
                    Self::display_all()
                )
            }
        }
    }
}

impl From<String> for DatabaseType {
    fn from(value: String) -> Self {
        value.as_str().into()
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

struct FileData {
    pub data: String,
    pub extension: String,
}

impl FileData {
    pub fn new(data: String, extension: String) -> Self {
        Self { data, extension }
    }
}

/// Benchmark the specified server.
async fn benchmark(args: Args) -> anyhow::Result<FileData> {
    let entries = glob(format!("{}/**/*.rq", args.query_path).as_str())
        .context("Failed to read glob pattern")?
        .collect::<Vec<_>>();
    let path_count = entries.len();

    info!("Found {path_count} benchmark queries");

    let db: Database = args.bench_db.into();
    let client = Client::new();
    let (send, mut recv) = unbounded_channel::<QueryResultRecord>();
    let mut query_results = Vec::new();

    for entry in entries {
        let path = entry?;
        let display_path = path.display();
        let query = encode_query(&db, read_file_to_string(&path).await?.as_str()).await?;

        for i in 1..args.iterations + 1 {
            info!(
                "({i}/{}) Running benchmark '{}'",
                args.iterations, display_path
            );

            let client = client.clone();
            let db = db.clone();
            let query = query.clone();
            let path = path.clone();
            let send = send.clone();
            let outcome = match SpawnedTask::spawn(async move {
                let (response_txt, query_end_time) =
                    make_request(&query, &db, &client).await.unwrap();

                let query_result = convert_query_results(
                    &response_txt.clone().into_bytes(),
                    db.from_format,
                    db.to_format,
                )
                .with_context(|| format!("\n{response_txt}"))
                .unwrap();

                let record = QueryResultRecord::new(
                    path.to_str()
                        .context("failed to save query result")
                        .unwrap()
                        .to_string(),
                    i,
                    query_end_time.as_secs_f32(),
                    serde_json::from_slice(&query_result).unwrap(),
                );
                send.send(record)
                    .context("failed to send result: receiving channel disconnected")
                    .unwrap();
                Ok(TestOutcome::Success)
            })
            .await
            {
                Ok(inner) => inner.unwrap_or_else(TestOutcome::Failed),
                Err(join_err) => TestOutcome::Panicked(join_err.to_string()),
            };

            match outcome {
                TestOutcome::Success | TestOutcome::Ignored => {}
                TestOutcome::Failed(e) => {
                    error!("Query '{display_path}' failed: {e}")
                }
                TestOutcome::Panicked(e) => {
                    error!("Query '{display_path}' failed: {e}")
                }
            }
        }
    }
    recv.recv_many(&mut query_results, path_count * args.iterations as usize)
        .await;

    let file_data = FileData::new(
        serde_json::to_string_pretty(&query_results)?,
        "json".to_string(),
    );
    Ok(file_data)
}

/// Run the compliance test suite against the specified database server.
async fn compliance(args: &Args) -> anyhow::Result<FileData> {
    info!("Running GeoSPARQL 1.0 compliance benchmark");

    let suite_name = format!("GeoSPARQL Compliance Benchmark - {}", args.bench_db);
    let tests = GeoSparqlTestSuiteBuilder::new()
        .with_name(&suite_name)
        .make_tests()
        .await?;
    let test_total = tests.len();
    let start_time = OffsetDateTime::now_utc();
    let mut results = BTreeMap::new();
    let db: Database = args.bench_db.into();
    let client = Client::new();

    for (i, test) in tests.into_iter().enumerate() {
        let id = test.id().to_owned();

        info!("({i}/{test_total}) Running test '{id}'");

        let query = encode_query(
            &db.clone(),
            &test.runtime.read_file_to_string(&test.query_url).await?,
        )
        .await?;

        let db = db.clone();
        let client = client.clone();
        let (outcome, query_end_time) = match SpawnedTask::spawn(async move {
            let (response_txt, end_duration) =
                make_request(&query, &db, &client).await.unwrap();

            let results =
                QueryResults::read(Cursor::new(response_txt.clone()), db.from_format)
                    .await
                    .with_context(|| {
                        format!("Failed to parse server response: {response_txt}")
                    })
                    .unwrap();

            test.verify(&query, results)
                .await
                .map(|outcome| (outcome, end_duration))
        })
        .await
        {
            Ok(inner) => {
                inner.unwrap_or_else(|e| (TestOutcome::Failed(e), Duration::default()))
            }
            Err(join_err) => (
                TestOutcome::Panicked(join_err.to_string()),
                Duration::default(),
            ),
        };

        let run = TestRun {
            outcome,
            duration: query_end_time,
        };

        results.insert(id.to_string(), run);
    }

    let end_time = OffsetDateTime::now_utc();
    let compliance_result = TestSuiteResult {
        suite_name,
        results,
        start_time,
        end_time,
    };

    let file_data = FileData::new(
        ComplianceReport::new(&compliance_result).to_string(),
        "txt".to_string(),
    );
    Ok(file_data)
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

/// Returns a URL-encoded version of the query.
async fn encode_query(db: &Database, query: &str) -> anyhow::Result<String> {
    let encoded = encode(query);
    let encoded_url = format!("{}{encoded}", db.server_url);
    debug!("Encoded URL: {encoded_url}");
    Ok(encoded_url)
}

async fn read_file_to_string(path: &impl AsRef<Path>) -> anyhow::Result<String> {
    debug!("Reading file '{}'", path.as_ref().display());
    let bytes = tokio::fs::read(path).await?;
    Ok(String::from_utf8(bytes)?)
}

/// Sends the query to the specified database server.
async fn make_request(
    query: &String,
    db: &Database,
    client: &Client,
) -> anyhow::Result<(String, Duration)> {
    let req = client
        .get(query)
        .header(ACCEPT, db.from_format.media_type())
        .build()?;

    let query_start_time = Instant::now();
    let query_response = client.execute(req).await?;

    let headers = query_response.headers().clone();
    let status = query_response.status();
    let reponse_txt = query_response
        .text()
        .await
        .context("getting response text should succeed")?;

    let query_end_time = query_start_time.elapsed();

    if status != StatusCode::OK {
        let err_msg = format!("{status}: {reponse_txt}");
        if status.is_server_error() {
            error!("{err_msg}");
        } else {
            warn!("{err_msg}")
        }
    }

    debug!("Header: {headers:?}\nResponse:\n{reponse_txt}\n");

    Ok((reponse_txt, query_end_time))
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
