//! The requirements of the GeoSPARQL 1.0 standard and the benchmark queries that test them.

use std::fmt;

/// The GeoSPARQL extensions that group the requirements of the standard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Extension {
    /// Core component (CORE): Requirements 1–3.
    Core,
    /// Topology vocabulary extension (TOP): Requirements 4–6.
    TopologyVocabulary,
    /// Geometry extension (GEOEXT): Requirements 7–20.
    Geometry,
    /// Geometry topology extension (GTOP): Requirements 21–24.
    GeometryTopology,
    /// RDFS entailment extension (RDFSE): Requirements 25–27.
    RdfsEntailment,
    /// Query rewrite extension (QRW): Requirements 28–30.
    QueryRewrite,
}

impl Extension {
    pub const ALL: [Self; 6] = [
        Self::Core,
        Self::TopologyVocabulary,
        Self::Geometry,
        Self::GeometryTopology,
        Self::RdfsEntailment,
        Self::QueryRewrite,
    ];

    /// The abbreviation of the extension as used in the paper (e.g., `GEOEXT`).
    pub fn abbreviation(self) -> &'static str {
        match self {
            Self::Core => "CORE",
            Self::TopologyVocabulary => "TOP",
            Self::Geometry => "GEOEXT",
            Self::GeometryTopology => "GTOP",
            Self::RdfsEntailment => "RDFSE",
            Self::QueryRewrite => "QRW",
        }
    }
}

impl fmt::Display for Extension {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.abbreviation())
    }
}

/// The number of geometry arguments of a GeoSPARQL function. Determines with which combinations
/// of WKT and GML literals the benchmark tests the function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FunctionArity {
    /// Tested with a WKT literal and with a GML literal.
    Unary,
    /// Tested with WKT-WKT, GML-GML, WKT-GML, and GML-WKT literals.
    Binary,
}

impl FunctionArity {
    /// The share of each serialization variant in the score of the function, in the order of
    /// the queries. The WKT-only, the GML-only, and the mixed variants contribute one third
    /// each, with the two mixed variants sharing their third.
    fn variant_weights(self) -> &'static [f64] {
        match self {
            Self::Unary => &[1.0 / 2.0, 1.0 / 2.0],
            Self::Binary => &[1.0 / 3.0, 1.0 / 3.0, 1.0 / 6.0, 1.0 / 6.0],
        }
    }
}

/// How the queries that test a requirement are named and weighted.
#[derive(Debug, Clone, Copy)]
enum QueryLayout {
    /// The requirement cannot be tested automatically.
    Untested,
    /// A single query (`query-rNN`).
    Single,
    /// Equally weighted queries (`query-rNN-1` to `query-rNN-n`).
    SubTests(usize),
    /// A single function tested with different serializations (`query-rNN-1` to `query-rNN-n`).
    Function(FunctionArity),
    /// Equally weighted functions, each tested with different serializations
    /// (`query-rNN-1-1` to `query-rNN-n-m`).
    Functions(&'static [FunctionArity]),
}

/// A requirement of the GeoSPARQL 1.0 standard.
#[derive(Debug)]
pub struct Requirement {
    /// The number of the requirement in the standard.
    pub number: u8,
    /// The extension that defines the requirement.
    pub extension: Extension,
    /// The path of the requirement's URI relative to
    /// `http://www.opengis.net/spec/geosparql/1.0/req/`.
    pub name: &'static str,
    layout: QueryLayout,
}

/// A query of the benchmark.
#[derive(Debug, Clone)]
pub struct BenchmarkQuery {
    /// The file name of the query without its extension (e.g., `query-r19-4-1`).
    pub id: String,
    /// The share of the query in the score of its requirement.
    pub weight: f64,
}

impl Requirement {
    const fn new(
        number: u8,
        extension: Extension,
        name: &'static str,
        layout: QueryLayout,
    ) -> Self {
        Self {
            number,
            extension,
            name,
            layout,
        }
    }

