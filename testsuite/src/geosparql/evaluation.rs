use crate::geosparql::normalization::normalize_geometry_literals;
use crate::geosparql::{alternative_answer_url, answer_url};
use crate::test::{Test, TestOutcome};
use crate::w3c::files::W3CTestRuntime;
use crate::w3c::utils::{
    StaticQueryResults, are_static_query_results_isomorphic, static_query_results_diff,
};
use anyhow::{Context, Result};
use quick_xml::events::{BytesText, Event};
use quick_xml::{Reader, Writer};
use rdf_fusion::execution::results::QueryResults;
use rdf_fusion::store::Store;
use sparesults::QueryResultsFormat;
use std::io::Cursor;

/// Evaluates a query of the GeoSPARQL compliance benchmark.
///
/// The test succeeds if the results match the expected answer or one of its alternatives.
pub struct GeoSparqlEvaluationTest {
    pub id: String,
    pub name: String,
    pub query_url: String,
    /// The store that contains the benchmark dataset.
    pub store: Option<Store>,
    pub runtime: W3CTestRuntime,
}

#[async_trait::async_trait]
impl Test for GeoSparqlEvaluationTest {
    fn id(&self) -> &str {
        &self.id
    }

    fn name(&self) -> Option<&str> {
        Some(&self.name)
    }

    async fn run(&self) -> Result<TestOutcome> {
        let query = self.runtime.read_file_to_string(&self.query_url).await?;
        let results = self
            .store
            .as_ref()
            .expect("No store associated with the test")
            .query(&query)
            .await
            .context("Failure to execute query")?;
        self.verify(&query, results).await
    }
}

impl GeoSparqlEvaluationTest {
    async fn load_answer(&self, url: &str) -> Result<StaticQueryResults> {
        let answer = self.runtime.read_file_to_string(url).await?;
        let answer = replace_cdata_sections(&answer)
            .with_context(|| format!("Failed to parse {url}"))?;
        let results = QueryResults::read(Cursor::new(answer), QueryResultsFormat::Xml)
            .await
            .with_context(|| format!("Failed to parse {url}"))?;
        // The order of the expected solutions matters, as the benchmark uses ORDER BY in all
        // queries with more than one solution.
        Ok(normalize_geometry_literals(
            StaticQueryResults::from_query_results(results, true).await?,
        ))
    }

    /// Compare `results` against the expected answer of the query.
    pub async fn verify(
        &self,
        query: &str,
        results: QueryResults,
    ) -> Result<TestOutcome> {
        let actual = normalize_geometry_literals(
            StaticQueryResults::from_query_results(results, true)
                .await
                .context("Failure to collect query results")?,
        );

        let expected_answer = self.load_answer(&answer_url(&self.id)).await?;
        if are_static_query_results_isomorphic(&expected_answer, &actual) {
            return Ok(TestOutcome::Success);
        }

        // The alternatives are only looked up here, so that ignored tests do not access them
        let mut accepted_answers = 1;
        for i in 1.. {
            let alternative_url = alternative_answer_url(&self.id, i);
            if !self.runtime.file_exists(&alternative_url).await? {
                break;
            }
            accepted_answers += 1;
            let alternative_answer = self.load_answer(&alternative_url).await?;
            if are_static_query_results_isomorphic(&alternative_answer, &actual) {
                return Ok(TestOutcome::Success);
            }
        }

        Ok(TestOutcome::Failed(anyhow::anyhow!(
            "The results match none of the {accepted_answers} accepted answers.\nDiff to the expected answer (after normalizing geometry literals):\n{}\nQuery:\n{query}",
            static_query_results_diff(expected_answer, actual),
        )))
    }
}

/// Replaces the CDATA sections, which the benchmark uses for geometry literals, with escaped
/// text, as the SPARQL XML results parser does not support them.
fn replace_cdata_sections(xml: &str) -> Result<String> {
    let mut reader = Reader::from_str(xml);
    let mut writer = Writer::new(Vec::with_capacity(xml.len()));
    loop {
        match reader.read_event()? {
            Event::CData(data) => {
                writer.write_event(Event::Text(BytesText::new(&data.decode()?)))?
            }
            Event::Eof => break,
            event => writer.write_event(event)?,
        }
    }
    Ok(String::from_utf8(writer.into_inner())?)
}
