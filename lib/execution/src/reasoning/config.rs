use rdf_fusion_common::GraphName;

use crate::reasoning::scheme::RdfsEntailmentScheme;

/// A group of graphs which provide and share an entailment scheme among themselves.
///
/// Holds an optional [RdfsEntailmentScheme] to use for reasoning in addition to the information provided by the graphs.
#[derive(Debug, Clone)]
pub struct RdfsSchemeGroup {
    pub(crate) graphs: Vec<GraphName>,
    pub(crate) scheme: Option<RdfsEntailmentScheme>,
}
impl RdfsSchemeGroup {
    pub fn graphs(&self) -> &Vec<GraphName> {
        &self.graphs
    }
    pub fn scheme(&self) -> &Option<RdfsEntailmentScheme> {
        &self.scheme
    }
}

/// A list of [RdfsSchemeGroup]s used to specify which graphs should participate in reasoning together.
#[derive(Debug, Clone)]
pub struct RdfsConfig {
    scheme_groups: Vec<RdfsSchemeGroup>,
}
impl RdfsConfig {
    /// Create a new config from a list of [RdfsSchemeGroup].
    /// Consider using the [RdfsConfigBuilder] instead of this method!
    pub fn new(scheme_groups: Vec<RdfsSchemeGroup>) -> Self {
        Self { scheme_groups }
    }
    /// Returns a reference to the [RdfsSchemeGroup]s currently tracked by this config.
    pub fn scheme_groups(&self) -> &Vec<RdfsSchemeGroup> {
        &self.scheme_groups
    }
    /// Consumes the config and returns the [RdfsSchemeGroup]s currently tracked by it.
    pub fn into_scheme_groups(self) -> Vec<RdfsSchemeGroup> {
        self.scheme_groups
    }
}

/// Builder for [RdfsConfig], which is a list of [RdfsSchemeGroup]s used to specify which graphs should participate in reasoning together.
pub struct RdfsConfigBuilder {
    scheme_groups: Vec<RdfsSchemeGroup>,
}
impl RdfsConfigBuilder {
    /// Register a graph with its own reasoning scheme.
    ///
    /// A ``scheme`` may be provided in addition to the scheme generated from the ``graph``.
    pub fn with_scheme(
        mut self,
        graph: GraphName,
        scheme: Option<RdfsEntailmentScheme>,
    ) -> Self {
        self.scheme_groups.push(RdfsSchemeGroup {
            graphs: vec![graph],
            scheme,
        });
        self
    }

    /// Register a graph with its own reasoning scheme.
    ///
    /// The reasoning scheme is generated from the ``graph``.
    pub fn with_graph(mut self, graph: GraphName) -> Self {
        self.scheme_groups.push(RdfsSchemeGroup {
            graphs: vec![graph],
            scheme: None,
        });
        self
    }

    /// Register graphs that should share a reasoning scheme.
    ///  
    /// A ``scheme`` may be provided in addition to the scheme generated from the ``graphs``.
    pub fn with_scheme_group(
        mut self,
        graphs: Vec<GraphName>,
        scheme: Option<RdfsEntailmentScheme>,
    ) -> Self {
        self.scheme_groups.push(RdfsSchemeGroup { graphs, scheme });
        self
    }

    /// Register graphs that should share a reasoning scheme.
    ///  
    /// The reasoning scheme is generated from the ``graphs``.
    pub fn with_group(mut self, graphs: Vec<GraphName>) -> Self {
        self.scheme_groups.push(RdfsSchemeGroup {
            graphs,
            scheme: None,
        });
        self
    }

    /// Consumes self and returns an [RdfsConfig].
    pub fn build(self) -> RdfsConfig {
        RdfsConfig::new(self.scheme_groups)
    }
}

impl Default for RdfsConfigBuilder {
    fn default() -> Self {
        Self {
            scheme_groups: Default::default(),
        }
    }
}
