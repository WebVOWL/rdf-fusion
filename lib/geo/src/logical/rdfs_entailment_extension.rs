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

use crate::logical::is_bgp_or_quad_pattern;

// GeoSPARQL 1.1's requirement 47 wants full support for RDFS entailment.
// Requirements 48 and 49 can be implemnented independently just by rewriting queries.
// However, implementing requirement 47 and providing the appropriate RDFS resources also implements 48 and 49.

// I am leaving this skeleton for an entailment-AnalyzerRule here while we decide if it's worth spending time on.

macro_rules! blank {
    () => {
        TermPattern::BlankNode(BlankNode::default())
    };
}

macro_rules! rdf_type {
    () => {
        NamedNodePattern::NamedNode(NamedNode::new_unchecked(rdf!("type")))
    };
}

macro_rules! rdfs_named_node {
    ($name:ident, $e:expr) => {
        macro_rules! $name {
            () => {
                NamedNodePattern::NamedNode(NamedNode::new_unchecked(rdfs!($e)))
            };
        }
    };
}

macro_rules! rdfs_term {
    ($name:ident, $e:expr) => {
        macro_rules! $name {
            () => {
                TermPattern::NamedNode(NamedNode::new_unchecked(rdfs!($e)))
            };
        }
    };
}

rdfs_named_node!(rdfs_domain, "domain");
rdfs_named_node!(rdfs_range, "range");
rdfs_named_node!(rdfs_subClassOf, "subClassOf");
rdfs_named_node!(rdfs_subPropertyOf, "subPropertyOf");

rdfs_term!(rdfs_Datatype, "Datatype");
rdfs_term!(rdfs_Class, "Class");
rdfs_term!(
    rdfs_ContainerMembershipProperty,
    "ContainerMembershipProperty"
);

