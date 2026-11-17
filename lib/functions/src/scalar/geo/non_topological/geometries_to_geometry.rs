use geo::Geometry;
use geo::algorithm::bool_ops::BooleanOps;
use geo_traits::to_geo::ToGeoGeometry;
use rdf_fusion_common::AResult;
use rdf_fusion_encoding::typed_family::{
    DowncastTypedFamilyArray, GeometryFamilyArray, TypedFamilyArray,
    TypedFamilyEncodingRef,
};

use crate::scalar::{
    extension_helpers::modular::ModularUDFTrait,
    geo::non_topological::{
        get_downcast_to_binary_geo_family_arr, make_binary_geometry_args,
        non_topological::NonTopological, results_to_geo_family_arr,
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
    type Args<'a> = Option<(Geometry, Geometry)>;
    type Return = Option<Geometry>;

    fn get_closure(&self) -> impl Fn(Self::Args<'_>) -> Self::Return + '_ {
        use Geometry::MultiPolygon as MP;
        use Geometry::Polygon as P;
        |args| {
            args.and_then(match self {
                Self::Difference => |gs| {
                    (match gs {
                        (P(a), P(b)) => a.difference(&b),
                        (P(a), MP(b)) | (MP(b), P(a)) => a.difference(&b),
                        (MP(a), MP(b)) => a.difference(&b),
                        _ => None?,
                    })
                    .try_to_geometry()
                },
                Self::Intersection => |gs| {
                    (match gs {
                        (P(a), P(b)) => a.intersection(&b),
                        (P(a), MP(b)) | (MP(b), P(a)) => a.intersection(&b),
                        (MP(a), MP(b)) => a.intersection(&b),
                        _ => None?,
                    })
                    .try_to_geometry()
                },
                Self::SymDifference => |gs| {
                    (match gs {
                        (P(a), P(b)) => a.xor(&b),
                        (P(a), MP(b)) | (MP(b), P(a)) => a.xor(&b),
                        (MP(a), MP(b)) => a.xor(&b),
                        _ => None?,
                    })
                    .try_to_geometry()
                },
                Self::Union => |gs| {
                    (match gs {
                        (P(a), P(b)) => a.union(&b),
                        (P(a), MP(b)) | (MP(b), P(a)) => a.union(&b),
                        (MP(a), MP(b)) => a.union(&b),
                        _ => None?,
                    })
                    .try_to_geometry()
                },
            })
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
        make_binary_geometry_args(downcast_args)
    }

    fn results_to_tf(
        results: Vec<Self::Return>,
        tf_encoding: &TypedFamilyEncodingRef,
    ) -> AResult<TypedFamilyArray> {
        results_to_geo_family_arr(results, tf_encoding)
    }
}
