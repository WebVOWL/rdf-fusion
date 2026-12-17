use geo::{Extremes, Geometry};
use geo_traits::to_geo::ToGeoGeometry;
use geo_traits::{
    Dimensions, GeometryCollectionTrait, GeometryTrait, GeometryType,
    MultiLineStringTrait, MultiPointTrait, MultiPolygonTrait,
};
use geoarrow::array::{GeoArrowArrayAccessor, Geometry as ArrowGeometry};
use itertools::izip;
use rdf_fusion_common::{AResult, DFResult};
use rdf_fusion_encoding::typed_family::{
    DowncastTypedFamilyArray, FamilyArray, IriFamilyArray, NumericFamilyArray,
    TypedFamily, TypedFamilyArray, TypedFamilyEncodingRef,
};
use std::fmt::{Debug, Display, Formatter};
use std::sync::Arc;

use crate::encoding::{GeometryFamily, GeometryFamilyArray};
use crate::scalar::modular::ModularUDFImpl;
use crate::scalar::non_topological::NonTopological;
use crate::util::functions::{area, dimensions, get_raw, length, perimeter};
use crate::util::modular_helpers::{
    get_downcast_to_geo_family_arr, make_unary_arrow_geometry_args,
    make_unary_geometry_model_args, transpose_results,
};
use crate::util::projections::{Model, project_to_common};
use crate::util::uom::{meters_to_uom, square_meters_to_uom};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[expect(
    clippy::enum_variant_names,
    reason = "enum is named after function input/output, where each variant is the type of output"
)]
pub(crate) enum GeometryToFloat {
    MetricArea,
    MetricLength,
    MetricPerimeter,
}

impl Display for GeometryToFloat {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(&NonTopological::GeometryToFloat(*self).to_string())
    }
}

impl ModularUDFImpl for GeometryToFloat {
    const ARITY: usize = 1;
    type DowncastArgs = GeometryFamilyArray;
    type Args<'a> = Option<DFResult<(Geometry, Model)>>;
    type Return<'b> = Option<DFResult<f64>>;

    fn get_closure<'c>(&self) -> impl Fn(Self::Args<'c>) -> Self::Return<'c> {
        |args| {
            args.map(|res| {
                res.map(|(g, m)| match self {
                    Self::MetricArea => area(&g, m),
                    Self::MetricLength => match g {
                        Geometry::Line(g) => length(&g, m),
                        Geometry::LineString(g) => length(&g, m),
                        Geometry::MultiLineString(g) => length(&g, m),
                        _ => 0.0,
                    },
                    Self::MetricPerimeter => perimeter(&g, m),
                })
            })
        }
    }

    fn get_downcast_args(
        downcasts: Vec<DowncastTypedFamilyArray>,
    ) -> Option<Self::DowncastArgs> {
        get_downcast_to_geo_family_arr(downcasts)
    }

    fn make_args(
        downcast_args: &Self::DowncastArgs,
    ) -> impl Iterator<Item = Self::Args<'_>> {
        make_unary_geometry_model_args(downcast_args)
    }

    fn results_to_tf<'d>(
        results: impl Iterator<Item = Self::Return<'d>>,
        tf_encoding: &TypedFamilyEncodingRef,
    ) -> AResult<TypedFamilyArray> {
        tf_encoding.create_array_from_family(NumericFamilyArray::new_doubles(
            transpose_results(results)?,
        ))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum GeometryToInt {
    /// Number of values in each coordinate tuple.
    CoordinateDimension,
    /// Topological dimension: Is the given geometry a point (0), line (1), or area (2)?
    Dimension,
    /// Returns the number of geometries. GeometryCollections and multi-geometries may result in values greater than 1.
    NumGeometries,
    /// Number of axes excluding Measure.
    SpatialDimension,
}

impl Display for GeometryToInt {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(&NonTopological::GeometryToInt(*self).to_string())
    }
}

impl ModularUDFImpl for GeometryToInt {
    const ARITY: usize = 1;
    type DowncastArgs = GeometryFamilyArray;
    type Args<'a> = Option<ArrowGeometry<'a>>;
    type Return<'b> = Option<i64>;

