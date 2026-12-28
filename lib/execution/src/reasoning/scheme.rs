use crate::{
    RdfFusionContext,
    reasoning::{
        axioms::AXIOMATIC_TRIPLES,
        closure::{close_table, dfs_closure},
        make_extraction_query,
    },
    results::{QuadStream, QuerySolutionStream},
    sparql::QueryEvaluationError,
};
use rdf_fusion_common::{NamedNode, NamedOrBlankNode, Quad, Term};
use std::collections::{HashMap, HashSet};

pub(crate) type RdfsSchemeTable = HashMap<NamedNode, HashSet<NamedNode>>;

#[derive(Clone, Debug)]
pub struct RdfsEntailmentScheme {
    subclasses: RdfsSchemeTable,
    subproperties: RdfsSchemeTable,
    domains: RdfsSchemeTable,
    ranges: RdfsSchemeTable,
}

macro_rules! iter_keys_impl {
    ($name:ident,$table:ident) => {
        pub fn $name(&self) -> impl Iterator<Item = &'_ NamedNode> {
            self.$table.keys()
        }
    };
}

macro_rules! iter_values_impl {
    ($name:ident,$table:ident) => {
        pub fn $name(&self) -> impl Iterator<Item = &'_ NamedNode> {
            let mut values = HashSet::new();
            self.$table.values().for_each(|set| values.extend(set));
            values.into_iter()
        }
    };
}

macro_rules! lookup_impl {
    ($name:ident,$table:ident) => {
        pub fn $name(&self, node: &NamedNode) -> Option<&HashSet<NamedNode>> {
            self.$table.get(node)
        }
    };
}

impl RdfsEntailmentScheme {
    // Each argument is allowed to have its own type as long as all of them can become an RdfsSchemeTable.
    pub fn new<C, P, D, R>(subclasses: C, subproperties: P, domains: D, ranges: R) -> Self
    where
        RdfsSchemeTable: From<C>,
        RdfsSchemeTable: From<P>,
        RdfsSchemeTable: From<D>,
        RdfsSchemeTable: From<R>,
    {
        Self {
            subclasses: RdfsSchemeTable::from(subclasses),
            subproperties: RdfsSchemeTable::from(subproperties),
            domains: RdfsSchemeTable::from(domains),
            ranges: RdfsSchemeTable::from(ranges),
        }
    }

    /// Merge this [RdfsEntailmentScheme] with another scheme, returning the result.
    pub fn merge_with(mut self, other: Self) -> Self {
        merge_table(&mut self.subclasses, other.subclasses);
        merge_table(&mut self.subproperties, other.subproperties);
        merge_table(&mut self.domains, other.domains);
        merge_table(&mut self.ranges, other.ranges);
        self
    }

    /// Ensure that all values in this [RdfsEntailmentScheme] are also keys.
    pub fn closed(mut self) -> Self {
        close_table(&mut self.subclasses);
        close_table(&mut self.subproperties);
        self
    }

    /// Compute the transitive closure for this [RdfsEntailmentScheme].
    pub fn transitive_closure(mut self) -> Self {
        dfs_closure(&mut self.subclasses);
        dfs_closure(&mut self.subproperties);
        self
    }

    iter_keys_impl!(iter_classes, subclasses);
    iter_keys_impl!(iter_properties, subproperties);
    iter_values_impl!(iter_domains, domains);
    iter_values_impl!(iter_ranges, ranges);

    lookup_impl!(get_subclasses_of, subclasses);
    lookup_impl!(get_subproperties_of, subproperties);
    lookup_impl!(get_domains_of, domains);
    lookup_impl!(get_ranges_of, ranges);

    pub fn size(&self) -> usize {
        self.subclasses.len()
            + self.subproperties.len()
            + self.domains.len()
            + self.ranges.len()
    }

    /// Generate a new [RdfsEntailmentScheme] for the given ``context``.
    ///
    /// In most cases you want to supply a context with as few rewriting rules as possible.
    pub async fn from_context(
        context: &RdfFusionContext,
    ) -> Result<Self, QueryEvaluationError> {
        let results = make_extraction_query(context).await?;
        Self::try_from_solution_stream(results).await
    }

