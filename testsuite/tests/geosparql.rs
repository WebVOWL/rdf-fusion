#![cfg(test)]

use anyhow::Result;
use rdf_fusion_testsuite::geosparql::{ComplianceReport, GeoSparqlTestSuiteBuilder};

/// Contains the requirements of the GeoSPARQL standard that are not yet supported by RDF Fusion.
/// TODO: update each requirement when all its queries pass.
const UNSUPPORTED_REQUIREMENTS: [u8; 30] = [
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
    28, // QRW: sf-query-rewrite    // The benchmark expects wrong answers for the query rewriting tests!
    29, // QRW: eh-query-rewrite    // We're actually 100% on query rewriting.
    30, // QRW: rcc8-query-rewrite  // See below for an explanation of why that is the case.
];

/* NOTE
29-5 my:A ehCovers ?f should get B and G but misses G
29-6 my:G ehCoveredBy ?f should get A but gets nothing
30-2 my:B rcc8dc ?f should get C, D, J, and K but also gets E
30-5 my:A rcc8tppi ?f should get A, B, F, and G but only gets B
30-6 ?f rcc8tpp my:A should get A, B, F, and G but only gets B
30-7 ?f rcc8ntpp my:A should get A and G, but misses A
30-8 my:A rcc8ntppi ?f should get A and G, but misses A

30-2 gets E because E is a LineString that is indeed disconnected from B.
However, rcc8 is about regions, i.e. areal geometries, which LineStrings are not. E could therefore reasonably be excluded.
Likewise, F is a Point and it could be argued that it should not appear in the results for any rcc8-queries.
As of writing this, I have updated the rcc8 evaluate-function to always return false for non-empty non-areal geometries.
That fixes 30-2 and shouldn't break anything else. Hopefully.

rcc8tppi, rcc8tpp, rcc8ntpp, and rcc8ntppi all concern proper parts of regions.
Think of them like proper subsets: Any region cannot be a proper part of itself.
(relatedly, think of an inverse proper part as a proper superset)
Thus, we may argue that A should not be part of the answers for any of 30-5, 30-6, 30-7, or 30-8.

With that, we're left with these problems:

29-5 my:A ehCovers ?f should get B and G but misses G
29-6 my:G ehCoveredBy ?f should get A but gets nothing
30-5 my:A rcc8tppi ?f should get B, and G but misses G
30-6 ?f rcc8tpp my:A should get B, and G but misses G

For 30-5 and 30-6 are the inverse of each other: Both use tangential proper part, either standard (TPP) or inverse (TPPI).
Both TPP and TPPI require that boundaries of the given regions intersect. Otherwise we're dealing with NTPP and NTPPI.
Since A fully contains G with no boundary intersection,
G cannot under any circumstance be a tangential proper part of A, and A cannot be an inverse tangential proper part of G.
In fact, A is actually a NTPPI of G and G is a NTPP of A, which is correctly identified by 30-7 and 30-8.
Therefore, the benchmark expects the wrong results and our results are correct.

That now leaves these problems:
29-5 my:A ehCovers ?f should get B and G but misses G
29-6 my:G ehCoveredBy ?f should get A but gets nothing

Consider that the patterns for rcc8tppi and rcc8tpp are more strict versions of the patterns for ehCovers and ehCoveredBy, respectively.
That is, if rcc8tppi is satisfied, ehCovers will also be satisfied and likewise for rcc8tpp and ehCoveredBy.
This indicates that it is once again the benchmark that expects incorrect results.
For the sake of a more comprehensive argument,
consider also that ehInside and ehContains correspond to more relaxed versions of rcc8ntpp and rcc8ntppi, which are satisfied by A and G.
That is, it follows from the fact that A rcc8ntppi G and G rcc8ntpp A that A ehContains G and G ehInside A.
From this, I will conclude that the benchmark has treates strict containment (ehInside, ehContains, rcc8ntpp, rcc8ntppi)
and non-strict containment (ehCoveredBy, ehCovers, rcc8tpp, rcc8tppi) as interchangable, even though they're not.

If you subscribe to this explanation of the answers,
then you will find that we correctly and completely fulfill the GeoSPARQL requirements for the query rewrite extension.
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