    /// Whether the benchmark tests this requirement. The only untested requirement is
    /// Req. 17 ("Implementations shall document supported GML profiles").
    pub fn is_tested(&self) -> bool {
        !matches!(self.layout, QueryLayout::Untested)
    }

    /// Returns the queries that test this requirement.
    pub fn queries(&self) -> Vec<BenchmarkQuery> {
        let prefix = format!("query-r{:02}", self.number);
        match self.layout {
            QueryLayout::Untested => Vec::new(),
            QueryLayout::Single => vec![BenchmarkQuery {
                id: prefix,
                weight: 1.0,
            }],
            QueryLayout::SubTests(count) => (1..=count)
                .map(|i| BenchmarkQuery {
                    id: format!("{prefix}-{i}"),
                    weight: 1.0 / count as f64,
                })
                .collect(),
            QueryLayout::Function(arity) => serialization_variants(&prefix, arity, 1.0),
            QueryLayout::Functions(functions) => functions
                .iter()
                .zip(1..)
                .flat_map(|(arity, i)| {
                    serialization_variants(
                        &format!("{prefix}-{i}"),
                        *arity,
                        1.0 / functions.len() as f64,
                    )
                })
                .collect(),
        }
    }
}

fn serialization_variants(
    prefix: &str,
    arity: FunctionArity,
    function_weight: f64,
) -> Vec<BenchmarkQuery> {
    arity
        .variant_weights()
        .iter()
        .zip(1..)
        .map(|(weight, i)| BenchmarkQuery {
            id: format!("{prefix}-{i}"),
            weight: function_weight * weight,
        })
        .collect()
}

/// Returns the requirement with the given number.
pub fn find_requirement(number: u8) -> Option<&'static Requirement> {
    REQUIREMENTS
        .iter()
        .find(|requirement| requirement.number == number)
}

