#![cfg(test)]

use anyhow::Result;
use rdf_fusion_testsuite::geosparql::{ComplianceReport, GeoSparqlTestSuiteBuilder};

/// Contains the requirements of the GeoSPARQL standard that are not yet supported by RDF Fusion.
/// TODO: update each requirement when all its queries pass.
const UNSUPPORTED_REQUIREMENTS: [u8; 28] = [
    1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, // GEOEXT: wkt-literal-default-srs
    12, // GEOEXT: wkt-axis-order
    13, // GEOEXT: wkt-literal-empty
    14, 15, 16, // GEOEXT: gml-literal-empty
    17, 18, 19, // GEOEXT: query-functions
    20, // GEOEXT: srid-function
    21, // GTOP: relate-query-function
    22, // GTOP: sf-query-functions
    23, // GTOP: eh-query-functions
    24, // GTOP: rcc8-query-functions
    25, // RDFSE: bgp-rdfs-ent
    26, // RDFSE: wkt-geometry-types
    27, // RDFSE: gml-geometry-types
    28, // QRW: sf-query-rewrite    // The benchmark has wrong answers here! We're actually 100% on this one.
        // QRW: eh-query-rewrite
        // QRW: rcc8-query-rewrite
];

/*
29-5 my:A ehCovers ?f should get B and G but misses G
29-6 my:G ehCoveredBy ?f should get A but gets nothing
30-2 my:B rcc8dc ?f should get C, D, J, and K but also gets E
30-5 my:A rcc8tppi ?f should get A, B, F, and G but only gets B
30-6 ?f rcc8tpp my:A should get A, B, F, and G but only gets B
30-7 ?f rcc8ntpp my:A should get A and G, but misses A
30-8 my:A rcc8ntppi ?f should get A and G, but misses A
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
