use std::{
    collections::{HashSet, VecDeque},
    sync::RwLockReadGuard,
};

use datafusion::{
    common::tree_node::Transformed, error::DataFusionError, logical_expr::LogicalPlan,
};
use rdf_fusion_common::{
    ActiveGraph, BlankNode, DFResult, NamedNode, NamedNodePattern, QuadPattern,
    TermPattern, TriplePattern, Variable, quads::COL_PREDICATE,
};
use rdf_fusion_logical::{
    RdfFusionLogicalPlanBuilder, RdfFusionLogicalPlanBuilderContext,
    quad_pattern::QuadPatternNode,
};

use crate::reasoning::RdfsEntailmentScheme;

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

pub(crate) fn all_classes(
    rw: &RwLockReadGuard<RdfsEntailmentScheme>,
) -> Option<Vec<NamedNode>> {
    if let vec = rw.iter_classes().cloned().collect::<Vec<_>>()
        && !vec.is_empty()
    {
        Some(vec)
    } else {
        None
    }
}
pub(crate) fn all_properties(
    rw: &RwLockReadGuard<RdfsEntailmentScheme>,
) -> Option<Vec<NamedNode>> {
    if let vec = rw.iter_properties().cloned().collect::<Vec<_>>()
        && !vec.is_empty()
    {
        Some(vec)
    } else {
        None
    }
}
pub(crate) fn all_domains(
    rw: &RwLockReadGuard<RdfsEntailmentScheme>,
) -> Option<Vec<NamedNode>> {
    if let vec = rw.iter_domains().cloned().collect::<Vec<_>>()
        && !vec.is_empty()
    {
        Some(vec)
    } else {
        None
    }
}
pub(crate) fn all_ranges(
    rw: &RwLockReadGuard<RdfsEntailmentScheme>,
) -> Option<Vec<NamedNode>> {
    if let vec = rw.iter_ranges().cloned().collect::<Vec<_>>()
        && !vec.is_empty()
    {
        Some(vec)
    } else {
        None
    }
}

/*
/// [rdf_fusion_logical::RdfFusionLogicalPlanBuilderContext::create_values()] takes a slice of variables and a slice of [Vec]s.
/// Those [Vec]s are *not* columns corresponding to each variable in the first slice. They are rows.
///
/// This function turns a [Vec] of [NamedNode]s into a column of [GroundTerm]s
/// that can then be turned into a slice to bind all the values to a single variable.
pub(crate) fn bindings_to_value_column(
    column: Vec<NamedNode>,
) -> Vec<Vec<Option<GroundTerm>>> {
    column
        .into_iter()
        .map(|node| vec![Some(GroundTerm::NamedNode(node))])
        .collect()
}
*/

pub(crate) fn get_class_bindings(
    rw: &RwLockReadGuard<RdfsEntailmentScheme>,
    term: &TermPattern,
) -> Option<Vec<NamedNode>> {
    if let TermPattern::NamedNode(c) = term {
        rw.get_subclasses_of(c)
            .map(|props| props.iter().cloned().collect::<Vec<_>>())
    } else {
        all_classes(rw)
    }
}

pub(crate) fn get_property_bindings(
    rw: &RwLockReadGuard<RdfsEntailmentScheme>,
    term: &TermPattern,
) -> Option<Vec<NamedNode>> {
    if let TermPattern::NamedNode(p) = term {
        rw.get_subproperties_of(p)
            .map(|props| props.iter().cloned().collect::<Vec<_>>())
    } else {
        all_properties(rw)
    }
}

pub(crate) fn get_domain_bindings(
    rw: &RwLockReadGuard<RdfsEntailmentScheme>,
    term: &TermPattern,
) -> Option<Vec<NamedNode>> {
    if let TermPattern::NamedNode(c) = term {
        rw.get_domains_of(c)
            .map(|props| props.iter().cloned().collect::<Vec<_>>())
    } else {
        all_domains(rw)
    }
}

pub(crate) fn get_range_bindings(
    rw: &RwLockReadGuard<RdfsEntailmentScheme>,
    term: &TermPattern,
) -> Option<Vec<NamedNode>> {
    if let TermPattern::NamedNode(c) = term {
        rw.get_ranges_of(c)
            .map(|props| props.iter().cloned().collect::<Vec<_>>())
    } else {
        all_ranges(rw)
    }
}

