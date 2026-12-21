/// Adds the prefix `http://www.w3.org/1999/02/22-rdf-syntax-ns#` to an expression.
macro_rules! rdf {
    ($e:expr) => {
        concat!("http://www.w3.org/1999/02/22-rdf-syntax-ns#", $e)
    };
}

/// Adds the prefix `http://www.w3.org/2000/01/rdf-schema#` to an expression.
macro_rules! rdfs {
    ($e:expr) => {
        concat!("http://www.w3.org/2000/01/rdf-schema#", $e)
    };
}

#[macro_use]
mod scheme;
#[macro_use]
mod config;
mod axioms;
mod closure;
mod rdfs;
mod rewriting;

pub use crate::{
    reasoning::{
        config::{RdfsConfig, RdfsConfigBuilder},
        rdfs::RdfsEntailment,
        scheme::RdfsEntailmentScheme,
    },
    scheme_table_entry,
};
