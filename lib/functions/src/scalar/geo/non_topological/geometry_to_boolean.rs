use std::fmt::{Display, Formatter};

use geo::HasDimensions;
use geo_traits::to_geo::ToGeoGeometry;
use geo_traits::{Dimensions, GeometryTrait};
use geoarrow::array::Geometry as ArrowGeometry;
use rdf_fusion_common::{AResult, DFResult};
use rdf_fusion_encoding::typed_family::{BooleanFamilyArray, GeometryFamilyArray};
use rdf_fusion_encoding::typed_family::{TypedFamilyArray, TypedFamilyEncodingRef};

use crate::scalar::extension_helpers::modular::ModularUDFTrait;
use crate::scalar::geo::non_topological::{
    get_downcast_to_geo_family_arr, make_unary_arrow_geometry_args_with_crs,
};
use crate::scalar::geo::non_topological::{
    has_interiors, non_topological::NonTopological, self_intersects,
};
use crate::scalar::geo::projections::to_wm;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]

pub enum GeometryToBoolean {
    Is3D,
    /// Returns true iff there are no coordinates in the given geometry
    IsEmpty,
    /// Returns true iff there is a measure-value in coordinate tuples. Shown as 'M' in [Dimensions]
    IsMeasured,
    /// Returns true iff the given geometry is [simple](https://en.wikipedia.org/wiki/Simple_polygon) i.e. does not intersect with itself and has no holes
    IsSimple,
}

impl Display for GeometryToBoolean {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(&NonTopological::GeometryToBoolean(*self).to_string())
    }
}

impl ModularUDFTrait for GeometryToBoolean {
    const ARITY: usize = 1;
    type DowncastArgs = GeometryFamilyArray;
    type Args<'a> = Option<(ArrowGeometry<'a>, &'a str)>;
    type Return = Option<DFResult<bool>>;

    fn get_closure(&self) -> impl Fn(Self::Args<'_>) -> Self::Return + '_ {
        |args| {
            args.and_then(match self {
                Self::Is3D => |(g, _crs): (ArrowGeometry<'_>, &str)| {
                    Some(Ok(match g.dim() {
                        Dimensions::Xy | Dimensions::Xym => false,
                        Dimensions::Xyz | Dimensions::Xyzm => true,
                        Dimensions::Unknown(n) => n > 2,
                    }))
                },
                Self::IsEmpty => |(g, _crs): (ArrowGeometry<'_>, &str)| {
                    Some(Ok(g.try_to_geometry().is_none_or(|g| g.is_empty()))) // try_to_geometry returns None for empty geometries!
                },
                Self::IsMeasured => |(g, _crs): (ArrowGeometry<'_>, &str)| {
                    Some(Ok(matches!(g.dim(), Dimensions::Xym | Dimensions::Xyzm)))
                },
                Self::IsSimple => |(g, crs): (ArrowGeometry<'_>, &str)| {
                    g.try_to_geometry().map(|g| {
                        to_wm(g, crs).map(|g| !has_interiors(&g) && !self_intersects(&g))
                    })
                },
            })
        }
    }

    fn results_to_tf(
        results: Vec<Self::Return>,
        tf_encoding: &TypedFamilyEncodingRef,
    ) -> AResult<TypedFamilyArray> {
        tf_encoding.create_array_from_family(BooleanFamilyArray::new(
            results
                .into_iter()
                .map(|opt_res| opt_res.transpose())
                .collect::<DFResult<_>>()?,
        ))
    }

    fn get_downcast_args(
        downcasts: Vec<rdf_fusion_encoding::typed_family::DowncastTypedFamilyArray>,
    ) -> Option<Self::DowncastArgs> {
        get_downcast_to_geo_family_arr(downcasts)
    }

    fn make_args(
        downcast_args: &Self::DowncastArgs,
    ) -> impl Iterator<Item = Self::Args<'_>> {
        make_unary_arrow_geometry_args_with_crs(downcast_args)
    }
}
