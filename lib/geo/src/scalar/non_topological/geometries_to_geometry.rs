use geo::Geometry;
use geo::algorithm::bool_ops::BooleanOps;
use geo_traits::to_geo::ToGeoGeometry;
use rdf_fusion_common::{AResult, DFResult};
use rdf_fusion_encoding::typed_family::{
    DowncastTypedFamilyArray, TypedFamilyArray, TypedFamilyEncodingRef,
};

use std::fmt::{Debug, Display, Formatter};

use crate::{
    encoding::GeometryFamilyArray,
    scalar::{modular::ModularUDFImpl, non_topological::NonTopological},
    util::modular_helpers::{
        get_downcast_to_binary_geo_family_arr, make_binary_wm_geometry_args_with_crs,
        wm_results_to_geo_family_arr,
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum GeometriesToGeometry {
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

impl ModularUDFImpl for GeometriesToGeometry {
    const ARITY: usize = 2;
    type DowncastArgs = (GeometryFamilyArray, GeometryFamilyArray);
    type Args<'a> = Option<DFResult<(Geometry, Geometry, &'a str)>>;
    type Return<'b> = Option<DFResult<(Geometry, &'b str)>>;

    fn get_closure<'c>(&self) -> impl Fn(Self::Args<'c>) -> Self::Return<'c> {
        use Geometry::MultiPolygon as MP;
        use Geometry::Polygon as P;
        |args| match args {
            Some(Ok((x, y, crs))) => match self {
                // Unlike the other operations, the difference is not commutative.
                Self::Difference => (match (x, y) {
                    (P(a), P(b)) => a.difference(&b),
                    (P(a), MP(b)) => a.difference(&b),
                    (MP(a), P(b)) => a.difference(&b),
                    (MP(a), MP(b)) => a.difference(&b),
                    _ => None?,
                })
                .try_to_geometry()
                .map(|g| Ok((g, crs))),

                Self::Intersection => (match (x, y) {
                    (P(a), P(b)) => a.intersection(&b),
                    (P(a), MP(b)) | (MP(b), P(a)) => a.intersection(&b),
                    (MP(a), MP(b)) => a.intersection(&b),
                    _ => None?,
                })
                .try_to_geometry()
                .map(|g| Ok((g, crs))),

                Self::SymDifference => (match (x, y) {
                    (P(a), P(b)) => a.xor(&b),
                    (P(a), MP(b)) | (MP(b), P(a)) => a.xor(&b),
                    (MP(a), MP(b)) => a.xor(&b),
                    _ => None?,
                })
                .try_to_geometry()
                .map(|g| Ok((g, crs))),

                Self::Union => (match (x, y) {
                    (P(a), P(b)) => a.union(&b),
                    (P(a), MP(b)) | (MP(b), P(a)) => a.union(&b),
                    (MP(a), MP(b)) => a.union(&b),
                    _ => None?,
                })
                .try_to_geometry()
                .map(|g| Ok((g, crs))),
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

    fn results_to_tf<'d>(
        results: impl Iterator<Item = Self::Return<'d>>,
        tf_encoding: &TypedFamilyEncodingRef,
    ) -> AResult<TypedFamilyArray> {
        wm_results_to_geo_family_arr(results, tf_encoding)
    }
}
