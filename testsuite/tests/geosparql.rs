#![cfg(test)]

use anyhow::Result;
use rdf_fusion_testsuite::geosparql::{ComplianceReport, GeoSparqlTestSuiteBuilder};

/// Contains the requirements of the GeoSPARQL standard that are not yet supported by RDF Fusion.
/// TODO: update each requirement when all its queries pass.
const UNSUPPORTED_REQUIREMENTS: [u8; 6] = [
    25, // RDFSE: bgp-rdfs-ent
    26, // RDFSE: wkt-geometry-types
    27, // RDFSE: gml-geometry-types
    28, // QRW: sf-query-rewrite
    29, // QRW: eh-query-rewrite
    30, // QRW: rcc8-query-rewrite
];

/*
29-5 ehCovers misses G
29-6 ehCoveredBy returns nothing, should get A
30-2 rcc8dc misses E
30-5 rcc8tppi should get only B, gets A, F, and G as well
30-6 rcc8tpp should get only B, gets A, F, and G as well
30-7 rcc8ntpp should get only G, gets A also
30-8 rcc8ntppi should get only G, gets A also
 */

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn geosparql_compliance_benchmark() -> Result<()> {
    GeoSparqlTestSuiteBuilder::new()
        .ignore_requirements(UNSUPPORTED_REQUIREMENTS)
        .build()
        .await?
        .run()
        .await
        .assert_success();

    Ok(())
}

/// Tracks the overall compliance with the GeoSPARQL standard, including the unsupported
/// requirements. Update the snapshot when the support for GeoSPARQL changes.
#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn geosparql_compliance_report() -> Result<()> {
    let result = GeoSparqlTestSuiteBuilder::new().build().await?.run().await;

    insta::assert_snapshot!(ComplianceReport::new(&result).to_string());

    Ok(())
}
