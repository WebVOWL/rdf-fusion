use datafusion::{
    config::ConfigOptions, logical_expr::LogicalPlan, optimizer::AnalyzerRule,
};
use rdf_fusion_common::DFResult;

// GeoSPARQL 1.1's requirement 47 wants full support for RDFS entailment.
// Requirements 48 and 49 can be implemnented independently just by rewriting queries.
// However, implementing requirement 47 and providing the appropriate RDFS resources also implements 48 and 49.

// I am leaving this skeleton for an entailment-AnalyzerRule here while we decide if it's worth spending time on.

#[derive(Debug)]
struct EntailmentRule;

impl AnalyzerRule for EntailmentRule {
    fn analyze(
        &self,
        _plan: LogicalPlan,
        _config: &ConfigOptions,
    ) -> DFResult<LogicalPlan> {
        todo!()
    }

    fn name(&self) -> &str {
        "rdfs_entailment_extension"
    }
}
