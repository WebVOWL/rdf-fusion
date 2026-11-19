use crate::scalar::extension_helpers::modular::ModularUDFTrait;
use crate::scalar::geo::non_topological::non_topological::NonTopological;
use crate::scalar::geo::non_topological::{
    dimensions, get_downcast_to_geo_family_arr, get_raw, make_unary_arrow_geometry_args,
    make_unary_arrow_geometry_args_with_crs, perimeter, transpose_results,
};
use crate::scalar::geo::projections::to_wm;
use crate::scalar::geo::uom::{meters_to_uom, square_meters_to_uom};
use geo::{Area, Euclidean, Extremes, Geometry, Length};
use geo_traits::to_geo::ToGeoGeometry;
use geo_traits::{
    Dimensions, GeometryCollectionTrait, GeometryTrait, MultiLineStringTrait,
    MultiPointTrait, MultiPolygonTrait,
};
use geoarrow::array::{GeoArrowArrayAccessor, Geometry as ArrowGeometry};
use itertools::izip;
use rdf_fusion_common::{AResult, DFResult};
use rdf_fusion_encoding::typed_family::{
    DowncastTypedFamilyArray, FamilyArray, GeometryFamily, GeometryFamilyArray,
    IriFamilyArray, NumericFamilyArray, TypedFamily, TypedFamilyArray,
    TypedFamilyEncodingRef,
};
use std::fmt::{Debug, Display, Formatter};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GeometryToFloat {
    MetricArea,
    MetricLength,
    MetricPerimeter,
}

impl Display for GeometryToFloat {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(&NonTopological::GeometryToFloat(*self).to_string())
    }
}

impl ModularUDFTrait for GeometryToFloat {
    const ARITY: usize = 1;
    type DowncastArgs = GeometryFamilyArray;
    type Args<'a> = Option<(ArrowGeometry<'a>, &'a str)>;
    type Return = Option<DFResult<f64>>;

