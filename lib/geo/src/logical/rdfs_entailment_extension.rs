use std::{
    collections::{HashSet, VecDeque},
    sync::Arc,
};

use datafusion::{
    common::tree_node::{Transformed, TreeNode, TreeNodeRecursion},
    config::ConfigOptions,
    logical_expr::LogicalPlan,
    optimizer::AnalyzerRule,
};
use rdf_fusion::logical::{
    RdfFusionLogicalPlanBuilder, RdfFusionLogicalPlanBuilderContext, bgp::BgpNode,
    quad_pattern::QuadPatternNode,
};
use rdf_fusion_common::{
    ActiveGraph, BlankNode, DFResult, NamedNode, NamedNodePattern, TermPattern,
    TriplePattern, Variable,
};
use rdf_fusion_extensions::RdfFusionContextView;

use crate::logical::{
    is_bgp_or_quad_pattern,
    rdfs_data::{
        IMMEDIATE_SUBCLASSES, get_subproperties, properties_with_domain,
        properties_with_range,
    },
};

// GeoSPARQL 1.1's requirement 47 wants full support for RDFS entailment.
// Requirements 48 and 49 can be implemnented independently just by rewriting queries.
// However, implementing requirement 47 and providing the appropriate RDFS resources also implements 48 and 49.

// I am leaving this skeleton for an entailment-AnalyzerRule here while we decide if it's worth spending time on.

#[derive(Debug)]
struct EntailmentRule<'a> {
    builder: RdfFusionLogicalPlanBuilderContext,
    active_graph: ActiveGraph,
    graph_variables: Option<&'a Variable>,
}

impl<'a> EntailmentRule<'a> {
    pub fn new(
        context: RdfFusionContextView,
        active_graph: ActiveGraph,
        graph_variables: Option<&'a Variable>,
    ) -> Self {
        Self {
            builder: RdfFusionLogicalPlanBuilderContext::new(context),
            active_graph,
            graph_variables,
        }
    }

    /// Derive all [TriplePattern]s where the predicate is a direct subproperty of the predicate in the given [TriplePattern].
    fn entail_subproperties(
        TriplePattern {
            subject,
            predicate,
            object,
        }: &TriplePattern,
    ) -> Vec<TriplePattern> {
        if let NamedNodePattern::NamedNode(node) = predicate
            && let subproperties = get_subproperties(node.as_str())
            && !subproperties.is_empty()
        {
            subproperties
                .into_iter()
                .map(|p| TriplePattern {
                    subject: subject.clone(),
                    predicate: NamedNodePattern::NamedNode(NamedNode::new_unchecked(*p)),
                    object: object.clone(),
                })
                .collect()
        } else {
            Vec::new()
        }
    }

    /// Derive all [TriplePattern]s where the subject is a direct subclasses of the subject in the given [TriplePattern].
    fn entail_subject_type(
        TriplePattern {
            subject,
            predicate,
            object,
        }: &TriplePattern,
    ) -> Vec<TriplePattern> {
        if let TermPattern::NamedNode(node) = subject
            && let Some(subclasses) = IMMEDIATE_SUBCLASSES.get(node.as_str())
        {
            subclasses
                .into_iter()
                .map(|s| TriplePattern {
                    subject: TermPattern::NamedNode(NamedNode::new_unchecked(*s)),
                    predicate: predicate.clone(),
                    object: object.clone(),
                })
                .collect()
        } else {
            Vec::new()
        }
    }

    /// Derive all [TriplePattern]s where the object is a direct subclasses of the subject in the given [TriplePattern].
    fn entail_object_type(
        TriplePattern {
            subject,
            predicate,
            object,
        }: &TriplePattern,
    ) -> Vec<TriplePattern> {
        if let TermPattern::NamedNode(node) = object
            && let Some(subclasses) = IMMEDIATE_SUBCLASSES.get(node.as_str())
        {
            subclasses
                .into_iter()
                .map(|s| TriplePattern {
                    subject: subject.clone(),
                    predicate: predicate.clone(),
                    object: TermPattern::NamedNode(NamedNode::new_unchecked(*s)),
                })
                .collect()
        } else {
            Vec::new()
        }
    }

