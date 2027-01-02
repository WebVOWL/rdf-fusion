use std::sync::LazyLock;

use crate::reasoning::RdfsEntailmentScheme;

pub(crate) static AXIOMATIC_TRIPLES: LazyLock<RdfsEntailmentScheme> = LazyLock::new(
    || {
        RdfsEntailmentScheme::new(
            // RDFS Axiomatic Triples
            [
                scheme_table_entry!(rdfs!("Container");rdf!("Alt")),
                scheme_table_entry!( rdfs!("Container");rdf!("Bag")),
                scheme_table_entry!(rdfs!("Container");rdf!("Seq")),
                scheme_table_entry!(rdf!("Property"); rdf!("ContainerMembershipProperty")),
                scheme_table_entry!(rdfs!("Class"); rdfs!("Datatype")),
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
                scheme_table_entry!(rdfs!("seeAlso");rdfs!("isDefinedBy")),
            ],
            [
                scheme_table_entry!(rdfs!("Resource");rdf!("type"),rdfs!("member"),rdfs!("seeAlso"),rdfs!("isDefinedBy"),rdfs!("comment"),rdfs!("label"),rdf!("value")),
                scheme_table_entry!(rdf!("Property");rdf!("domain"),rdf!("range"),rdf!("subPropertyOf")),
                scheme_table_entry!(rdfs!("Class"); rdf!("subClassOf")),
                scheme_table_entry!(rdf!("Statement");rdf!("subject"),rdf!("predicate"),rdf!("object")),
                scheme_table_entry!(rdf!("List"); rdf!("first"),rdf!("rest")),
            ],
            [
                scheme_table_entry!(rdfs!("Class");rdf!("type"),rdfs!("domain"),rdfs!("range"),rdfs!("subClassOf")),
                scheme_table_entry!(rdf!("Property");rdfs!("subPropertyOf")),
                scheme_table_entry!(rdfs!("Resource");rdf!("subject"),rdf!("predicate"),rdf!("object"),rdfs!("member"),rdf!("first"),rdfs!("seeAlso"),rdfs!("isDefinedBy"),rdf!("value")),
                scheme_table_entry!(rdf!("List");rdf!("rest")),
                scheme_table_entry!(rdfs!("Literal");rdfs!("comment "),rdfs!("label" )),
            ],
        )
    },
);

// TODO: Expand scheme extraction code to make use of more axioms.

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
