#[macro_use]
mod config;
mod rdfs;
mod scheme;

pub use crate::reasoning::{
    config::{RdfsConfig, RdfsConfigBuilder},
    rdfs::RdfsEntailment,
    scheme::RdfsEntailmentScheme,
};