    /// Return all items for which the given type can be derived. Subclasses of the given type are not considered.
    fn rdf_type_plan(
        &self,
        var: &Variable,
        rdf_type: &str,
    ) -> DFResult<RdfFusionLogicalPlanBuilder> {
        // Create a pattern to find explicitly declared instances.
        let mut plan = self.builder.create_pattern(
            self.active_graph.clone(),
            self.graph_variables.cloned(),
            TriplePattern {
                subject: TermPattern::Variable(var.clone()),
                predicate: NamedNodePattern::NamedNode(NamedNode::new_unchecked(rdf!(
                    "type"
                ))),
                object: TermPattern::NamedNode(NamedNode::new_unchecked(rdf_type)),
            },
        );
        // Infer instances from the domains of properties.
        for property in properties_with_domain(rdf_type) {
            plan = plan.union(
                self.builder
                    .create_pattern(
                        self.active_graph.clone(),
                        self.graph_variables.cloned(),
                        TriplePattern {
                            subject: TermPattern::Variable(var.clone()),
                            predicate: NamedNodePattern::NamedNode(
                                NamedNode::new_unchecked(*property),
                            ),
                            object: TermPattern::BlankNode(BlankNode::default()),
                        },
                    )
                    .build()?,
            )?;
        }
        // Infer instances from the ranges of properties.
        for property in properties_with_range(rdf_type) {
            plan = plan.union(
                self.builder
                    .create_pattern(
                        self.active_graph.clone(),
                        self.graph_variables.cloned(),
                        TriplePattern {
                            subject: TermPattern::BlankNode(BlankNode::default()),
                            predicate: NamedNodePattern::NamedNode(
                                NamedNode::new_unchecked(*property),
                            ),
                            object: TermPattern::Variable(var.clone()),
                        },
                    )
                    .build()?,
            )?;
        }
        Ok(plan)
    }

    fn try_rewrite_with_entailment(&self, triple: &TriplePattern) {
        /*
        These are the entailed patterns from https://www.w3.org/TR/rdf11-mt/#patterns-of-rdfs-entailment-informative.
        To rewrite queries for RDFS entailment, we add the results from the patterns that entail these patterns
        iff these patterns don't already produce those results.
        */
        match triple {
            // RDFS 1
            TriplePattern {
                subject,
                predicate: NamedNodePattern::NamedNode(p),
                object: TermPattern::NamedNode(o),
            } if p.as_str() == rdf!("type") && o.as_str() == rdfs!("Datatype") => {}
            // RDFS 2
            TriplePattern {
                subject,
                predicate: NamedNodePattern::NamedNode(p),
                object,
            } if p.as_str() == rdf!("type") => {}
            // RDFS 3
            TriplePattern {
                subject,
                predicate: NamedNodePattern::NamedNode(p),
                object,
            } if p.as_str() == rdf!("type") => {}
            // RDFS 4a
            TriplePattern {
                subject,
                predicate: NamedNodePattern::NamedNode(p),
                object: TermPattern::NamedNode(o),
            } if p.as_str() == rdf!("type") && o.as_str() == rdfs!("Resource") => {}
            // RDFS 4b
            TriplePattern {
                subject,
                predicate: NamedNodePattern::NamedNode(p),
                object: TermPattern::NamedNode(o),
            } if p.as_str() == rdf!("type") && o.as_str() == rdfs!("Resource") => {}
            // RDFS 5
            TriplePattern {
                subject,
                predicate: NamedNodePattern::NamedNode(p),
                object,
            } if p.as_str() == rdfs!("subPropertyOf") => {}
            // RDFS 6
            TriplePattern {
                subject,
                predicate: NamedNodePattern::NamedNode(p),
                object,
            } if p.as_str() == rdfs!("subPropertyOf") && subject == object => {}
            // RDFS 7
            TriplePattern {
                subject,
                predicate,
                object,
            } => {}
            // RDFS 8
            TriplePattern {
                subject,
                predicate: NamedNodePattern::NamedNode(p),
                object: TermPattern::NamedNode(o),
            } if p.as_str() == rdfs!("subClassOf") && o.as_str() == rdfs!("Resource") => {
            }
            // RDFS 9
            TriplePattern {
                subject,
                predicate: NamedNodePattern::NamedNode(p),
                object,
            } if p.as_str() == rdf!("type") => {}
            // RDFS 10
            TriplePattern {
                subject,
                predicate: NamedNodePattern::NamedNode(p),
                object,
            } if p.as_str() == rdfs!("subClassOf") && subject == object => {}
            // RDFS 11
            TriplePattern {
                subject,
                predicate: NamedNodePattern::NamedNode(p),
                object,
            } if p.as_str() == rdfs!("subClassOf") => {}
            // RDFS 12 and 13 are not covered!
            _ => {}
        }
    }
}