/// The requirements of the GeoSPARQL 1.0 standard.
pub static REQUIREMENTS: [Requirement; 30] = {
    use Extension::*;
    use FunctionArity::*;
    use QueryLayout::*;

    [
        Requirement::new(1, Core, "core/sparql-protocol", Single),
        Requirement::new(2, Core, "core/spatial-object-class", Single),
        Requirement::new(3, Core, "core/feature-class", Single),
        Requirement::new(
            4,
            TopologyVocabulary,
            "topology-vocab-extension/sf-spatial-relations",
            SubTests(8),
        ),
        Requirement::new(
            5,
            TopologyVocabulary,
            "topology-vocab-extension/eh-spatial-relations",
            SubTests(8),
        ),
        Requirement::new(
            6,
            TopologyVocabulary,
            "topology-vocab-extension/rcc8-spatial-relations",
            SubTests(8),
        ),
        Requirement::new(7, Geometry, "geometry-extension/geometry-class", Single),
        Requirement::new(
            8,
            Geometry,
            "geometry-extension/feature-properties",
            SubTests(2),
        ),
        Requirement::new(
            9,
            Geometry,
            "geometry-extension/geometry-properties",
            SubTests(6),
        ),
        Requirement::new(10, Geometry, "geometry-extension/wkt-literal", Single),
        Requirement::new(
            11,
            Geometry,
            "geometry-extension/wkt-literal-default-srs",
            Single,
        ),
        Requirement::new(12, Geometry, "geometry-extension/wkt-axis-order", Single),
        Requirement::new(
            13,
            Geometry,
            "geometry-extension/wkt-literal-empty",
            SubTests(2),
        ),
        Requirement::new(
            14,
            Geometry,
            "geometry-extension/geometry-as-wkt-literal",
            Single,
        ),
        Requirement::new(15, Geometry, "geometry-extension/gml-literal", Single),
        Requirement::new(
            16,
            Geometry,
            "geometry-extension/gml-literal-empty",
            SubTests(2),
        ),
        Requirement::new(17, Geometry, "geometry-extension/gml-profile", Untested),
        Requirement::new(
            18,
            Geometry,
            "geometry-extension/geometry-as-gml-literal",
            Single,
        ),
        Requirement::new(
            19,
            Geometry,
            "geometry-extension/query-functions",
            Functions(&[
                Binary, // geof:distance
                Unary,  // geof:buffer
                Unary,  // geof:convexHull
                Binary, // geof:intersection
                Binary, // geof:union
                Binary, // geof:difference
                Binary, // geof:symDifference
                Unary,  // geof:envelope
                Unary,  // geof:boundary
            ]),
        ),
        Requirement::new(
            20,
            Geometry,
            "geometry-extension/srid-function",
            Function(Unary),
        ),
        Requirement::new(
            21,
            GeometryTopology,
            "geometry-topology-extension/relate-query-function",
            Function(Binary),
        ),
        Requirement::new(
            22,
            GeometryTopology,
            "geometry-topology-extension/sf-query-functions",
            Functions(&[Binary; 8]),
        ),
        Requirement::new(
            23,
            GeometryTopology,
            "geometry-topology-extension/eh-query-functions",
            Functions(&[Binary; 8]),
        ),
        Requirement::new(
            24,
            GeometryTopology,
            "geometry-topology-extension/rcc8-query-functions",
            Functions(&[Binary; 8]),
        ),
        Requirement::new(
            25,
            RdfsEntailment,
            "rdfs-entailment-extension/bgp-rdfs-ent",
            SubTests(3),
        ),
        Requirement::new(
            26,
            RdfsEntailment,
            "rdfs-entailment-extension/wkt-geometry-types",
            SubTests(2),
        ),
        Requirement::new(
            27,
            RdfsEntailment,
            "rdfs-entailment-extension/gml-geometry-types",
            Single,
        ),
        Requirement::new(
            28,
            QueryRewrite,
            "query-rewrite-extension/sf-query-rewrite",
            SubTests(8),
        ),
        Requirement::new(
            29,
            QueryRewrite,
            "query-rewrite-extension/eh-query-rewrite",
            SubTests(8),
        ),
        Requirement::new(
            30,
            QueryRewrite,
            "query-rewrite-extension/rcc8-query-rewrite",
            SubTests(8),
        ),
    ]
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::path::Path;

    #[test]
    fn requirements_are_numbered_consecutively() {
        for (requirement, number) in REQUIREMENTS.iter().zip(1..) {
            assert_eq!(requirement.number, number);
        }
    }

    #[test]
    fn query_weights_of_each_requirement_sum_to_one() {
        for requirement in REQUIREMENTS.iter().filter(|r| r.is_tested()) {
            let sum = requirement.queries().iter().map(|q| q.weight).sum::<f64>();
            assert!(
                (sum - 1.0).abs() < 1e-9,
                "Weights of requirement {} sum to {sum}",
                requirement.number
            );
        }
    }

    #[test]
    fn queries_match_benchmark_files() {
        let queries_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("suites/geosparql-benchmark/src/main/resources/gsb_queries");
        let files = std::fs::read_dir(&queries_dir)
            .unwrap_or_else(|e| {
                panic!(
                    "Failed to read {}: {e}. Run `git submodule update --init` to check out testsuite/suites/geosparql-benchmark.",
                    queries_dir.display()
                )
            })
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter_map(|name| name.strip_suffix(".rq").map(str::to_owned))
            // Leftovers from an earlier version of the benchmark
            .filter(|name| name.starts_with("query-r"))
            .collect::<BTreeSet<_>>();

        let queries = REQUIREMENTS
            .iter()
            .flat_map(Requirement::queries)
            .map(|query| query.id)
            .collect::<BTreeSet<_>>();

        assert_eq!(queries.len(), 206);
        assert_eq!(queries, files);
    }
}
