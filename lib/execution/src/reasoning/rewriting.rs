use std::sync::{Arc, RwLockReadGuard};

use datafusion::{
    common::tree_node::{Transformed, TreeNode},
    config::ConfigOptions,
    logical_expr::LogicalPlan,
    optimizer::AnalyzerRule,
};

use rdf_fusion_common::{
    ActiveGraph, BlankNode, DFResult, GroundTerm, NamedNode, NamedNodePattern,
    TermPattern, TriplePattern, Variable,
};
use rdf_fusion_extensions::RdfFusionContextView;
use rdf_fusion_logical::{
    RdfFusionLogicalPlanBuilder, RdfFusionLogicalPlanBuilderContext,
    join::SparqlJoinType, quad_pattern::QuadPatternNode,
};

use crate::reasoning::{RdfsEntailment, RdfsEntailmentScheme};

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

fn all_classes(
    lock: &RwLockReadGuard<RdfsEntailmentScheme>,
) -> Option<Vec<Option<GroundTerm>>> {
    if let vec = lock
        .iter_classes()
        .cloned()
        .map(|prop| Some(GroundTerm::NamedNode(prop)))
        .collect::<Vec<_>>()
        && !vec.is_empty()
    {
        Some(vec)
    } else {
        None
    }
}
fn all_properties(
    lock: &RwLockReadGuard<RdfsEntailmentScheme>,
) -> Option<Vec<Option<GroundTerm>>> {
    if let vec = lock
        .iter_properties()
        .cloned()
        .map(|prop| Some(GroundTerm::NamedNode(prop)))
        .collect::<Vec<_>>()
        && !vec.is_empty()
    {
        Some(vec)
    } else {
        None
    }
}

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

    fn get_class_bindings(&self, term: &TermPattern) -> Option<Vec<Option<GroundTerm>>> {
        let lock = self.entailment.scheme();
        if let TermPattern::NamedNode(c) = term {
            lock.get_subclasses_of(c)
                .map(|props| {
                    props
                        .iter()
                        .cloned()
                        .map(|prop| Some(GroundTerm::NamedNode(prop)))
                        .collect::<Vec<_>>()
                })
                .and_then(|vec| if vec.is_empty() { None } else { Some(vec) })
        } else {
            all_classes(&lock)
        }
    }

    fn get_property_bindings(
        &self,
        term: &TermPattern,
    ) -> Option<Vec<Option<GroundTerm>>> {
        let lock = self.entailment.scheme();

        if let TermPattern::NamedNode(p) = term {
            lock.get_subproperties_of(p)
                .map(|props| {
                    props
                        .iter()
                        .cloned()
                        .map(|prop| Some(GroundTerm::NamedNode(prop)))
                        .collect::<Vec<_>>()
                })
                .and_then(|vec| if vec.is_empty() { None } else { Some(vec) })
        } else {
            all_properties(&lock)
        }
    }

    fn try_derive(
        &self,
        triple: &TriplePattern,
        active_graph: &ActiveGraph,
        graph_variable: &Option<Variable>,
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
                println!("RDFS 1");
                // STUB RDFS 1 returns nothing! It should return all the IRIs for which we know a datatype.
                self.builder.create_values(
                    &[s.clone()],
                    &[vec![/* I should hold all the IRIs as GroundTerm::NamedNodes! */]],
                )
            }
            // RDFS 4a // RDFS 4b
            // An rdfs:Resource is any subject or object.
            TriplePattern {
                subject,
                predicate: NamedNodePattern::NamedNode(p),
                object: TermPattern::NamedNode(o),
            } if p.as_str() == rdf!("type") && o.as_str() == rdfs!("Resource") => {
                println!("RDFS 4a, 4b");
                let property =
                    NamedNodePattern::Variable(Variable::new_unchecked("property"));

                let rdfs4a = self.builder.create_pattern(
                    active_graph.clone(),
                    graph_variable.clone(),
                    T!(subject.clone(), property.clone(), blank!()),
                );

                let rdfs4b = self.builder.create_pattern(
                    active_graph.clone(),
                    graph_variable.clone(),
                    T!(blank!(), property.clone(), subject.clone()),
                );

                let mut vars = Vec::new();
                if let TermPattern::Variable(s) = subject {
                    vars.push(s.clone());
                }

                // NOTE Because blank nodes aren't able to be coerced to a schema that makes sense,
                // we need to project them away *before* we make a union or the Optimizer will raise an error.
                rdfs4b.project(vars.as_slice()).and_then(|rdfs4b| {
                    rdfs4a
                        .project(vars.as_slice())?
                        .union(rdfs4b.project(vars.as_slice())?.build()?)
                })
            }
            // RDFS 2 // RDFS 3
            // The domain and range of a function entail an rdf:type.  // STUB
            TriplePattern {
                subject,
                predicate: NamedNodePattern::NamedNode(p),
                object,
            } if p.as_str() == rdf!("type") => {
                println!("RDFS 2, 3");
                let property = Variable::new_unchecked("property");

                let rdfs2 = self.builder.create_bgp(
                    &active_graph,
                    graph_variable.as_ref(),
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
                    &active_graph,
                    graph_variable.as_ref(),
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

                let mut vars = Vec::new();
                if let TermPattern::Variable(s) = subject {
                    vars.push(s.clone());
                }
                if let TermPattern::Variable(o) = object {
                    vars.push(o.clone());
                }

                rdfs3.and_then(|rdfs3| {
                    rdfs2?
                        .project(vars.as_slice())?
                        .union(rdfs3.project(vars.as_slice())?.build()?)
                })
            }
            // RDFS 6
            // Every property is a subproperty of itself.
            TriplePattern {
                subject,
                predicate: NamedNodePattern::NamedNode(p),
                object,
            } if p.as_str() == rdfs!("subPropertyOf") && subject == object => {
                println!("RDFS 6");
                let pattern = self.builder.create_pattern(
                    active_graph.clone(),
                    graph_variable.clone(),
                    T!(
                        subject.clone(),
                        rdf_type!(),
                        TermPattern::NamedNode(NamedNode::new_unchecked(rdf!(
                            "Property"
                        ))),
                    ),
                );
                if let TermPattern::Variable(s) = subject
                    && let rw = self.entailment.scheme()
                    && let Some(bindings) = all_properties(&rw)
                {
                    self.builder
                        .create_values(&[s.clone()], &[bindings])
                        .and_then(|plan| plan.build())
                        .and_then(|plan| pattern.union(plan))
                } else {
                    Ok(pattern)
                }
            }
            // RDFS 13
            // The subclass of a rdfs:Literal is a rdfs:Datatype.
            // This leads to the pattern for RDFS 1
            TriplePattern {
                subject,
                predicate: NamedNodePattern::NamedNode(p),
                object: TermPattern::NamedNode(o),
            } if p.as_str() == rdfs!("subClassOf") && o.as_str() == rdfs!("Literal") => {
                println!("RDFS 13");
                Ok(self.builder.create_pattern(
                    active_graph.clone(),
                    graph_variable.clone(),
                    T!(subject.clone(), rdf_type!(), rdfs_Datatype!()),
                ))
            }
            // RDFS 5
            // A query for something's subproperty should find all subproperties of the subproperty as well.
            TriplePattern {
                subject,
                predicate: NamedNodePattern::NamedNode(p),
                object,
            } if p.as_str() == rdfs!("subPropertyOf")
                && let Some(bindings) =
                    self.get_property_bindings(&TermPattern::NamedNode(p.clone())) =>
            {
                println!("RDFS 5");
                let property = Variable::new_unchecked("property");

                let mut vars = Vec::new();
                if let TermPattern::Variable(s) = subject {
                    vars.push(s.clone());
                }
                if let TermPattern::Variable(o) = object {
                    vars.push(o.clone());
                }

                self.builder
                    .create_values(&[property.clone()], &[bindings])
                    .and_then(|plan| {
                        plan.join(
                            self.builder
                                .create_pattern(
                                    active_graph.clone(),
                                    graph_variable.clone(),
                                    T!(
                                        subject.clone(),
                                        rdfs_subPropertyOf!(),
                                        TermPattern::Variable(property)
                                    ),
                                )
                                .build()?,
                            SparqlJoinType::Inner,
                            None,
                        )?
                        .project(vars.as_slice())
                    })
            }
            // RDFS 8
            // If something is a rdfs:Class then it is a subclass of rdfs:Resource.
            TriplePattern {
                subject,
                predicate: NamedNodePattern::NamedNode(p),
                object: TermPattern::NamedNode(o),
            } if p.as_str() == rdfs!("subClassOf") && o.as_str() == rdfs!("Resource") => {
                println!("RDFS 8");
                Ok(self.builder.create_pattern(
                    active_graph.clone(),
                    graph_variable.clone(),
                    T!(subject.clone(), rdf_type!(), rdfs_Class!()),
                ))
            }
            // RDFS 9
            // A query for something with a type should find all subclasses of the type as well.
            TriplePattern {
                subject,
                predicate: NamedNodePattern::NamedNode(p),
                object,
            } if p.as_str() == rdf!("type")
                && let Some(bindings) = self.get_class_bindings(object) =>
            {
                println!("RDFS 9");
                let class = Variable::new_unchecked("class");

                let mut vars = Vec::new();
                if let TermPattern::Variable(s) = subject {
                    vars.push(s.clone());
                }
                if let TermPattern::Variable(o) = object {
                    vars.push(o.clone());
                }

                self.builder
                    .create_values(&[class.clone()], &[bindings])
                    .and_then(|plan| {
                        plan.join(
                            self.builder
                                .create_pattern(
                                    active_graph.clone(),
                                    graph_variable.clone(),
                                    T!(
                                        subject.clone(),
                                        rdfs_subClassOf!(),
                                        TermPattern::Variable(class)
                                    ),
                                )
                                .build()?,
                            SparqlJoinType::Inner,
                            None,
                        )?
                        .project(vars.as_slice())
                    })
            }
            // RDFS 12
            // A thing with the type rdfs:ContainerMembershipProperty is a subproperty of rdfs:member.
            TriplePattern {
                subject,
                predicate: NamedNodePattern::NamedNode(p),
                object: TermPattern::NamedNode(o),
            } if p.as_str() == rdfs!("subPropertyOf")
                && o.as_str() == rdfs!("member") =>
            {
                println!("RDFS 12");
                Ok(self.builder.create_pattern(
                    active_graph.clone(),
                    graph_variable.clone(),
                    T!(
                        subject.clone(),
                        rdf_type!(),
                        rdfs_ContainerMembershipProperty!()
                    ),
                ))
            }
            // RDFS 10
            // Every class is a subclass of itself.
            TriplePattern {
                subject,
                predicate: NamedNodePattern::NamedNode(p),
                object,
            } if p.as_str() == rdfs!("subClassOf") && subject == object => {
                println!("RDFS 10");
                let pattern = self.builder.create_pattern(
                    active_graph.clone(),
                    graph_variable.clone(),
                    T!(subject.clone(), rdf_type!(), rdfs_Class!(),),
                );
                if let TermPattern::Variable(s) = subject
                    && let rw = self.entailment.scheme()
                    && let Some(bindings) = all_classes(&rw)
                {
                    self.builder
                        .create_values(&[s.clone()], &[bindings])
                        .and_then(|plan| plan.build())
                        .and_then(|plan| pattern.union(plan))
                } else {
                    Ok(pattern)
                }
            }
            // RDFS 11
            // A query for something's subclass should find all subclasses of the subclass as well.
            TriplePattern {
                subject,
                predicate: NamedNodePattern::NamedNode(p),
                object,
            } if p.as_str() == rdfs!("subClassOf")
                && let Some(bindings) = self.get_class_bindings(object) =>
            {
                println!("RDFS 11");
                let class = Variable::new_unchecked("class");

                let mut vars = Vec::new();
                if let TermPattern::Variable(s) = subject {
                    vars.push(s.clone());
                }
                if let TermPattern::Variable(o) = object {
                    vars.push(o.clone());
                }

                self.builder
                    .create_values(&[class.clone()], &[bindings])
                    .and_then(|plan| {
                        plan.join(
                            self.builder
                                .create_pattern(
                                    active_graph.clone(),
                                    graph_variable.clone(),
                                    T!(
                                        subject.clone(),
                                        rdfs_subClassOf!(),
                                        TermPattern::Variable(class)
                                    ),
                                )
                                .build()?,
                            SparqlJoinType::Inner,
                            None,
                        )?
                        .project(vars.as_slice())
                    })
            }
            // RDFS 7
            // A query for a specific predicate should also find subproperties of that predicate.
            TriplePattern {
                subject,
                predicate: NamedNodePattern::NamedNode(p),
                object,
            } if let Some(bindings) =
                self.get_property_bindings(&TermPattern::NamedNode(p.clone())) =>
            {
                println!("RDFS 7");
                let property = Variable::new_unchecked("property");

                let mut vars = Vec::new();
                if let TermPattern::Variable(s) = subject {
                    vars.push(s.clone());
                }
                if let TermPattern::Variable(o) = object {
                    vars.push(o.clone());
                }

                self.builder
                    .create_values(&[property.clone()], &[bindings])
                    .and_then(|plan| {
                        plan.join(
                            self.builder
                                .create_pattern(
                                    active_graph.clone(),
                                    graph_variable.clone(),
                                    T!(
                                        subject.clone(),
                                        NamedNodePattern::Variable(property.clone()),
                                        object.clone()
                                    ),
                                )
                                .build()?,
                            SparqlJoinType::Inner,
                            None,
                        )?
                        .project(vars.as_slice())
                    })
            }
            _ => None?,
        })
    }

    // transform_down not does provide the fine control needed to rewrite correctly, so we do the traversal ourselves.
    fn rewrite(&self, plan: LogicalPlan) -> DFResult<Transformed<LogicalPlan>> {
        if let LogicalPlan::Extension(ref ext) = plan
            && let Some(quad) = ext.node.as_any().downcast_ref::<QuadPatternNode>()
            && let Some(derived) = self.try_derive(
                &quad.quad_pattern().triple_pattern,
                &quad.quad_pattern().active_graph,
                &quad.quad_pattern().graph_variable,
            )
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

impl AnalyzerRule for EntailmentRule {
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
    entailment: RdfsEntailment,
) -> Arc<dyn AnalyzerRule + Send + Sync> {
    Arc::new(EntailmentRule::new(context, entailment))
}

// Since we may lack the relevant RDFS-data in our graph,
// we must rewrite certain terms to be able to query it properly.
#[derive(Debug)]
struct RdfsResolutionRule {
    builder: RdfFusionLogicalPlanBuilderContext,
    entailment: RdfsEntailment,
}

impl<'a> RdfsResolutionRule {
    pub fn new(context: RdfFusionContextView, entailment: RdfsEntailment) -> Self {
        Self {
            builder: RdfFusionLogicalPlanBuilderContext::new(context),
            entailment,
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