    fn get_closure<'c>(&self) -> impl Fn(Self::Args<'c>) -> Self::Return<'c> {
        |args| {
            args.and_then(match self {
                Self::CoordinateDimension => {
                    |g: ArrowGeometry| Some(g.dim().size() as i64)
                }
                // These read the geometry without converting it to a geo Geometry, which has no
                // empty points.
                Self::Dimension => |g: ArrowGeometry| dimensions(&g),
                Self::NumGeometries => |g: ArrowGeometry| {
                    Some(match g.as_type() {
                        GeometryType::MultiPoint(g) => g.num_points(),
                        GeometryType::MultiLineString(g) => g.num_line_strings(),
                        GeometryType::MultiPolygon(g) => g.num_polygons(),
                        GeometryType::GeometryCollection(g) => g.num_geometries(),
                        _ => 1,
                    } as i64)
                },
                Self::SpatialDimension => |g: ArrowGeometry| {
                    Some(match g.dim() {
                        Dimensions::Xym => 2,
                        Dimensions::Xyzm => 3,
                        d => d.size() as i64,
                    })
                },
            })
        }
    }

    fn get_downcast_args(
        downcasts: Vec<DowncastTypedFamilyArray>,
    ) -> Option<Self::DowncastArgs> {
        get_downcast_to_geo_family_arr(downcasts)
    }

    fn make_args(
        downcast_args: &Self::DowncastArgs,
    ) -> impl Iterator<Item = Self::Args<'_>> {
        make_unary_arrow_geometry_args(downcast_args)
    }

    fn results_to_tf<'d>(
        results: impl Iterator<Item = Self::Return<'d>>,
        tf_encoding: &TypedFamilyEncodingRef,
    ) -> AResult<TypedFamilyArray> {
        tf_encoding
            .create_array_from_family(NumericFamilyArray::new_integers(results.collect()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum GeometryAndUnitToFloat {
    /// Same as MetricArea but unit of measurement is dictated by argument.
    Area,
    /// Same as MetricLength but unit of measurement is dictated by argument.
    Length,
    /// Same as MetricPerimeter but unit of measurement is dictated by argument.
    Perimeter,
}

impl Display for GeometryAndUnitToFloat {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(&NonTopological::GeometryAndUnitToFloat(*self).to_string())
    }
}

impl ModularUDFImpl for GeometryAndUnitToFloat {
    const ARITY: usize = 2;
    type DowncastArgs = (GeometryFamilyArray, IriFamilyArray);
    type Args<'a> = Option<DFResult<(Geometry, &'a str, Model)>>;
    type Return<'b> = Option<DFResult<f64>>;

    fn get_closure<'c>(&self) -> impl Fn(Self::Args<'c>) -> Self::Return<'c> {
        |args| {
            args.map(|res| {
                res.and_then(|(g, uom, m)| match self {
                    Self::Area => square_meters_to_uom(area(&g, m), uom),
                    Self::Length => meters_to_uom(
                        match g {
                            Geometry::Line(g) => length(&g, m),
                            Geometry::LineString(g) => length(&g, m),
                            Geometry::MultiLineString(g) => length(&g, m),
                            _ => 0.0,
                        },
                        uom,
                    ),
                    Self::Perimeter => meters_to_uom(perimeter(&g, m), uom),
                })
            })
        }
    }

    fn get_downcast_args(
        downcasts: Vec<DowncastTypedFamilyArray>,
    ) -> Option<Self::DowncastArgs> {
        match (&downcasts[0], &downcasts[1]) {
            (
                DowncastTypedFamilyArray::Extension(GeometryFamily::FAMILY_ID, geo_array),
                DowncastTypedFamilyArray::Iri(uom_array),
            ) => Some((
                GeometryFamilyArray::from_array_unchecked(Arc::clone(geo_array)),
                uom_array.clone(),
            )),
            _ => None,
        }
    }

    fn make_args(
        downcast_args: &Self::DowncastArgs,
    ) -> impl Iterator<Item = Self::Args<'_>> {
        let (geo, uom) = downcast_args;
        izip!(geo.geometries().iter(), uom.inner().iter(), geo.crs_iter()).map(
            |t| match t {
                (Some(Ok(g)), Some(u), crs) => g
                    .try_to_geometry()
                    .map(|g| project_to_common(g, crs).map(|(g, m)| (g, u, m))),
                _ => None,
            },
        )
    }

    fn results_to_tf<'d>(
        results: impl Iterator<Item = Self::Return<'d>>,
        tf_encoding: &TypedFamilyEncodingRef,
    ) -> AResult<TypedFamilyArray> {
        tf_encoding.create_array_from_family(NumericFamilyArray::new_doubles(
            transpose_results(results)?,
        ))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum GeometryToExtent {
    MaxX,
    MaxY,
    /// GeoRust interface does not support 3D. GeoArrow must be used for this implementation.
    MaxZ,
    MinX,
    MinY,
    /// GeoRust interface does not support 3D. GeoArrow must be used for this implementation.
    MinZ,
}

impl Display for GeometryToExtent {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(&NonTopological::GeometryToExtent(*self).to_string())
    }
}

impl ModularUDFImpl for GeometryToExtent {
    const ARITY: usize = 1;
    type DowncastArgs = GeometryFamilyArray;
    type Args<'a> = Option<ArrowGeometry<'a>>;
    type Return<'b> = Option<f64>;

    fn get_closure<'c>(&self) -> impl Fn(Self::Args<'c>) -> Self::Return<'c> {
        |args| {
            args.and_then(match self {
                Self::MaxX => |g: ArrowGeometry| {
                    g.try_to_geometry()?
                        .extremes()
                        .map(|outcome| outcome.x_max.coord.x)
                },

                Self::MaxY => |g: ArrowGeometry| {
                    g.try_to_geometry()?
                        .extremes()
                        .map(|outcome| outcome.y_max.coord.y)
                },

                Self::MaxZ => |g: ArrowGeometry| {
                    get_raw::<3>(g)
                        .and_then(|buffer| buffer.into_iter().copied().reduce(f64::max))
                },

                Self::MinX => |g: ArrowGeometry| {
                    g.try_to_geometry()?
                        .extremes()
                        .map(|outcome| outcome.x_min.coord.x)
                },
                Self::MinY => |g: ArrowGeometry| {
                    g.try_to_geometry()?
                        .extremes()
                        .map(|outcome| outcome.y_min.coord.y)
                },
                Self::MinZ => |g: ArrowGeometry| {
                    get_raw::<3>(g)
                        .and_then(|buffer| buffer.into_iter().copied().reduce(f64::min))
                },
            })
        }
    }

    fn get_downcast_args(
        downcasts: Vec<DowncastTypedFamilyArray>,
    ) -> Option<Self::DowncastArgs> {
        get_downcast_to_geo_family_arr(downcasts)
    }

    fn make_args(
        downcast_args: &Self::DowncastArgs,
    ) -> impl Iterator<Item = Self::Args<'_>> {
        make_unary_arrow_geometry_args(downcast_args)
    }

    fn results_to_tf<'d>(
        results: impl Iterator<Item = Self::Return<'d>>,
        tf_encoding: &TypedFamilyEncodingRef,
    ) -> AResult<TypedFamilyArray> {
        tf_encoding
            .create_array_from_family(NumericFamilyArray::new_doubles(results.collect()))
    }
}