macro_rules! T {
    ($s:expr,$p:expr,$o:expr $(,)?) => {
        TriplePattern {
            subject: $s,
            predicate: $p,
            object: $o,
        }
    };
}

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

    fn try_derive(
        &self,
        triple: &TriplePattern,
    ) -> Option<DFResult<RdfFusionLogicalPlanBuilder>> {
        /*
        These are the entailed patterns from https://www.w3.org/TR/rdf11-mt/#patterns-of-rdfs-entailment-informative.
        To rewrite queries for RDFS entailment, we add the results from the patterns that entail these patterns
        iff these patterns don't already produce those results.
        */
        Some(match triple {
            // RDFS 1
            TriplePattern {
                subject: TermPattern::Variable(s),
                predicate: NamedNodePattern::NamedNode(p),
                object: TermPattern::NamedNode(o),
            } if p.as_str() == rdf!("type") && o.as_str() == rdfs!("Datatype") => {
                // FIXME RDFS 1 returns nothing! It should return all the IRIs for which we know a datatype.
                self.builder.create_values(
                    &[s.clone()],
                    &[vec![/* I should hold all the IRIs as GroundTerm::NamedNodes! */]],
                )
            }
            // RDFS 4a // RDFS 4b
            TriplePattern {
                subject,
                predicate: NamedNodePattern::NamedNode(p),
                object: TermPattern::NamedNode(o),
            } if p.as_str() == rdf!("type") && o.as_str() == rdfs!("Resource") => {
                let property =
                    NamedNodePattern::Variable(Variable::new_unchecked("property"));

                let rdfs4a = self.builder.create_pattern(
                    self.active_graph.clone(),
                    self.graph_variables.cloned(),
                    T!(subject.clone(), property.clone(), blank!()),
                );

                let rdfs4b = self.builder.create_pattern(
                    self.active_graph.clone(),
                    self.graph_variables.cloned(),
                    T!(blank!(), property.clone(), subject.clone()),
                );

                rdfs4b.build().and_then(|rdfs4b| rdfs4a.union(rdfs4b))
            }
            // RDFS 2 // RDFS 3
            TriplePattern {
                subject,
                predicate: NamedNodePattern::NamedNode(p),
                object,
            } if p.as_str() == rdf!("type") => {
                let property = Variable::new_unchecked("property");

                let rdfs2 = self.builder.create_bgp(
                    &self.active_graph,
                    self.graph_variables,
                    &[
                        T!(
                            TermPattern::Variable(property.clone()),
                            rdfs_domain!(),
                            object.clone()
                        ),
                        T!(
                            subject.clone(),
                            NamedNodePattern::Variable(property.clone()),
                            blank!()
                        ),
                    ],
                );

                let rdfs3 = self.builder.create_bgp(
                    &self.active_graph,
                    self.graph_variables,
                    &[
                        T!(
                            TermPattern::Variable(property.clone()),
                            rdfs_range!(),
                            object.clone()
                        ),
                        T!(
                            blank!(),
                            NamedNodePattern::Variable(property.clone()),
                            subject.clone()
                        ),
                    ],
                );

                rdfs3.and_then(|rdfs3| rdfs2?.union(rdfs3.build()?))
            }
            // RDFS 6
            TriplePattern {
                subject,
                predicate: NamedNodePattern::NamedNode(p),
                object,
            } if p.as_str() == rdfs!("subPropertyOf") && subject == object => {
                Ok(self.builder.create_pattern(
                    self.active_graph.clone(),
                    self.graph_variables.cloned(),
                    T!(
                        subject.clone(),
                        rdf_type!(),
                        TermPattern::NamedNode(NamedNode::new_unchecked(rdf!(
                            "Property"
                        ))),
                    ),
                ))
            }
            // RDFS 13
            TriplePattern {
                subject,
                predicate: NamedNodePattern::NamedNode(p),
                object: TermPattern::NamedNode(o),
            } if p.as_str() == rdfs!("subClassOf") && o.as_str() == rdfs!("Literal") => {
                Ok(self.builder.create_pattern(
                    self.active_graph.clone(),
                    self.graph_variables.cloned(),
                    T!(subject.clone(), rdf_type!(), rdfs_Datatype!()),
                ))
            }
            // RDFS 5
            TriplePattern {
                subject,
                predicate: NamedNodePattern::NamedNode(p),
                object,
            } if p.as_str() == rdfs!("subPropertyOf") => {
                let property = Variable::new_unchecked("property");

                self.builder.create_bgp(
                    &self.active_graph,
                    self.graph_variables,
                    &[
                        T!(
                            subject.clone(),
                            rdfs_subPropertyOf!(),
                            TermPattern::Variable(property.clone())
                        ),
                        T!(
                            TermPattern::Variable(property.clone()),
                            rdfs_subPropertyOf!(),
                            object.clone()
                        ),
                    ],
                )
            }
            // RDFS 8
            TriplePattern {
                subject,
                predicate: NamedNodePattern::NamedNode(p),
                object: TermPattern::NamedNode(o),
            } if p.as_str() == rdfs!("subClassOf") && o.as_str() == rdfs!("Resource") => {
                Ok(self.builder.create_pattern(
                    self.active_graph.clone(),
                    self.graph_variables.cloned(),
                    T!(subject.clone(), rdf_type!(), rdfs_Class!()),
                ))
            }
            // RDFS 9
            TriplePattern {
                subject,
                predicate: NamedNodePattern::NamedNode(p),
                object,
            } if p.as_str() == rdf!("type") => {
                let class = Variable::new_unchecked("class");

                self.builder.create_bgp(
                    &self.active_graph,
                    self.graph_variables,
                    &[
                        T!(
                            TermPattern::Variable(class.clone()),
                            rdfs_subClassOf!(),
                            object.clone()
                        ),
                        T!(
                            subject.clone(),
                            rdf_type!(),
                            TermPattern::Variable(class.clone())
                        ),
                    ],
                )
            }
            // RDFS 12
            TriplePattern {
                subject,
                predicate: NamedNodePattern::NamedNode(p),
                object: TermPattern::NamedNode(o),
            } if p.as_str() == rdfs!("subPropertyOf")
                && o.as_str() == rdfs!("member") =>
            {
                Ok(self.builder.create_pattern(
                    self.active_graph.clone(),
                    self.graph_variables.cloned(),
                    T!(
                        subject.clone(),
                        rdf_type!(),
                        rdfs_ContainerMembershipProperty!()
                    ),
                ))
            }
            // RDFS 10
            TriplePattern {
                subject,
                predicate: NamedNodePattern::NamedNode(p),
                object,
            } if p.as_str() == rdfs!("subClassOf") && subject == object => {
                Ok(self.builder.create_pattern(
                    self.active_graph.clone(),
                    self.graph_variables.cloned(),
                    T!(subject.clone(), rdf_type!(), rdfs_Class!(),),
                ))
            }
            // RDFS 11
            TriplePattern {
                subject,
                predicate: NamedNodePattern::NamedNode(p),
                object,
            } if p.as_str() == rdfs!("subClassOf") => {
                let class = Variable::new_unchecked("class");

                self.builder.create_bgp(
                    &self.active_graph,
                    self.graph_variables,
                    &[
                        T!(
                            subject.clone(),
                            rdfs_subClassOf!(),
                            TermPattern::Variable(class.clone())
                        ),
                        T!(
                            TermPattern::Variable(class.clone()),
                            rdfs_subClassOf!(),
                            object.clone()
                        ),
                    ],
                )
            }
            // RDFS 7
            TriplePattern {
                subject,
                predicate: NamedNodePattern::NamedNode(p),
                object,
            } => {
                let property = Variable::new_unchecked("property");
                self.builder.create_bgp(
                    &self.active_graph,
                    self.graph_variables,
                    &[
                        T!(
                            TermPattern::Variable(property.clone()),
                            rdfs_subPropertyOf!(),
                            TermPattern::NamedNode(p.clone())
                        ),
                        T!(
                            subject.clone(),
                            NamedNodePattern::Variable(property.clone()),
                            object.clone()
                        ),
                    ],
                )
            }
            _ => None?,
        })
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
