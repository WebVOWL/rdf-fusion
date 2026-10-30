#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GeometryToIri {
    /// Returns the IRI corresponding to the SRS of the given geometry
    GetSRID,
    /// Could work with plain term *and* typed value encoding
    GeometryType,
}