fn try_rdfs_1(
    _rw: &RwLockReadGuard<RdfsEntailmentScheme>,
    triple: &TriplePattern,
) -> Vec<TriplePattern> {
    if let TriplePattern {
        subject: _,
        predicate: NamedNodePattern::NamedNode(p),
        object: TermPattern::NamedNode(o),
    } = triple
        && p.as_str() == rdf!("type")
        && o.as_str() == rdfs!("Datatype")
    {
        // println!("RDFS 1");
        vec![/* STUB */]
    } else {
        vec![]
    }
}

/// The domain of a function entails an rdf:type.
fn try_rdfs_2(
    rw: &RwLockReadGuard<RdfsEntailmentScheme>,
    triple: &TriplePattern,
) -> Vec<TriplePattern> {
    if let TriplePattern {
        subject,
        predicate: NamedNodePattern::NamedNode(p),
        object,
    } = triple
        && p.as_str() == rdf!("type")
        && let Some(bindings) = get_domain_bindings(rw, object)
    {
        // println!("RDFS 2");
        bindings
            .into_iter()
            .map(|binding| {
                T!(
                    subject.clone(),
                    NamedNodePattern::NamedNode(binding),
                    blank!()
                )
            })
            .collect()
    } else {
        vec![]
    }
}

/// The range of a function entails an rdf:type.
fn try_rdfs_3(
    rw: &RwLockReadGuard<RdfsEntailmentScheme>,
    triple: &TriplePattern,
) -> Vec<TriplePattern> {
    if let TriplePattern {
        subject,
        predicate: NamedNodePattern::NamedNode(p),
        object,
    } = triple
        && p.as_str() == rdf!("type")
        && let Some(bindings) = get_range_bindings(rw, object)
    {
        // println!("RDFS 3");
        bindings
            .into_iter()
            .map(|binding| {
                T!(
                    blank!(),
                    NamedNodePattern::NamedNode(binding),
                    subject.clone(),
                )
            })
            .collect()
    } else {
        vec![]
    }
}

/// An rdfs:Resource is any subject or object.
fn try_rdfs_4(
    _rw: &RwLockReadGuard<RdfsEntailmentScheme>,
    triple: &TriplePattern,
) -> Vec<TriplePattern> {
    if let TriplePattern {
        subject,
        predicate: NamedNodePattern::NamedNode(p),
        object: TermPattern::NamedNode(o),
    } = triple
        && p.as_str() == rdf!("type")
        && o.as_str() == rdfs!("Resource")
    {
        // println!("RDFS 4");
        let predicate =
            NamedNodePattern::Variable(Variable::new_unchecked(COL_PREDICATE));

        vec![
            T!(subject.clone(), predicate.clone(), blank!()),
            T!(blank!(), predicate.clone(), subject.clone()),
        ]
    } else {
        vec![]
    }
}

/// A query for something's subproperty should find all subproperties of the subproperty as well.
fn try_rdfs_5(
    rw: &RwLockReadGuard<RdfsEntailmentScheme>,
    triple: &TriplePattern,
) -> Vec<TriplePattern> {
    if let TriplePattern {
        subject,
        predicate: NamedNodePattern::NamedNode(p),
        object,
    } = triple
        && p.as_str() == rdfs!("subPropertyOf")
        && let Some(bindings) = get_property_bindings(rw, object)
    {
        // println!("RDFS 5");
        bindings
            .into_iter()
            .map(|binding| {
                T!(
                    subject.clone(),
                    rdfs_subPropertyOf!(),
                    TermPattern::NamedNode(binding)
                )
            })
            .collect()
    } else {
        vec![]
    }
}

/// Every property is a subproperty of itself.
fn try_rdfs_6(
    rw: &RwLockReadGuard<RdfsEntailmentScheme>,
    triple: &TriplePattern,
) -> Vec<TriplePattern> {
    if let TriplePattern {
        subject,
        predicate: NamedNodePattern::NamedNode(p),
        object,
    } = triple
        && p.as_str() == rdfs!("subPropertyOf")
        && subject == object
        && let Some(bindings) = all_properties(rw)
    {
        // println!("RDFS 6");
        bindings
            .into_iter()
            .map(|binding| {
                T!(
                    subject.clone(),
                    rdf_type!(),
                    TermPattern::NamedNode(binding)
                )
            })
            .collect()
    } else {
        vec![]
    }
}

