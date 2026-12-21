use std::sync::{Arc, LazyLock};

use crate::reasoning::RdfsEntailmentScheme;

pub(crate) static AXIOMATIC_TRIPLES: LazyLock<Arc<RdfsEntailmentScheme>> = LazyLock::new(
    || {
        Arc::new(RdfsEntailmentScheme::new(
            // RDFS Axiomatic Triples
            [
                scheme_table_entry!(rdf!("Alt"); rdfs!("Container")),
                scheme_table_entry!(rdf!("Bag"); rdfs!("Container")),
                scheme_table_entry!(rdf!("Seq"); rdfs!("Container")),
                scheme_table_entry!(rdfs!("ContainerMembershipProperty"); rdf!("Property")),
                scheme_table_entry!(rdfs!("Datatype"); rdfs!("Class")),
            ],
            [
                // RDF Axiomatic Triples
                scheme_table_entry!(rdf!("type")),
                scheme_table_entry!(rdf!("subject")),
                scheme_table_entry!(rdf!("predicate")),
                scheme_table_entry!(rdf!("object")),
                scheme_table_entry!(rdf!("first")),
                scheme_table_entry!(rdf!("rest")),
                scheme_table_entry!(rdf!("value")),
                scheme_table_entry!(rdf!("type")),
                // RDFS Axiomatic Triples
                scheme_table_entry!(rdfs!("isDefinedBy"); rdfs!("seeAlso")),
            ],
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
rdf:nil rdf:type rdf:List .     // TODO Not yet covered!
rdf:_1 rdf:type rdf:Property .  //
rdf:_2 rdf:type rdf:Property .  //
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
