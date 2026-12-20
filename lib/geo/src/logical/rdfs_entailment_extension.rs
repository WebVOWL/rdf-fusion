use std::sync::Arc;

use datafusion::{
    common::tree_node::{Transformed, TreeNode, TreeNodeRecursion},
    config::ConfigOptions,
    logical_expr::{Extension, LogicalPlan},
    optimizer::AnalyzerRule,
};

use rdf_fusion::logical::{
    RdfFusionLogicalPlanBuilder, RdfFusionLogicalPlanBuilderContext, bgp::BgpNode,
    join::SparqlJoinType, quad_pattern::QuadPatternNode,
};
use rdf_fusion_common::{
    ActiveGraph, BlankNode, DFResult, NamedNode, NamedNodePattern, TermPattern,
    TriplePattern, Variable,
};
use rdf_fusion_extensions::RdfFusionContextView;

use crate::logical::distinct_union;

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

    fn rewrite_bgp(&self, plan: LogicalPlan) -> DFResult<Transformed<LogicalPlan>> {
        if let LogicalPlan::Extension(ext) = plan.clone()
            && let Some(bgp) = ext.node.as_any().downcast_ref::<BgpNode>()
        {
            // Basic Graph Patterns join a bunch of sub-plans together. We need to replace only the ones we transform.
            let mut plans = bgp
                .patterns
                .iter()
                .cloned()
                .map(|pattern| self.rewrite(pattern))
                .collect::<DFResult<Vec<_>>>()?;

            let derived_plans = plans
                .extract_if(0.., |plan| plan.transformed)
                .map(|plan| plan.data)
                .collect::<Vec<_>>();

            let mut derived_plans_iter = derived_plans.into_iter();
            let extended_plan = derived_plans_iter
                .next()
                .map(|init| self.builder.create(Arc::new(init)));

            extended_plan
                .map(|mut extended_plan| {
                    for derived_plan in derived_plans_iter {
                        extended_plan = extended_plan.join(
                            derived_plan,
                            SparqlJoinType::Inner,
                            None,
                        )?;
                    }
                    // The nodes we didn't transform can stay in a BGP.
                    if !plans.is_empty() {
                        let residual_bgp = LogicalPlan::Extension(Extension {
                            node: Arc::new(BgpNode::try_new(
                                plans.iter().map(|plan| plan.data.clone()).collect(),
                                vec![],
                                None,
                                vec![],
                            )?),
                        });
                        extended_plan = extended_plan.join(
                            residual_bgp,
                            SparqlJoinType::Inner,
                            None,
                        )?;
                    }

                    extended_plan =
                        extended_plan.decode_for_exprs(bgp.filters.as_slice())?;

                    for expr in bgp.filters.clone() {
                        extended_plan = extended_plan.filter(expr)?
                    }
                    extended_plan = extended_plan.project(
                        bgp.columns_to_decode
                            .clone()
                            .into_iter()
                            .map(|column| Variable::new_unchecked(column.name()))
                            .collect::<Vec<_>>()
                            .as_slice(),
                    )?;

                    Ok(Transformed::complete(extended_plan.build()?))
                })
                .unwrap_or_else(|| Ok(Transformed::no(plan)))
        } else {
            Ok(Transformed::no(plan))
        }
    }

    fn rewrite_quad(&self, plan: LogicalPlan) -> DFResult<Transformed<LogicalPlan>> {
        if let LogicalPlan::Extension(ref ext) = plan
            && let Some(quad) = ext.node.as_any().downcast_ref::<QuadPatternNode>()
            && let Some(derived) = self.try_derive(&quad.quad_pattern().triple_pattern)
        {
            let rewritten_plan = self.rewrite(derived?.build()?)?;
            Ok(Transformed::complete(
                distinct_union(self.builder.create(Arc::new(rewritten_plan.data)), plan)?
                    .build()?,
            ))
        } else {
            Ok(Transformed::no(plan))
        }
    }

    // transform_down not does provide the fine control needed to rewrite correctly, so we do the traversal ourselves.
    fn rewrite(&self, plan: LogicalPlan) -> DFResult<Transformed<LogicalPlan>> {
        Ok(Transformed::no(plan))
        /*if let LogicalPlan::Extension(ref ext) = plan
            && let Some(bgp) = ext.node.as_any().downcast_ref::<BgpNode>()
        {
            if let Some(derived_plan) = self.try_derive_from_bgp(bgp) {
                let transformed_plans = bgp
                    .patterns
                    .into_iter()
                    .map(|pattern| self.rewrite(pattern))
                    .collect::<DFResult<Vec<_>>>()?;
                let (plans, transformed_plans): (Vec<_>, Vec<_>) = transformed_plans
                    .into_iter()
                    .partition_map(|transformed_plan| {
                        if transformed_plan.transformed {
                            Either::Right(transformed_plan.data)
                        } else {
                            Either::Left(transformed_plan.data)
                        }
                    });
                if transformed_plans.is_empty() {
                    Ok(Transformed::new(
                        LogicalPlan::Extension(Extension {
                            node: Arc::new(BgpNode::try_new(
                                plans,
                                bgp.filters,
                                bgp.projection,
                                bgp.columns_to_decode,
                            )?),
                        }),
                        false,
                        TreeNodeRecursion::Jump,
                    ))
                } else {
                    let mut iter = transformed_plans.into_iter();
                    let mut extended_plan = self.builder.create(Arc::new(
                        iter.next().expect("Non-empty iterator should return Some"),
                    ));
                    for transformed_plan in iter {
                        extended_plan = extended_plan.join(
                            transformed_plan,
                            SparqlJoinType::Inner,
                            None,
                        )?;
                    }
                    if !plans.is_empty() {
                        extended_plan = extended_plan.join(
                            LogicalPlan::Extension(Extension {
                                node: Arc::new(BgpNode::try_new(
                                    plans,
                                    bgp.filters,
                                    bgp.projection,
                                    bgp.columns_to_decode,
                                )?),
                            }),
                            SparqlJoinType::Inner,
                            None,
                        )?;
                    }
                    Ok(Transformed::complete(extended_plan.build()?))
                }
            } else {
                Ok(Transformed::new(plan, false, TreeNodeRecursion::Jump))
            }
        } else if let LogicalPlan::Extension(ref ext) = plan
            && let Some(quad) = ext.node.as_any().downcast_ref::<QuadPatternNode>()
        {
            if let Some(derived_plan) = self.try_derive_from_quad(quad) {
                let final_plan = self
                    .builder
                    .create(Arc::new(plan))
                    .union(self.rewrite(derived_plan?.build()?)?.data)?;
                Ok(Transformed::complete(final_plan.build()?))
            } else {
                Ok(Transformed::no(plan))
            }
        } else {
            plan.map_children(|child| self.rewrite(child))
        }*/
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

// Since we will almost always lack the RDFS-data in our graph,
// we must rewrite certain terms to be able to query it properly.
#[derive(Debug)]
struct RdfsResolutionRule<'a> {
    builder: RdfFusionLogicalPlanBuilderContext,
    active_graph: ActiveGraph,
    graph_variables: Option<&'a Variable>,
}

impl<'a> RdfsResolutionRule<'a> {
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
