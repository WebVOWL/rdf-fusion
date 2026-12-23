use std::collections::{HashSet, VecDeque};

use rdf_fusion_common::NamedNode;

use crate::reasoning::scheme::RdfsSchemeTable;

/// Ensure that all values in the given ``table`` are also keys.
fn close_table(table: &mut RdfsSchemeTable) {
pub(crate) fn close_table(table: &mut RdfsSchemeTable) {
    let missing = table
        .values()
        .map(|set| set.iter())
        .flatten()
        .filter(|node| !table.contains_key(node))
        .cloned()
        .collect::<Vec<_>>();

    for node in missing {
        table.insert(node, HashSet::new());
    }
}

/// Compute the transitive closure for the ``table`` via DFS.
fn dfs_closure(table: &mut RdfsSchemeTable) {
pub(crate) fn dfs_closure(table: &mut RdfsSchemeTable) {
    let keys = table.keys().cloned().collect::<Vec<_>>();
    for key in keys {
        let mut visited: HashSet<NamedNode> = HashSet::new();
        let mut queue: VecDeque<&NamedNode> = VecDeque::from([&key]);
        while let Some(current) = queue.pop_back() {
            if let Some(nodes) = table.get(current) {
                for node in nodes.iter() {
                    if visited.insert(node.clone()) {
                        queue.push_back(node);
                    }
                }
            }
        }
        table.entry(key).and_modify(|set| {
            *set = visited;
        });
    }
}

