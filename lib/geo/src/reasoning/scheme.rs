use std::sync::{Arc, LazyLock};

use rdf_fusion_common::{NamedNode, NamedOrBlankNode, Quad, Term};
use rdf_fusion_execution::{
    results::{QuadStream, QuerySolutionStream},
    sparql::QueryEvaluationError,
};
use std::collections::{HashMap, HashSet};

type RdfsSchemeTable = HashMap<NamedNode, HashSet<NamedNode>>;

pub struct RdfsEntailmentScheme {
    types: RdfsSchemeTable,
    subclasses: RdfsSchemeTable,
    subproperties: RdfsSchemeTable,
    domains: RdfsSchemeTable,
    ranges: RdfsSchemeTable,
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
    pub fn new<T, C, P, D, R>(
        types: T,
        subclasses: C,
        subproperties: P,
        domains: D,
        ranges: R,
    ) -> Self
    where
        RdfsSchemeTable: From<T>,
        RdfsSchemeTable: From<C>,
        RdfsSchemeTable: From<P>,
        RdfsSchemeTable: From<D>,
        RdfsSchemeTable: From<R>,
    {
        Self {
            types: RdfsSchemeTable::from(types),
            subclasses: RdfsSchemeTable::from(subclasses),
            subproperties: RdfsSchemeTable::from(subproperties),
            domains: RdfsSchemeTable::from(domains),
            ranges: RdfsSchemeTable::from(ranges),
        }
    }

    /// Merge this [RdfsEntailmentScheme] with another scheme, returning the result.
    pub fn merge_with(mut self, other: Self) -> Self {
        merge_table(&mut self.types, other.types);
        merge_table(&mut self.subclasses, other.subclasses);
        merge_table(&mut self.subproperties, other.subproperties);
        merge_table(&mut self.domains, other.domains);
        merge_table(&mut self.ranges, other.ranges);
        self
    }

    pub fn iter_classes(&self) -> impl Iterator<Item = &'_ NamedNode> {
        self.subclasses.keys()
    }
    pub fn iter_properties(&self) -> impl Iterator<Item = &'_ NamedNode> {
        self.subproperties.keys()
    }
    pub fn iter_types(&self) -> impl Iterator<Item = &'_ NamedNode> {
        self.types.values().map(|set| set.iter()).flatten()
    }
    lookup_impl!(get_types_of, types);
    lookup_impl!(get_subclasses_of, subclasses);
    lookup_impl!(get_subproperties_of, subproperties);
    lookup_impl!(get_domains_of, domains);
    lookup_impl!(get_ranges_of, ranges);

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
                            scheme
                                .subclasses
                                .entry(s.clone())
                                .or_insert_with(|| HashSet::new());
                        } else if o.as_str() == rdfs!("Property") {
                            scheme
                                .subproperties
                                .entry(s.clone())
                                .or_insert_with(|| HashSet::new());
                        }
                        scheme
                            .types
                            .entry(s)
                            .or_insert_with(|| HashSet::new())
                            .insert(o);
                    }
                    rdfs!("domain") => {
                        scheme
                            .domains
                            .entry(s)
                            .or_insert_with(|| HashSet::new())
                            .insert(o);
                    }
                    rdfs!("range") => {
                        scheme
                            .ranges
                            .entry(s)
                            .or_insert_with(|| HashSet::new())
                            .insert(o);
                    }
                    rdfs!("subClassOf") => {
                        scheme
                            .subclasses
                            .entry(s)
                            .or_insert_with(|| HashSet::new())
                            .insert(o);
                    }
                    rdfs!("subPropertyOf") => {
                        scheme
                            .subproperties
                            .entry(s)
                            .or_insert_with(|| HashSet::new())
                            .insert(o);
                    }
                    _ => {}
                }
            }
            // REVIEW We should never reach here unless the source graph does something wierd like explicitly declaring that a literal is an instance of a type.
            // Consider printing a warning if this happens. Or if it should be handled in some way.
        }
        Ok(scheme)
    }

    pub fn axioms() -> Arc<RdfsEntailmentScheme> {
        Arc::clone(&AXIOMATIC_TRIPLES)
    }
}

