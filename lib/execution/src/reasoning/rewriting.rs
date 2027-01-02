use std::sync::Arc;

use datafusion::{
    common::tree_node::TreeNode, config::ConfigOptions, logical_expr::LogicalPlan,
    optimizer::AnalyzerRule,
};

use rdf_fusion_common::DFResult;
use rdf_fusion_extensions::RdfFusionContextView;
use rdf_fusion_logical::RdfFusionLogicalPlanBuilderContext;

use crate::reasoning::{RdfsEntailment, rewriting_utils::try_derive};

#[derive(Debug)]
pub struct EntailmentRule {
    builder: RdfFusionLogicalPlanBuilderContext,
    entailment: RdfsEntailment,
}

impl<'a> EntailmentRule {
    pub fn new(context: RdfFusionContextView, entailment: RdfsEntailment) -> Self {
        Self {
            builder: RdfFusionLogicalPlanBuilderContext::new(context),

            entailment,
        }
    }
}

impl AnalyzerRule for EntailmentRule {
    fn analyze(
        &self,
        plan: LogicalPlan,
        _config: &ConfigOptions,
    ) -> DFResult<LogicalPlan> {
        let rw = self.entailment.scheme();
        let transformed_plan =
            plan.transform_up(|plan| try_derive(&rw, &self.builder, plan))?;
        Ok(transformed_plan.data)
    }

    fn name(&self) -> &str {
        "rdfs_entailment_rewriter"
    }
}

pub fn rdfs_entailment_rule(
    context: RdfFusionContextView,
    entailment: RdfsEntailment,
) -> Arc<dyn AnalyzerRule + Send + Sync> {
    Arc::new(EntailmentRule::new(context, entailment))
}
