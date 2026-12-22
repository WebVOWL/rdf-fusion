//! Implementation of the [GeoSPARQL Compliance Benchmark](https://doi.org/10.3390/ijgi10070487)
//! (Jovanovik, Homburg, and Spasić, 2021).
//!
//! The benchmark tests how many of the 30 requirements of the GeoSPARQL 1.0 standard a system
//! supports, using 206 queries over a small dataset of geometries. The dataset, the queries, and
//! the expected answers are taken from the benchmark's
//! [repository](https://github.com/OpenLinkSoftware/GeoSPARQLBenchmark), which is included as a
//! git submodule in `testsuite/suites/geosparql-benchmark`.
//!
//! Every query is a [`Test`](crate::test::Test) whose results must match the expected answer or
//! one of its alternatives (e.g., a WKT instead of a GML literal). Geometry literals are
//! normalized before the comparison. A [`ComplianceReport`] summarizes the results using the
//! metrics of the paper.

mod evaluation;
mod normalization;
mod report;
pub mod requirements;

use crate::geosparql::evaluation::GeoSparqlEvaluationTest;
use crate::geosparql::requirements::{Extension, REQUIREMENTS, find_requirement};
use crate::store_factories::delta_quads_store_factory;
use crate::testsuite::{TestSuite, TestSuiteBuilder};
use crate::w3c::files::{TEST_RUNTIME_ENV, W3CTestRuntime};
use crate::w3c::{StoreConfig, StoreFactory};
use anyhow::{Context, Result, bail, ensure};
use rdf_fusion::common::{GraphName, RdfFormat};
use rdf_fusion::encoding::QuadStorageEncodingName;
use rdf_fusion::execution::RdfFusionContextBuilder;
use rdf_fusion::storage::rdf_files::RdfFileSourceConfig;
use rdf_fusion_geo::{RdfFusionGeoExt, RdfFusionGeoExtConfig};
pub use report::ComplianceReport;
use std::collections::HashSet;

const BENCHMARK_URL: &str = "https://raw.githubusercontent.com/OpenLinkSoftware/GeoSPARQLBenchmark/master/src/main/resources/";

/// A builder for a test suite that runs the GeoSPARQL compliance benchmark.
pub struct GeoSparqlTestSuiteBuilder {
    builder: TestSuiteBuilder,
    ignored_requirements: Vec<u8>,
    store_factory: Option<StoreFactory>,
}

impl Default for GeoSparqlTestSuiteBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl GeoSparqlTestSuiteBuilder {
    pub fn new() -> Self {
        let mut builder = TestSuiteBuilder::new();
        builder.with_name("GeoSPARQL Compliance Benchmark");
        Self {
            builder,
            ignored_requirements: Vec::new(),
            store_factory: None,
        }
    }

    /// Ignores the given test by its ID (e.g., `query-r19-4-1`).
    pub fn ignore_test(mut self, id: impl Into<String>) -> Self {
        self.builder.ignore_test(id);
        self
    }

    /// Ignores the given tests by their IDs.
    pub fn ignore_tests<I, S>(mut self, ids: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.builder.ignore_tests(ids);
        self
    }

    /// Ignores all tests of the given requirements of the GeoSPARQL standard.
    pub fn ignore_requirements(mut self, numbers: impl IntoIterator<Item = u8>) -> Self {
        self.ignored_requirements.extend(numbers);
        self
    }

    pub fn only_test(mut self, id: impl Into<String>) -> Self {
        self.builder.only_test(id);
        self
    }

    /// Sets the factory for the store that is loaded with the benchmark dataset. All queries are
    /// evaluated on the same store.
    pub fn with_store_factory(mut self, factory: StoreFactory) -> Self {
        self.store_factory = Some(factory);
        self
    }

    pub async fn build(mut self) -> Result<TestSuite> {
        for number in self.ignored_requirements {
            let requirement = find_requirement(number).with_context(|| {
                format!("Ignored requirement {number} does not exist")
            })?;
            self.builder
                .ignore_tests(requirement.queries().into_iter().map(|query| query.id));
        }

        let test_ids = REQUIREMENTS
            .iter()
            .flat_map(|requirement| requirement.queries())
            .map(|query| query.id)
            .collect::<HashSet<_>>();
        for id in &self.builder.ignored_tests {
            if !test_ids.contains(id) {
                bail!("Ignored test {id} not found in benchmark");
            }
        }
        if let Some(id) = &self.builder.only_test
            && !test_ids.contains(id)
        {
            bail!("Only test {id} not found in benchmark");
        }

        let runtime = W3CTestRuntime::new(TEST_RUNTIME_ENV.clone());
        let dataset_url = format!("{BENCHMARK_URL}gsb_dataset/dataset.rdf");
        ensure!(
            runtime.file_exists(&dataset_url).await?,
            "The GeoSPARQL benchmark dataset is missing. Run `git submodule update --init` to check out testsuite/suites/geosparql-benchmark."
        );

        let mut current_config = RdfFusionGeoExtConfig::no_opts();

        let store_factory = self.store_factory.unwrap_or_else(|| {
            delta_quads_store_factory(QuadStorageEncodingName::ObjectId)
        });

        let get_store_from_opts = async |config: RdfFusionGeoExtConfig| {
            store_factory(StoreConfig {
                builder: Some(RdfFusionContextBuilder::default().with_geo(config)?),
                runtime_env: runtime.fresh_env(),
                default_graphs: vec![(
                    GraphName::DefaultGraph,
                    RdfFileSourceConfig {
                        url: url::Url::parse(&dataset_url)?,
                        format: RdfFormat::RdfXml,
                    },
                )],
                named_graphs: vec![],
            })
            .await
            .context("Failed to load the GeoSPARQL benchmark dataset")
        };

        let mut store = get_store_from_opts(current_config).await?;

        for requirement in &REQUIREMENTS {
            let required_config = match requirement.extension {
                Extension::RdfsEntailment => RdfFusionGeoExtConfig::entailment(),
                Extension::QueryRewrite => RdfFusionGeoExtConfig::rewriting(),
                _ => RdfFusionGeoExtConfig::no_opts(),
            };
            if required_config != current_config {
                current_config = required_config;
                store = get_store_from_opts(current_config).await?;
                if requirement.extension == Extension::RdfsEntailment {
                    store.update_entailment_scheme().await?;
                }
            }
            for query in requirement.queries() {
                self.builder.add_test(Box::new(GeoSparqlEvaluationTest {
                    name: format!(
                        "Requirement {}: {}",
                        requirement.number, requirement.name
                    ),
                    query_url: format!("{BENCHMARK_URL}gsb_queries/{}.rq", query.id),
                    id: query.id,
                    store: store.clone(),
                    runtime: runtime.clone(),
                }));
            }
        }

        Ok(self.builder.build())
    }
}

/// Returns the URL of the expected answer of the query.
fn answer_url(id: &str) -> String {
    format!("{BENCHMARK_URL}gsb_answers/{id}.srx")
}

/// Returns the URL of the `i`-th alternative to the expected answer of the query. The
/// alternatives are numbered consecutively, starting at 1.
fn alternative_answer_url(id: &str, i: usize) -> String {
    format!("{BENCHMARK_URL}gsb_answers/{id}-alternative-{i}.srx")
}