impl<'a> AnalyzerRule for EntailmentRule<'a> {
    fn analyze(
        &self,
        plan: LogicalPlan,
        _config: &ConfigOptions,
    ) -> DFResult<LogicalPlan> {
        let transformed_plan = plan.transform_down_up(
            // We need to skip BGPs and Quad Patterns on the way down to avoid transforming the inside of BGPs
            |plan| {
                if is_bgp_or_quad_pattern(&plan) {
                    Ok(Transformed::new(plan, false, TreeNodeRecursion::Jump))
                } else {
                    Ok(Transformed::no(plan))
                }
            },
            |plan| {
                let mut worklist: VecDeque<&QuadPatternNode> = VecDeque::new();
                let mut derived: HashSet<&QuadPatternNode> = HashSet::new();
                if let LogicalPlan::Extension(ref ext) = plan
                    && let Some(bgp_node) = ext.node.as_any().downcast_ref::<BgpNode>()
                {
                    worklist.extend(bgp_node.patterns.iter().filter_map(|pattern| {
                        if let LogicalPlan::Extension(ext) = pattern {
                            ext.node.as_any().downcast_ref::<QuadPatternNode>()
                        } else {
                            None
                        }
                    }));
                    derived.extend(worklist.iter());
                } else if let LogicalPlan::Extension(ref ext) = plan
                    && let Some(quad_pattern_node) =
                        ext.node.as_any().downcast_ref::<QuadPatternNode>()
                {
                    worklist.push_back(quad_pattern_node);
                    derived.insert(quad_pattern_node);
                }

                if worklist.is_empty() {
                    return Ok(Transformed::no(plan));
                }

                let mut extended_plan = self.builder.create_empty_solution();
                while !worklist.is_empty() {
                    let quad = worklist.pop_front();
                }
                let final_plan = extended_plan.union(plan)?.build()?;
                Ok(Transformed::yes(final_plan))
            },
        )?;
        Ok(transformed_plan.data)
    }

    fn name(&self) -> &str {
        "rdfs_entailment_extension"
    }
}

pub fn geo_rdfs_entailment_rule(
    context: RdfFusionContextView,
) -> Arc<dyn AnalyzerRule + Send + Sync> {
    Arc::new(EntailmentRule::new(
        context,
        ActiveGraph::DefaultGraph,
        None,
        // TODO: Get these from somewhere
    ))
}

/* Since we lack the RDFS-data in our graph, we must rewrite certain terms to be able to query them properly.
fn resolve_rdf_type() {}
fn resolve_rdfs_subclassof() {}
fn resolve_rdfs_subpropertyof() {}
fn resolve_rdfs_domain() {}
fn resolve_rdfs_range() {}
fn resolve_rdfs_resource() {}
fn resolve_rdfs_class() {}
fn resolve_rdfs_datatype() {}
fn resolve_rdf_property() {}
 */
