#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GeometriesToGeometry {
    Difference,
    /// Return type specified as Polygon in functions table. MultiPolygon fits better in my opinion.
    Intersection,
    /// Returns all points in the symmetric difference of the given geometries. The inverse of intersection
    SymDifference,
    /// Geometry, Geometry -> MultiPolygon
    Union,
}