/// A query for a specific predicate should also find subproperties of that predicate.
fn try_rdfs_7(
    rw: &RwLockReadGuard<RdfsEntailmentScheme>,
    triple: &TriplePattern,
) -> Vec<TriplePattern> {
    if let TriplePattern {
        subject,
        predicate: NamedNodePattern::NamedNode(p),
        object,
    } = triple
        && let Some(bindings) =
            get_property_bindings(rw, &TermPattern::NamedNode(p.clone()))
    {
        // println!("RDFS 7");
        bindings
            .into_iter()
            .map(|binding| {
                T!(
                    subject.clone(),
                    NamedNodePattern::NamedNode(binding),
                    object.clone()
                )
            })
            .collect()
    } else {
        vec![]
    }
}

/// If something is a rdfs:Class then it is a subclass of rdfs:Resource.
fn try_rdfs_8(
    _rw: &RwLockReadGuard<RdfsEntailmentScheme>,
    triple: &TriplePattern,
) -> Vec<TriplePattern> {
    if let TriplePattern {
        subject,
        predicate: NamedNodePattern::NamedNode(p),
        object: TermPattern::NamedNode(o),
    } = triple
        && p.as_str() == rdfs!("subClassOf")
        && o.as_str() == rdfs!("Resource")
    {
        // println!("RDFS 8");
        vec![T!(subject.clone(), rdf_type!(), rdfs_Class!())]
    } else {
        vec![]
    }
}

/// A query for something with a type should find all subclasses of the type as well.
fn try_rdfs_9(
    rw: &RwLockReadGuard<RdfsEntailmentScheme>,
    triple: &TriplePattern,
) -> Vec<TriplePattern> {
    if let TriplePattern {
        subject,
        predicate: NamedNodePattern::NamedNode(p),
        object,
    } = triple
        && p.as_str() == rdf!("type")
        && let Some(bindings) = get_class_bindings(rw, object)
    {
        // println!("RDFS 9");
        bindings
            .into_iter()
            .map(|binding| {
                T!(
                    subject.clone(),
                    rdf_type!(),
                    TermPattern::NamedNode(binding),
                )
            })
            .collect()
    } else {
        vec![]
    }
}

/// Every class is a subclass of itself.
fn try_rdfs_10(
    rw: &RwLockReadGuard<RdfsEntailmentScheme>,
    triple: &TriplePattern,
) -> Vec<TriplePattern> {
    if let TriplePattern {
        subject,
        predicate: NamedNodePattern::NamedNode(p),
        object,
    } = triple
        && p.as_str() == rdfs!("subClassOf")
        && subject == object
        && let Some(bindings) = all_classes(rw)
    {
        // println!("RDFS 10");
        bindings
            .into_iter()
            .map(|binding| {
                T!(
                    subject.clone(),
                    rdf_type!(),
                    TermPattern::NamedNode(binding)
                )
            })
            .collect()
    } else {
        vec![]
    }
}

/// A query for something's subclass should find all subclasses of the subclass as well.
fn try_rdfs_11(
    rw: &RwLockReadGuard<RdfsEntailmentScheme>,
    triple: &TriplePattern,
) -> Vec<TriplePattern> {
    if let TriplePattern {
        subject,
        predicate: NamedNodePattern::NamedNode(p),
        object,
    } = triple
        && p.as_str() == rdfs!("subClassOf")
        && let Some(bindings) = get_class_bindings(rw, object)
    {
        // println!("RDFS 11");
        bindings
            .into_iter()
            .map(|binding| {
                T!(
                    subject.clone(),
                    rdfs_subClassOf!(),
                    TermPattern::NamedNode(binding)
                )
            })
            .collect()
    } else {
        vec![]
    }
}

/// A thing with the type rdfs:ContainerMembershipProperty is a subproperty of rdfs:member.
fn try_rdfs_12(
    _rw: &RwLockReadGuard<RdfsEntailmentScheme>,
    triple: &TriplePattern,
) -> Vec<TriplePattern> {
    if let TriplePattern {
        subject,
        predicate: NamedNodePattern::NamedNode(p),
        object: TermPattern::NamedNode(o),
    } = triple
        && p.as_str() == rdfs!("subPropertyOf")
        && o.as_str() == rdfs!("member")
    {
        // println!("RDFS 12");
        vec![T!(
            subject.clone(),
            rdf_type!(),
            rdfs_ContainerMembershipProperty!()
        )]
    } else {
        vec![]
    }
}