impl Default for RdfsEntailmentScheme {
    fn default() -> Self {
        Self {
            types: Default::default(),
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

pub(crate) static AXIOMATIC_TRIPLES: LazyLock<Arc<RdfsEntailmentScheme>> = LazyLock::new(
    || {
        Arc::new(RdfsEntailmentScheme::new(
            // RDF Axiomatic Triples
            [
                scheme_table_entry!(rdf!("type"); rdf!("Property")),
                scheme_table_entry!(rdf!("subject"); rdf!("Property")),
                scheme_table_entry!(rdf!("predicate"); rdf!("Property")),
                scheme_table_entry!(rdf!("object"); rdf!("Property")),
                scheme_table_entry!(rdf!("first"); rdf!("Property")),
                scheme_table_entry!(rdf!("rest"); rdf!("Property")),
                scheme_table_entry!(rdf!("value"); rdf!("Property")),
                scheme_table_entry!(rdf!("nil"); rdf!("List")),
            ],
            // RDFS Axiomatic Triples
            [
                scheme_table_entry!(rdf!("Alt"); rdfs!("Container")),
                scheme_table_entry!(rdf!("Bag"); rdfs!("Container")),
                scheme_table_entry!(rdf!("Seq"); rdfs!("Container")),
                scheme_table_entry!(rdfs!("ContainerMembershipProperty"); rdf!("Property")),
                scheme_table_entry!(rdfs!("Datatype"); rdfs!("Class")),
            ],
            [scheme_table_entry!(rdfs!("isDefinedBy"); rdfs!("seeAlso"))],
            [
                scheme_table_entry!(rdf!("type"); rdfs!("Resource")),
                scheme_table_entry!(rdf!("domain"); rdfs!("Property")),
                scheme_table_entry!(rdf!("range"); rdfs!("Property")),
                scheme_table_entry!(rdf!("subPropertyOf"); rdfs!("Property")),
                scheme_table_entry!(rdf!("subClassOf"); rdfs!("Class")),
                scheme_table_entry!(rdf!("subject"); rdf!("Statement")),
                scheme_table_entry!(rdf!("predicate"); rdf!("Statement")),
                scheme_table_entry!(rdf!("object"); rdf!("Statement")),
                scheme_table_entry!(rdfs!("member"); rdfs!("Resource")),
                scheme_table_entry!(rdf!("first"); rdf!("List")),
                scheme_table_entry!(rdf!("rest"); rdf!("List")),
                scheme_table_entry!(rdfs!("seeAlso"); rdfs!("Resource")),
                scheme_table_entry!(rdfs!("isDefinedBy"); rdfs!("Resource") ),
                scheme_table_entry!(rdfs!("comment "); rdfs!("Resource") ),
                scheme_table_entry!(rdfs!("label" ); rdfs!("Resource")),
                scheme_table_entry!(rdf!("value"); rdfs!("Resource")),
            ],
            [
                scheme_table_entry!(rdf!("type"); rdfs!("Class")),
                scheme_table_entry!(rdfs!("domain"); rdfs!("Class")),
                scheme_table_entry!(rdfs!("range"); rdfs!("Class")),
                scheme_table_entry!(rdfs!("subPropertyOf"); rdfs!("Property")),
                scheme_table_entry!(rdfs!("subClassOf"); rdfs!("Class")),
                scheme_table_entry!(rdf!("subject"); rdfs!("Resource")),
                scheme_table_entry!(rdf!("predicate"); rdfs!("Resource")),
                scheme_table_entry!(rdf!("object"); rdfs!("Resource")),
                scheme_table_entry!(rdfs!("member"); rdfs!("Resource")),
                scheme_table_entry!(rdf!("first"); rdfs!("Resource")),
                scheme_table_entry!(rdf!("rest"); rdf!("List")),
                scheme_table_entry!(rdfs!("seeAlso"); rdfs!("Resource")),
                scheme_table_entry!(rdfs!("isDefinedBy"); rdfs!("Resource") ),
                scheme_table_entry!(rdfs!("comment "); rdfs!("Literal") ),
                scheme_table_entry!(rdfs!("label" ); rdfs!("Literal")),
                scheme_table_entry!(rdf!("value"); rdfs!("Resource")),
            ],
        ))
    },
);

// TODO: Expand scheme extraction code to make use of more axioms. Maybe we can get away with not explicitly tracking types?

/* RDF Axiomatic Triples
rdf:type rdf:type rdf:Property .
rdf:subject rdf:type rdf:Property .
rdf:predicate rdf:type rdf:Property .
rdf:object rdf:type rdf:Property .
rdf:first rdf:type rdf:Property .
rdf:rest rdf:type rdf:Property .
rdf:value rdf:type rdf:Property .
rdf:nil rdf:type rdf:List .
rdf:_1 rdf:type rdf:Property .
rdf:_2 rdf:type rdf:Property .
*/

/* RDFS Axiomatic Triples
rdf:type rdfs:domain rdfs:Resource .
rdfs:domain rdfs:domain rdf:Property .
rdfs:range rdfs:domain rdf:Property .
rdfs:subPropertyOf rdfs:domain rdf:Property .
rdfs:subClassOf rdfs:domain rdfs:Class .
rdf:subject rdfs:domain rdf:Statement .
rdf:predicate rdfs:domain rdf:Statement .
rdf:object rdfs:domain rdf:Statement .
rdfs:member rdfs:domain rdfs:Resource .
rdf:first rdfs:domain rdf:List .
rdf:rest rdfs:domain rdf:List .
rdfs:seeAlso rdfs:domain rdfs:Resource .
rdfs:isDefinedBy rdfs:domain rdfs:Resource .
rdfs:comment rdfs:domain rdfs:Resource .
rdfs:label rdfs:domain rdfs:Resource .
rdf:value rdfs:domain rdfs:Resource .

rdf:type rdfs:range rdfs:Class .
rdfs:domain rdfs:range rdfs:Class .
rdfs:range rdfs:range rdfs:Class .
rdfs:subPropertyOf rdfs:range rdf:Property .
rdfs:subClassOf rdfs:range rdfs:Class .
rdf:subject rdfs:range rdfs:Resource .
rdf:predicate rdfs:range rdfs:Resource .
rdf:object rdfs:range rdfs:Resource .
rdfs:member rdfs:range rdfs:Resource .
rdf:first rdfs:range rdfs:Resource .
rdf:rest rdfs:range rdf:List .
rdfs:seeAlso rdfs:range rdfs:Resource .
rdfs:isDefinedBy rdfs:range rdfs:Resource .
rdfs:comment rdfs:range rdfs:Literal .
rdfs:label rdfs:range rdfs:Literal .
rdf:value rdfs:range rdfs:Resource .

rdf:Alt rdfs:subClassOf rdfs:Container .
rdf:Bag rdfs:subClassOf rdfs:Container .
rdf:Seq rdfs:subClassOf rdfs:Container .
rdfs:ContainerMembershipProperty rdfs:subClassOf rdf:Property .

rdfs:isDefinedBy rdfs:subPropertyOf rdfs:seeAlso .

rdfs:Datatype rdfs:subClassOf rdfs:Class .

rdf:_1 rdf:type rdfs:ContainerMembershipProperty .
rdf:_1 rdfs:domain rdfs:Resource .
rdf:_1 rdfs:range rdfs:Resource .
rdf:_2 rdf:type rdfs:ContainerMembershipProperty .
rdf:_2 rdfs:domain rdfs:Resource .
rdf:_2 rdfs:range rdfs:Resource .
*/
