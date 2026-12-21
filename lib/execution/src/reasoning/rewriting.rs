use std::sync::Arc;

use datafusion::{
    common::tree_node::{Transformed, TreeNode},
    config::ConfigOptions,
    logical_expr::LogicalPlan,
    optimizer::AnalyzerRule,
};

use rdf_fusion_common::{
    ActiveGraph, BlankNode, DFResult, NamedNode, NamedNodePattern, TermPattern,
    TriplePattern, Variable,
};
use rdf_fusion_extensions::RdfFusionContextView;
use rdf_fusion_logical::{
    RdfFusionLogicalPlanBuilder, RdfFusionLogicalPlanBuilderContext,
    quad_pattern::QuadPatternNode,
};

use crate::reasoning::RdfsEntailment;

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
    entailment: Arc<RdfsEntailment>,
    active_graph: ActiveGraph,
    graph_variables: Option<&'a Variable>,
}

impl<'a> EntailmentRule<'a> {
    pub fn new(
        context: RdfFusionContextView,
        entailment: Arc<RdfsEntailment>,
        active_graph: ActiveGraph,
        graph_variables: Option<&'a Variable>,
    ) -> Self {
        Self {
            builder: RdfFusionLogicalPlanBuilderContext::new(context),
            active_graph,
            graph_variables,
            entailment,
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

    // transform_down not does provide the fine control needed to rewrite correctly, so we do the traversal ourselves.
    fn rewrite(&self, plan: LogicalPlan) -> DFResult<Transformed<LogicalPlan>> {
        if let LogicalPlan::Extension(ref ext) = plan
            && let Some(quad) = ext.node.as_any().downcast_ref::<QuadPatternNode>()
            && let Some(derived) = self.try_derive(&quad.quad_pattern().triple_pattern)
        {
            // Note that we only rewrite the derived plan and not the original to avoid an infinite loop.
            let rewritten_plan = self.rewrite(derived?.build()?)?;
            Ok(Transformed::complete(
                self.builder
                    .create(Arc::new(rewritten_plan.data))
                    .union(plan)?
                    .distinct()?
                    .build()?,
            ))
        } else {
            plan.map_children(|child| self.rewrite(child))
        }
    }
}

impl<'a> AnalyzerRule for EntailmentRule<'a> {
    fn analyze(
        &self,
        plan: LogicalPlan,
        _config: &ConfigOptions,
    ) -> DFResult<LogicalPlan> {
        let transformed_plan = self.rewrite(plan)?;
        Ok(transformed_plan.data)
    }

    fn name(&self) -> &str {
        "rdfs_entailment_rewriter"
    }
}

pub fn rdfs_entailment_rule(
    context: RdfFusionContextView,
    entailment: Arc<RdfsEntailment>,
) -> Arc<dyn AnalyzerRule + Send + Sync> {
    Arc::new(EntailmentRule::new(
        context,
        entailment,
        ActiveGraph::DefaultGraph,
        None,
        // TODO: Get these from somewhere
    ))
}

// Since we may lack the relevant RDFS-data in our graph,
// we must rewrite certain terms to be able to query it properly.
#[derive(Debug)]
struct RdfsResolutionRule<'a> {
    builder: RdfFusionLogicalPlanBuilderContext,
    entailment: Arc<RdfsEntailment>,
    active_graph: ActiveGraph,
    graph_variables: Option<&'a Variable>,
}

impl<'a> RdfsResolutionRule<'a> {
    pub fn new(
        context: RdfFusionContextView,
        entailment: Arc<RdfsEntailment>,
        active_graph: ActiveGraph,
        graph_variables: Option<&'a Variable>,
    ) -> Self {
        Self {
            builder: RdfFusionLogicalPlanBuilderContext::new(context),
            entailment,
            active_graph,
            graph_variables,
        }
    }
    /*
    // sss rdf:type ooo
    fn resolve_rdf_type() {}

    // sss rdfs:subClassOf ooo
    fn resolve_rdfs_subclassof() {}

    // sss rdfs:subPropertyOf ooo
    fn resolve_rdfs_subpropertyof() {}

    // sss rdfs:domain ooo
    fn resolve_rdfs_domain() {}

    // sss rdfs:range ooo
    fn resolve_rdfs_range() {}

    // rfds:Class
    fn resolve_rdfs_class() {}

    // rdfs:Datatype
    fn resolve_rdfs_datatype() {}

    // rdf:Property
    fn resolve_rdf_property() {}
     */
}

impl<'a> AnalyzerRule for RdfsResolutionRule<'a> {
    fn analyze(
        &self,
        plan: LogicalPlan,
        _config: &ConfigOptions,
    ) -> DFResult<LogicalPlan> {
        todo!()
    }

    fn name(&self) -> &str {
        "rdfs_entailment_resolver"
    }
}

pub fn rdfs_resolution_rule(
    context: RdfFusionContextView,
    entailment: Arc<RdfsEntailment>,
) -> Arc<dyn AnalyzerRule + Send + Sync> {
    Arc::new(RdfsResolutionRule::new(
        context,
        entailment,
        ActiveGraph::DefaultGraph,
        None,
        // TODO: Get these from somewhere
    ))
}