/// The subclass of a rdfs:Literal is a rdfs:Datatype.
/// This leads to the pattern for RDFS 1
fn try_rdfs_13(
    _rw: &RwLockReadGuard<RdfsEntailmentScheme>,
    triple: &TriplePattern,
) -> Vec<TriplePattern> {
    if let TriplePattern {
        subject,
        predicate: NamedNodePattern::NamedNode(p),
        object: TermPattern::NamedNode(o),
    } = triple
        && p.as_str() == rdfs!("subClassOf")
        && o.as_str() == rdfs!("Literal")
    {
        // println!("RDFS 13");
        vec![T!(subject.clone(), rdf_type!(), rdfs_Datatype!())]
    } else {
        vec![]
    }
}

/// Given a [Vec] of [TriplePattern]s and an initial [RdfFusionLogicalPlanBuilder], create [LogicalPlan]s for each of them and union all the plans together.
fn union_triples(
    builder: &RdfFusionLogicalPlanBuilderContext,
    triples: Vec<TriplePattern>,
    active_graph: &ActiveGraph,
    graph_variable: &Option<Variable>,
    projection_variables: &[Variable],
) -> DFResult<RdfFusionLogicalPlanBuilder> {
    let mut iter = triples.into_iter();
    let init = iter.next().ok_or_else(|| {
        DataFusionError::Execution("QuadPatternNode has no triple.".to_string())
    })?;
    // NOTE Because blank nodes aren't able to be coerced to a schema that makes sense,
    // we need to project them away *before* we make a union or the Optimizer will raise an error.
    iter.fold(
        Ok(builder.create_pattern(active_graph.clone(), graph_variable.clone(), init)),
        |init, triple| {
            builder
                .create_pattern(active_graph.clone(), graph_variable.clone(), triple)
                .project(projection_variables)?
                .union(init?.project(projection_variables)?.build()?)
        },
    )
}

/// Derive all possible [TriplePattern]s from the given [LogicalPlan], if it is a [QuadPatternNode], and return a union of those patterns as a [LogicalPlan].
pub(crate) fn try_derive(
    rw: &RwLockReadGuard<RdfsEntailmentScheme>,
    builder: &RdfFusionLogicalPlanBuilderContext,
    plan: LogicalPlan,
) -> DFResult<Transformed<LogicalPlan>> {
    if let LogicalPlan::Extension(ref ext) = plan
        && let Some(node) = ext.node.as_any().downcast_ref::<QuadPatternNode>()
        && let QuadPattern {
            active_graph,
            graph_variable,
            triple_pattern,
            blank_node_mode: _,
        } = node.quad_pattern()
    {
        let mut derived = HashSet::<TriplePattern>::new();
        let mut queue = VecDeque::<TriplePattern>::from([triple_pattern.clone()]);
        while let Some(ref triple) = queue.pop_back() {
            try_rdfs_1(rw, triple)
                .into_iter()
                .chain(try_rdfs_2(rw, triple).into_iter())
                .chain(try_rdfs_3(rw, triple).into_iter())
                .chain(try_rdfs_4(rw, triple).into_iter())
                .chain(try_rdfs_5(rw, triple).into_iter())
                .chain(try_rdfs_6(rw, triple).into_iter())
                .chain(try_rdfs_7(rw, triple).into_iter())
                .chain(try_rdfs_8(rw, triple).into_iter())
                .chain(try_rdfs_9(rw, triple).into_iter())
                .chain(try_rdfs_10(rw, triple).into_iter())
                .chain(try_rdfs_11(rw, triple).into_iter())
                .chain(try_rdfs_12(rw, triple).into_iter())
                .chain(try_rdfs_13(rw, triple).into_iter())
                .for_each(|triple| {
                    if derived.insert(triple.clone()) {
                        queue.push_back(triple);
                    }
                });
        }
        let triples = derived.into_iter().collect();

        let mut projection_variables = Vec::new();
        if let TermPattern::Variable(ref s) = triple_pattern.subject {
            projection_variables.push(s.clone());
        }
        if let NamedNodePattern::Variable(ref p) = triple_pattern.predicate {
            projection_variables.push(p.clone());
        }
        if let TermPattern::Variable(ref o) = triple_pattern.object {
            projection_variables.push(o.clone());
        }

        let final_plan = union_triples(
            builder,
            triples,
            active_graph,
            graph_variable,
            projection_variables.as_slice(),
        )?;

        Ok(Transformed::complete(final_plan.build()?))
    } else {
        Ok(Transformed::no(plan))
    }
}