    /// Attempt to create a new [RdfsEntailmentScheme] from the [Quad]s in a [QuerySolutionStream].
    pub async fn try_from_solution_stream(
        results: QuerySolutionStream,
    ) -> Result<Self, QueryEvaluationError> {
        let quads = QuadStream::try_new(results)
            .or_else(|err| QueryEvaluationError::internal(err))?
            .try_collect_to_vec()
            .await?;

        let mut scheme = Self::default();

        for quad in quads {
            if let Quad {
                subject: NamedOrBlankNode::NamedNode(s),
                predicate: p,
                object: Term::NamedNode(o),
                graph_name: _,
            } = quad
            {
                match p.as_str() {
                    rdf!("type") => {
                        // Classes and Properties can be declared without having children, so we map them to empty sets to ensure they're present.
                        // As a consequence of this, rdfs:Class and rdfs:Property IRIs get cloned.
                        // REVIEW We could also Arc them, but then we'd have to do that for all types, classes, and properties.
                        if o.as_str() == rdfs!("Class") {
                            scheme.subclasses.entry(s).or_insert_with(|| HashSet::new());
                        } else if o.as_str() == rdf!("Property") {
                            scheme
                                .subproperties
                                .entry(s)
                                .or_insert_with(|| HashSet::new());
                        }
                    }
                    rdfs!("domain") => {
                        // 's' has the domain 'o'
                        scheme
                            .domains
                            .entry(s)
                            .or_insert_with(|| HashSet::new())
                            .insert(o);
                    }
                    rdfs!("range") => {
                        // 's' has the range 'o'
                        scheme
                            .ranges
                            .entry(s)
                            .or_insert_with(|| HashSet::new())
                            .insert(o);
                    }
                    rdfs!("subClassOf") => {
                        // 'o' has the subclass 's'
                        scheme
                            .subclasses
                            .entry(o)
                            .or_insert_with(|| HashSet::new())
                            .insert(s);
                    }
                    rdfs!("subPropertyOf") => {
                        // 'o' has the subproperty 's'
                        scheme
                            .subproperties
                            .entry(o)
                            .or_insert_with(|| HashSet::new())
                            .insert(s);
                    }
                    _ => {}
                }
            }
            // REVIEW We should never reach here unless the source graph does something wierd like explicitly declaring that a literal is an instance of a type.
            // This should probably be handled in some way.
        }
        Ok(scheme)
    }

    pub fn axioms() -> Self {
        AXIOMATIC_TRIPLES.clone()
    }

    pub fn empty() -> Self {
        Self::default()
    }
}

impl Default for RdfsEntailmentScheme {
    /// Returns an empty [RdfsEntailmentScheme].
    fn default() -> Self {
        Self {
            subclasses: Default::default(),
            subproperties: Default::default(),
            domains: Default::default(),
            ranges: Default::default(),
        }
    }
}

fn merge_table(lhs: &mut RdfsSchemeTable, rhs: RdfsSchemeTable) {
    rhs.into_iter().for_each(|(k, v)| {
        if let Some(s) = lhs.get_mut(&k) {
            s.extend(v);
        } else {
            lhs.insert(k, v);
        }
    });
}

/// Convenience macro that generates a pair of values that can be used to form an entry in an [RdfsEntailmentScheme].
/// Usage is as follows:
/// ```
/// scheme_table_entry!("subject"; "object1", "object2")
/// ```
/// maps "subject" to "object1" and "object2". Any nonzero number of objects is permitted.
/// ```
/// scheme_table_entry!("subject", expression)
/// ```
/// maps "subject" to the result of the expression, provided a [HashSet] can be created from it.
/// This is to allow other macros or functions to generate the values.
/// ```
/// scheme_table_entry!("subject")
/// ```
/// maps "subject" to an empty set. Useful for declaring e.g., an rdfs:Class with no subclasses.
///
/// For a more comprehensive example, see the definition for [AXIOMATIC_TRIPLES].
#[macro_export]
macro_rules! scheme_table_entry {
    // A table entry mapping an IRI to one or more other IRIs.
    ($s:expr; $($o:expr),+ $(,)?) => {
        (rdf_fusion_common::NamedNode::new_unchecked($s), std::collections::HashSet::from([$(rdf_fusion_common::NamedNode::new_unchecked($o),)+]))
    };
     // A table entry mapping an IRI to an empty set created from the second argument.
    ($s:expr, $e:expr) => {
        (rdf_fusion_common::NamedNode::new_unchecked($s), std::collections::HashSet::from($e))
    };
    // A table entry mapping an IRI to an empty set, used for defining e.g., classes or properties or with no subclasses or subproperties.
    ($s:expr)=>{
        (rdf_fusion_common::NamedNode::new_unchecked($s), std::collections::HashSet::new())
    };
}
