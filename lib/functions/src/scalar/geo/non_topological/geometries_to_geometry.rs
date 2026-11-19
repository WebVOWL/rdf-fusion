use geo::Geometry;
use geo::algorithm::bool_ops::BooleanOps;
use geo_traits::to_geo::ToGeoGeometry;
use rdf_fusion_common::{AResult, DFResult};
use rdf_fusion_encoding::typed_family::{
    DowncastTypedFamilyArray, GeometryFamilyArray, TypedFamilyArray,
    TypedFamilyEncodingRef,
};

use crate::scalar::{
    extension_helpers::modular::ModularUDFTrait,
    geo::{
        non_topological::{
            get_downcast_to_binary_geo_family_arr, make_binary_wm_geometry_args_with_crs,
            non_topological::NonTopological, transposed_results_to_geo_family_arr,
        },
        projections::from_wm,
    },
};
use std::fmt::{Debug, Display, Formatter};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GeometriesToGeometry {
    Difference,
    /// Return type specified as Polygon in functions table. MultiPolygon fits better in my opinion.
    Intersection,
    /// Returns all points in the symmetric difference of the given geometries. The inverse of intersection
    SymDifference,
    Union,
}

impl Display for GeometriesToGeometry {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(&NonTopological::GeometriesToGeometry(*self).to_string())
    }
}

impl ModularUDFTrait for GeometriesToGeometry {
    const ARITY: usize = 2;
    type DowncastArgs = (GeometryFamilyArray, GeometryFamilyArray);
    type Args<'a> = Option<DFResult<(Geometry, Geometry, &'a str)>>;
    type Return = Option<DFResult<Geometry>>;

    fn get_closure(&self) -> impl Fn(Self::Args<'_>) -> Self::Return + '_ {
        use Geometry::MultiPolygon as MP;
        use Geometry::Polygon as P;
        |args| match args {
            Some(Ok((x, y, crs))) => match self {
                Self::Difference => (match (x, y) {
                    (P(a), P(b)) => a.difference(&b),
                    (P(a), MP(b)) | (MP(b), P(a)) => a.difference(&b),
                    (MP(a), MP(b)) => a.difference(&b),
                    _ => None?,
                })
                .try_to_geometry()
                .map(|g| from_wm(g, crs)),

                Self::Intersection => (match (x, y) {
                    (P(a), P(b)) => a.intersection(&b),
                    (P(a), MP(b)) | (MP(b), P(a)) => a.intersection(&b),
                    (MP(a), MP(b)) => a.intersection(&b),
                    _ => None?,
                })
                .try_to_geometry()
                .map(|g| from_wm(g, crs)),

                Self::SymDifference => (match (x, y) {
                    (P(a), P(b)) => a.xor(&b),
                    (P(a), MP(b)) | (MP(b), P(a)) => a.xor(&b),
                    (MP(a), MP(b)) => a.xor(&b),
                    _ => None?,
                })
                .try_to_geometry()
                .map(|g| from_wm(g, crs)),

                Self::Union => (match (x, y) {
                    (P(a), P(b)) => a.union(&b),
                    (P(a), MP(b)) | (MP(b), P(a)) => a.union(&b),
                    (MP(a), MP(b)) => a.union(&b),
                    _ => None?,
                })
                .try_to_geometry()
                .map(|g| from_wm(g, crs)),
            },
            _ => None,
        }
    }

    fn get_downcast_args(
        downcasts: Vec<DowncastTypedFamilyArray>,
    ) -> Option<Self::DowncastArgs> {
        get_downcast_to_binary_geo_family_arr(downcasts)
    }

    fn make_args(
        downcast_args: &Self::DowncastArgs,
    ) -> impl Iterator<Item = Self::Args<'_>> {
        make_binary_wm_geometry_args_with_crs(downcast_args)
    }

    fn results_to_tf(
        results: impl Iterator<Item = Self::Return>,
        tf_encoding: &TypedFamilyEncodingRef,
    ) -> AResult<TypedFamilyArray> {
        transposed_results_to_geo_family_arr(results, tf_encoding)
    }
}
