use std::sync::RwLockReadGuard;

use rdf_fusion_common::{GroundTerm, NamedNode, TermPattern};

use crate::reasoning::RdfsEntailmentScheme;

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
