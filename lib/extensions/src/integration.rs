use std::sync::Arc;

use datafusion::{
    logical_expr::{AggregateUDF, ScalarUDF},
    optimizer::{AnalyzerRule, OptimizerRule},
    physical_optimizer::PhysicalOptimizerRule,
};
use rdf_fusion_encoding::RdfFusionEncodings;

use crate::RdfFusionContextView;

/// The type signature for building a custom scalar function.
pub type FnScalarUDF = Box<fn(RdfFusionEncodings) -> Arc<ScalarUDF>>;

/// The type signature for building a custom aggregate function.
pub type FnAggregateUDF = Box<fn(RdfFusionEncodings) -> Arc<AggregateUDF>>;

/// The type signature for building a custom analyzer rule.
pub type FnAnalyzerRule = fn(RdfFusionContextView) -> Arc<dyn AnalyzerRule + Send + Sync>;

/// The type signature for building a custom optimizer rule.
pub type FnOptimizerRule =
    fn(RdfFusionContextView) -> Arc<dyn OptimizerRule + Send + Sync>;

/// The type signature for building a custom physical optimizer rule.
pub type FnPhysicalOptimizerRule =
    fn(RdfFusionContextView) -> Arc<dyn PhysicalOptimizerRule + Send + Sync>;
