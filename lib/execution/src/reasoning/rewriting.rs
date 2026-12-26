use std::sync::{Arc, RwLockReadGuard};

use datafusion::{
    common::tree_node::{Transformed, TreeNode, TreeNodeRecursion},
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

fn all_classes(lock: &RwLockReadGuard<RdfsEntailmentScheme>) -> Option<Vec<NamedNode>> {
    if let vec = lock.iter_classes().cloned().collect::<Vec<_>>()
        && !vec.is_empty()
    {
        Some(vec)
    } else {
        None
    }
}
fn all_properties(
    lock: &RwLockReadGuard<RdfsEntailmentScheme>,
) -> Option<Vec<NamedNode>> {
    if let vec = lock.iter_properties().cloned().collect::<Vec<_>>()
        && !vec.is_empty()
    {
        Some(vec)
    } else {
        None
    }
}
fn all_domains(lock: &RwLockReadGuard<RdfsEntailmentScheme>) -> Option<Vec<NamedNode>> {
    if let vec = lock.iter_domains().cloned().collect::<Vec<_>>()
        && !vec.is_empty()
    {
        Some(vec)
    } else {
        None
    }
}
fn all_ranges(lock: &RwLockReadGuard<RdfsEntailmentScheme>) -> Option<Vec<NamedNode>> {
    if let vec = lock.iter_ranges().cloned().collect::<Vec<_>>()
        && !vec.is_empty()
    {
        Some(vec)
    } else {
        None
    }
}

/// [RdfFusionLogicalPlanBuilderContext::create_values()] takes a slice of variables and a slice of [Vec]s.
/// Those [Vec]s are *not* columns corresponding to each variable in the first slice. They are rows.
///
/// This function turns a [Vec] of [NamedNode]s into a column of [GroundTerm]s
/// that can then be turned into a slice to bind all the values to a single variable.
fn bindings_to_value_column(column: Vec<NamedNode>) -> Vec<Vec<Option<GroundTerm>>> {
    column
        .into_iter()
        .map(|node| vec![Some(GroundTerm::NamedNode(node))])
        .collect()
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

    fn get_class_bindings(&self, term: &TermPattern) -> Option<Vec<NamedNode>> {
        let lock = self.entailment.scheme();
        if let TermPattern::NamedNode(c) = term {
            lock.get_subclasses_of(c)
                .map(|props| props.iter().cloned().collect::<Vec<_>>())
        } else {
            all_classes(&lock)
        }
    }

    fn get_property_bindings(&self, term: &TermPattern) -> Option<Vec<NamedNode>> {
        let lock = self.entailment.scheme();

        if let TermPattern::NamedNode(p) = term {
            lock.get_subproperties_of(p)
                .map(|props| props.iter().cloned().collect::<Vec<_>>())
        } else {
            all_properties(&lock)
        }
    }

    fn get_domain_bindings(&self, term: &TermPattern) -> Option<Vec<NamedNode>> {
        let lock = self.entailment.scheme();

        if let TermPattern::NamedNode(c) = term {
            lock.get_domains_of(c)
                .map(|props| props.iter().cloned().collect::<Vec<_>>())
        } else {
            all_domains(&lock)
        }
    }

    fn get_range_bindings(&self, term: &TermPattern) -> Option<Vec<NamedNode>> {
        let lock = self.entailment.scheme();

        if let TermPattern::NamedNode(c) = term {
            lock.get_ranges_of(c)
                .map(|props| props.iter().cloned().collect::<Vec<_>>())
        } else {
            all_ranges(&lock)
        }
    }

    fn try_derive(
        &self,
        triple: &TriplePattern,
        active_graph: &ActiveGraph,
        graph_variable: &Option<Variable>,
    ) -> Vec<(DFResult<RdfFusionLogicalPlanBuilder>, TreeNodeRecursion)> {
        /*
        These are the entailed patterns from https://www.w3.org/TR/rdf11-mt/#patterns-of-rdfs-entailment-informative.
        To rewrite queries for RDFS entailment, we add the results from the patterns that entail these patterns
        iff these patterns don't already produce those results.
        */
        use TreeNodeRecursion as Tnr;
        let mut plans: Vec<(DFResult<RdfFusionLogicalPlanBuilder>, TreeNodeRecursion)> =
            Vec::new();

        // RDFS 1
        if let TriplePattern {
            subject: TermPattern::Variable(s),
            predicate: NamedNodePattern::NamedNode(p),
            object: TermPattern::NamedNode(o),
        } = triple
            && p.as_str() == rdf!("type")
            && o.as_str() == rdfs!("Datatype")
        {
            // println!("RDFS 1");
            // STUB RDFS 1 returns nothing! It should return all the IRIs for which we can infer a datatype.
            plans.push((
                self.builder.create_values(
                    &[s.clone()],
                    &[/* I should hold all the IRIs as GroundTerm::NamedNodes! */],
                ),
                Tnr::Stop,
            ));
        }
        // RDFS 2 // RDFS 3
        // The domain and range of a function entail an rdf:type.
        if let TriplePattern {
            subject,
            predicate: NamedNodePattern::NamedNode(p),
            object,
        } = triple
            && p.as_str() == rdf!("type")
        {
            // println!("RDFS 2, 3");
            let mut vars = Vec::new();
            if let TermPattern::Variable(s) = subject {
                vars.push(s.clone());
            }
            if let TermPattern::Variable(o) = object {
                vars.push(o.clone());
            }

            let property = Variable::new_unchecked("property");

            if let Some(domain_bindings) = self.get_domain_bindings(object) {
                let domain_values = self.builder.create_values(
                    &[property.clone()],
                    bindings_to_value_column(domain_bindings).as_slice(),
                );
                let rdfs2 = domain_values.and_then(|values| {
                    self.builder
                        .create_pattern(
                            active_graph.clone(),
                            graph_variable.clone(),
                            T!(
                                subject.clone(),
                                NamedNodePattern::Variable(property.clone()),
                                blank!()
                            ),
                        )
                        .join(values.build()?, SparqlJoinType::Inner, None)?
                        .project(vars.as_slice())
                });
                plans.push((rdfs2, Tnr::Continue));
            }

            if let Some(range_bindings) = self.get_range_bindings(object) {
                let range_values = self.builder.create_values(
                    &[property.clone()],
                    bindings_to_value_column(range_bindings).as_slice(),
                );
                let rdfs3 = range_values.and_then(|values| {
                    self.builder
                        .create_pattern(
                            active_graph.clone(),
                            graph_variable.clone(),
                            T!(
                                blank!(),
                                NamedNodePattern::Variable(property.clone()),
                                subject.clone()
                            ),
                        )
                        .join(values.build()?, SparqlJoinType::Inner, None)?
                        .project(vars.as_slice())
                });
                plans.push((rdfs3, Tnr::Continue));
            }
        }
        // RDFS 4a // RDFS 4b
        // An rdfs:Resource is any subject or object.
        if let TriplePattern {
            subject,
            predicate: NamedNodePattern::NamedNode(p),
            object: TermPattern::NamedNode(o),
        } = triple
            && p.as_str() == rdf!("type")
            && o.as_str() == rdfs!("Resource")
        {
            // println!("RDFS 4a, 4b");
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
            plans.push((
                rdfs4b.project(vars.as_slice()).and_then(|rdfs4b| {
                    rdfs4a
                        .project(vars.as_slice())?
                        .union(rdfs4b.project(vars.as_slice())?.build()?)
                }),
                Tnr::Continue,
            ));
        }
        // RDFS 5
        // A query for something's subproperty should find all subproperties of the subproperty as well.
        if let TriplePattern {
            subject,
            predicate: NamedNodePattern::NamedNode(p),
            object,
        } = triple
            && p.as_str() == rdfs!("subPropertyOf")
            && let Some(bindings) = self.get_property_bindings(object)
        {
            // println!("RDFS 5");

            let mut vars = Vec::new();
            if let TermPattern::Variable(s) = subject {
                vars.push(s.clone());
            }
            if let TermPattern::Variable(o) = object {
                vars.push(o.clone());
            }

            let property = Variable::new_unchecked("property");

            let values = self.builder.create_values(
                &[property.clone()],
                bindings_to_value_column(bindings).as_slice(),
            );
            let pattern = self.builder.create_pattern(
                active_graph.clone(),
                graph_variable.clone(),
                T!(
                    subject.clone(),
                    rdfs_subPropertyOf!(),
                    TermPattern::Variable(property.clone())
                ),
            );

            plans.push((
                values.and_then(|values| {
                    pattern
                        .join(values.build()?, SparqlJoinType::Inner, None)?
                        .project(vars.as_slice())
                }),
                Tnr::Stop,
            ))
        }
        // RDFS 6
        // Every property is a subproperty of itself.
        if let TriplePattern {
            subject,
            predicate: NamedNodePattern::NamedNode(p),
            object,
        } = triple
            && p.as_str() == rdfs!("subPropertyOf")
            && subject == object
        {
            // println!("RDFS 6");
            let pattern = self.builder.create_pattern(
                active_graph.clone(),
                graph_variable.clone(),
                T!(
                    subject.clone(),
                    rdf_type!(),
                    TermPattern::NamedNode(NamedNode::new_unchecked(rdf!("Property"))),
                ),
            );
            plans.push((
                if let TermPattern::Variable(s) = subject
                    && let rw = self.entailment.scheme()
                    && let Some(bindings) = all_properties(&rw)
                {
                    self.builder
                        .create_values(
                            &[s.clone()],
                            bindings_to_value_column(bindings).as_slice(),
                        )
                        .and_then(|plan| plan.build())
                        .and_then(|plan| pattern.union(plan))
                } else {
                    Ok(pattern)
                },
                Tnr::Continue,
            ))
        }
        // RDFS 7
        // A query for a specific predicate should also find subproperties of that predicate.
        if let TriplePattern {
            subject,
            predicate: NamedNodePattern::NamedNode(p),
            object,
        } = triple
            && let Some(bindings) =
                self.get_property_bindings(&TermPattern::NamedNode(p.clone()))
        {
            // println!("RDFS 7");
            let property = Variable::new_unchecked("property");

            let mut vars = Vec::new();
            if let TermPattern::Variable(s) = subject {
                vars.push(s.clone());
            }
            if let TermPattern::Variable(o) = object {
                vars.push(o.clone());
            }

            plans.push((
                self.builder
                    .create_values(
                        &[property.clone()],
                        bindings_to_value_column(bindings).as_slice(),
                    )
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
                    }),
                Tnr::Continue,
            ));
        }
        // RDFS 8
        // If something is a rdfs:Class then it is a subclass of rdfs:Resource.
        if let TriplePattern {
            subject,
            predicate: NamedNodePattern::NamedNode(p),
            object: TermPattern::NamedNode(o),
        } = triple
            && p.as_str() == rdfs!("subClassOf")
            && o.as_str() == rdfs!("Resource")
        {
            // println!("RDFS 8");
            plans.push((
                Ok(self.builder.create_pattern(
                    active_graph.clone(),
                    graph_variable.clone(),
                    T!(subject.clone(), rdf_type!(), rdfs_Class!()),
                )),
                Tnr::Continue,
            ));
        }
        // RDFS 9
        // A query for something with a type should find all subclasses of the type as well.
        if let TriplePattern {
            subject,
            predicate: NamedNodePattern::NamedNode(p),
            object,
        } = triple
            && p.as_str() == rdf!("type")
            && let Some(bindings) = self.get_class_bindings(object)
        {
            // println!("RDFS 9");
            for binding in bindings {
                plans.push((
                    Ok(self.builder.create_pattern(
                        active_graph.clone(),
                        graph_variable.clone(),
                        T!(
                            subject.clone(),
                            rdf_type!(),
                            TermPattern::NamedNode(binding)
                        ),
                    )),
                    Tnr::Stop,
                ));
            }
        }
        // RDFS 10
        // Every class is a subclass of itself.
        if let TriplePattern {
            subject,
            predicate: NamedNodePattern::NamedNode(p),
            object,
        } = triple
            && p.as_str() == rdfs!("subClassOf")
            && subject == object
        {
            // println!("RDFS 10");
            let pattern = self.builder.create_pattern(
                active_graph.clone(),
                graph_variable.clone(),
                T!(subject.clone(), rdf_type!(), rdfs_Class!(),),
            );
            plans.push((
                if let TermPattern::Variable(s) = subject
                    && let rw = self.entailment.scheme()
                    && let Some(bindings) = all_classes(&rw)
                {
                    self.builder
                        .create_values(
                            &[s.clone()],
                            bindings_to_value_column(bindings).as_slice(),
                        )
                        .and_then(|plan| plan.build())
                        .and_then(|plan| pattern.union(plan))
                } else {
                    Ok(pattern)
                },
                Tnr::Continue,
            ));
        }
        // RDFS 11
        // A query for something's subclass should find all subclasses of the subclass as well.
        if let TriplePattern {
            subject,
            predicate: NamedNodePattern::NamedNode(p),
            object,
        } = triple
            && p.as_str() == rdfs!("subClassOf")
            && let Some(bindings) = self.get_class_bindings(object)
        {
            // println!("RDFS 11");

            let mut vars = Vec::new();
            if let TermPattern::Variable(s) = subject {
                vars.push(s.clone());
            }
            if let TermPattern::Variable(o) = object {
                vars.push(o.clone());
            }

            let class = Variable::new_unchecked("class");

            let values = self.builder.create_values(
                &[class.clone()],
                bindings_to_value_column(bindings).as_slice(),
            );
            let pattern = self.builder.create_pattern(
                active_graph.clone(),
                graph_variable.clone(),
                T!(
                    subject.clone(),
                    rdfs_subClassOf!(),
                    TermPattern::Variable(class.clone())
                ),
            );

            plans.push((
                values.and_then(|values| {
                    pattern
                        .join(values.build()?, SparqlJoinType::Inner, None)?
                        .project(vars.as_slice())
                }),
                Tnr::Stop,
            ))
        }
        // RDFS 12
        // A thing with the type rdfs:ContainerMembershipProperty is a subproperty of rdfs:member.
        if let TriplePattern {
            subject,
            predicate: NamedNodePattern::NamedNode(p),
            object: TermPattern::NamedNode(o),
        } = triple
            && p.as_str() == rdfs!("subPropertyOf")
            && o.as_str() == rdfs!("member")
        {
            // println!("RDFS 12");
            plans.push((
                Ok(self.builder.create_pattern(
                    active_graph.clone(),
                    graph_variable.clone(),
                    T!(
                        subject.clone(),
                        rdf_type!(),
                        rdfs_ContainerMembershipProperty!()
                    ),
                )),
                Tnr::Continue,
            ))
        }
        // RDFS 13
        // The subclass of a rdfs:Literal is a rdfs:Datatype.
        // This leads to the pattern for RDFS 1
        if let TriplePattern {
            subject,
            predicate: NamedNodePattern::NamedNode(p),
            object: TermPattern::NamedNode(o),
        } = triple
            && p.as_str() == rdfs!("subClassOf")
            && o.as_str() == rdfs!("Literal")
        {
            // println!("RDFS 13");
            plans.push((
                Ok(self.builder.create_pattern(
                    active_graph.clone(),
                    graph_variable.clone(),
                    T!(subject.clone(), rdf_type!(), rdfs_Datatype!()),
                )),
                Tnr::Continue,
            ));
        }
        plans
    }

    // transform_down not does provide the fine control needed to rewrite correctly, so we do the traversal ourselves.
    fn rewrite(&self, plan: LogicalPlan) -> DFResult<Transformed<LogicalPlan>> {
        if let LogicalPlan::Extension(ref ext) = plan
            && let Some(quad) = ext.node.as_any().downcast_ref::<QuadPatternNode>()
            && let derived = self.try_derive(
                &quad.quad_pattern().triple_pattern,
                &quad.quad_pattern().active_graph,
                &quad.quad_pattern().graph_variable,
            )
            && !derived.is_empty()
        {
            let mut new_plan = self.builder.create(Arc::new(plan));
            for (derived_plan, tnr) in derived {
                if let TreeNodeRecursion::Continue = tnr {
                    let rewritten_plan = self.rewrite(derived_plan?.build()?)?;
                    new_plan = new_plan.union(rewritten_plan.data)?;
                } else {
                    new_plan = new_plan.union(derived_plan?.build()?)?;
                }
            }

            // Note that we only rewrite the derived plan and not the original to avoid an infinite loop.
            Ok(Transformed::complete(new_plan.distinct()?.build()?))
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