    fn get_closure(&self) -> impl Fn(Self::Args<'_>) -> Self::Return + '_ {
        |args| {
            args.and_then(match self {
                Self::MetricArea => |(g, crs): (ArrowGeometry, &str)| {
                    g.try_to_geometry()
                        .map(|g| to_wm(g, crs).map(|g| g.unsigned_area()))
                },
                Self::MetricLength => |(g, crs): (ArrowGeometry, &str)| {
                    g.try_to_geometry().map(|g| {
                        Ok(match to_wm(g, crs)? {
                            Geometry::Line(g) => Euclidean.length(&g),
                            Geometry::LineString(g) => Euclidean.length(&g),
                            Geometry::MultiLineString(g) => Euclidean.length(&g),
                            _ => 0.0,
                        })
                    })
                },
                Self::MetricPerimeter => |(g, crs): (ArrowGeometry, &str)| {
                    g.try_to_geometry().map(|g| Ok(perimeter(&to_wm(g, crs)?)))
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
        make_unary_arrow_geometry_args_with_crs(downcast_args)
    }

    fn results_to_tf(
        results: Vec<Self::Return>,
        tf_encoding: &TypedFamilyEncodingRef,
    ) -> AResult<TypedFamilyArray> {
        tf_encoding.create_array_from_family(NumericFamilyArray::new_doubles(
            transpose_results(results)?,
        ))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GeometryToInt {
    /// Number of values in each coordinate tuple.
    CoordinateDimension,
    /// Topological dimension: Is the given geometry a point (0), line (1), or area (2)?
    Dimension,
    /// Returns the number of geometries. GeometryCollections and multi-geometries may result in values greater than 1
    NumGeometries,
    /// Number of axes excluding Measure
    SpatialDimension,
}

impl Display for GeometryToInt {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(&NonTopological::GeometryToInt(*self).to_string())
    }
}

impl ModularUDFTrait for GeometryToInt {
    const ARITY: usize = 1;
    type DowncastArgs = GeometryFamilyArray;
    type Args<'a> = Option<ArrowGeometry<'a>>;
    type Return = Option<i32>;

    fn get_closure(&self) -> impl Fn(Self::Args<'_>) -> Self::Return + '_ {
        |args| {
            args.and_then(match self {
                Self::CoordinateDimension => {
                    |g: ArrowGeometry| Some(g.dim().size() as i32)
                }
                Self::Dimension => |g: ArrowGeometry| dimensions(&g.try_to_geometry()?),
                Self::NumGeometries => |g: ArrowGeometry| {
                    Some(match g.try_to_geometry()? {
                        Geometry::MultiPoint(g) => g.num_points(),
                        Geometry::MultiLineString(g) => g.num_line_strings(),
                        Geometry::MultiPolygon(g) => g.num_polygons(),
                        Geometry::GeometryCollection(g) => g.num_geometries(),
                        _ => 1,
                    } as i32)
                },
                Self::SpatialDimension => |g: ArrowGeometry| {
                    Some(match g.dim() {
                        Dimensions::Xym => 2,
                        Dimensions::Xyzm => 3,
                        d => d.size() as i32,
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

    fn results_to_tf(
        results: Vec<Self::Return>,
        tf_encoding: &TypedFamilyEncodingRef,
    ) -> AResult<TypedFamilyArray> {
        tf_encoding.create_array_from_family(NumericFamilyArray::new_ints(results.into()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GeometryAndUnitToFloat {
    /// Same as MetricArea but unit of measurement is dictated by argument
    Area,
    /// Same as MetricLength but unit of measurement is dictated by argument
    Length,
    /// Same as MetricPerimeter but unit of measurement is dictated by argument
    Perimeter,
}

impl Display for GeometryAndUnitToFloat {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(&NonTopological::GeometryAndUnitToFloat(*self).to_string())
    }
}

impl ModularUDFTrait for GeometryAndUnitToFloat {
    const ARITY: usize = 2;
    type DowncastArgs = (GeometryFamilyArray, IriFamilyArray);
    type Args<'a> = Option<DFResult<(Geometry, &'a str)>>;
    type Return = Option<DFResult<f64>>;

    fn get_closure(&self) -> impl Fn(Self::Args<'_>) -> Self::Return + '_ {
        |args| {
            args.map(|res| {
                res.and_then(|(g, uom)| match self {
                    Self::Area => square_meters_to_uom(g.unsigned_area(), uom),
                    Self::Length => meters_to_uom(
                        match g {
                            Geometry::Line(g) => Euclidean.length(&g),
                            Geometry::LineString(g) => Euclidean.length(&g),
                            Geometry::MultiLineString(g) => Euclidean.length(&g),
                            _ => 0.0,
                        },
                        uom,
                    ),
                    Self::Perimeter => meters_to_uom(perimeter(&g), uom),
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
        izip!(
            geo.geometries().iter(),
            uom.inner().iter(),
            geo.crs_array().iter()
        )
        .map(|t| match t {
            (Some(Ok(g)), Some(u), Some(crs)) => {
                g.try_to_geometry().map(|g| Ok((to_wm(g, crs)?, u)))
            }
            _ => None,
        })
    }

    fn results_to_tf(
        results: Vec<Self::Return>,
        tf_encoding: &TypedFamilyEncodingRef,
    ) -> AResult<TypedFamilyArray> {
        tf_encoding.create_array_from_family(NumericFamilyArray::new_doubles(
            transpose_results(results)?,
        ))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GeometryToExtent {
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

impl ModularUDFTrait for GeometryToExtent {
    const ARITY: usize = 1;
    type DowncastArgs = GeometryFamilyArray;
    type Args<'a> = Option<ArrowGeometry<'a>>;
    type Return = Option<f64>;

    fn get_closure(&self) -> impl Fn(Self::Args<'_>) -> Self::Return + '_ {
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

    fn results_to_tf(
        results: Vec<Self::Return>,
        tf_encoding: &TypedFamilyEncodingRef,
    ) -> AResult<TypedFamilyArray> {
        tf_encoding
            .create_array_from_family(NumericFamilyArray::new_doubles(results.into()))
    }
}
