use crate::scalar::extension_helpers::modular::ModularUDFTrait;
use crate::scalar::geo::non_topological::non_topological::NonTopological;
use crate::scalar::geo::non_topological::{
    dimensions, get_downcast_to_geo_family_arr, get_raw, make_unary_arrow_geometry_args,
    perimeter,
};
use crate::scalar::geo::uom::{meters_to_uom, square_meters_to_uom};
use geo::{Area, Euclidean, Extremes, Geometry, Length};
use geo_traits::to_geo::ToGeoGeometry;
use geo_traits::{
    Dimensions, GeometryCollectionTrait, GeometryTrait, MultiLineStringTrait,
    MultiPointTrait, MultiPolygonTrait,
};
use geoarrow::array::{GeoArrowArrayAccessor, Geometry as ArrowGeometry};
use rdf_fusion_common::{AResult, DFResult};
use rdf_fusion_encoding::typed_family::{
    DowncastTypedFamilyArray, FamilyArray, GeometryFamily, GeometryFamilyArray,
    NumericFamilyArray, StringFamilyArray, TypedFamily, TypedFamilyArray,
    TypedFamilyEncodingRef,
};
use std::fmt::{Debug, Display, Formatter};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GeometryToFloat {
    MetricArea,
    MetricLength,
    MaxX,
    MaxY,
    /// GeoRust interface does not support 3D. GeoArrow must be used for this implementation.
    MaxZ,
    MinX,
    MinY,
    /// GeoRust interface does not support 3D. GeoArrow must be used for this implementation.
    MinZ,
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
    type Args<'a> = Option<ArrowGeometry<'a>>;
    type Return = Option<f64>;

    fn get_closure(&self) -> impl Fn(Self::Args<'_>) -> Self::Return + '_ {
        |args| {
            args.and_then(match self {
                Self::MetricArea => {
                    |g: ArrowGeometry| Some(g.try_to_geometry()?.unsigned_area())
                }
                Self::MetricLength => |g: ArrowGeometry| {
                    Some(match g.try_to_geometry()? {
                        Geometry::Line(g) => Euclidean.length(&g),
                        Geometry::LineString(g) => Euclidean.length(&g),
                        Geometry::MultiLineString(g) => Euclidean.length(&g),
                        _ => 0.0,
                    })
                },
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
                    let dims = g.dim();
                    match dims {
                        Dimensions::Xyz | Dimensions::Xyzm | Dimensions::Unknown(3) => {
                            if let Some(buffer) = get_raw::<3>(g, dims)
                                && (!buffer.is_empty())
                            {
                                Some(buffer.into_iter().fold(0.0, |a: f64, b| a.max(*b)))
                            } else {
                                None
                            }
                        }
                        _ => None,
                    }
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
                    let dims = g.dim();
                    match dims {
                        Dimensions::Xyz | Dimensions::Xyzm | Dimensions::Unknown(3) => {
                            if let Some(buffer) = get_raw::<3>(g, dims)
                                && (!buffer.is_empty())
                            {
                                Some(buffer.into_iter().fold(0.0, |a: f64, b| a.min(*b)))
                            } else {
                                None
                            }
                        }
                        _ => None,
                    }
                },

                Self::MetricPerimeter => {
                    |g: ArrowGeometry| Some(perimeter(&g.try_to_geometry()?))
                }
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
    type DowncastArgs = (GeometryFamilyArray, StringFamilyArray);
    type Args<'a> = Option<(Geometry, &'a str)>;
    type Return = Option<DFResult<f64>>;

    fn get_closure(&self) -> impl Fn(Self::Args<'_>) -> Self::Return + '_ {
        |args| {
            args.map(match self {
                Self::Area => |(g, uom): (Geometry, &str)| {
                    square_meters_to_uom(g.unsigned_area(), uom)
                },
                Self::Length => |(g, uom): (Geometry, &str)| {
                    meters_to_uom(
                        match g {
                            Geometry::Line(g) => Euclidean.length(&g),
                            Geometry::LineString(g) => Euclidean.length(&g),
                            Geometry::MultiLineString(g) => Euclidean.length(&g),
                            _ => 0.0,
                        },
                        uom,
                    )
                },
                Self::Perimeter => {
                    |(g, uom): (Geometry, &str)| meters_to_uom(perimeter(&g), uom)
                }
            })
        }
    }

    fn get_downcast_args(
        downcasts: Vec<DowncastTypedFamilyArray>,
    ) -> Option<Self::DowncastArgs> {
        match (&downcasts[0], &downcasts[1]) {
            (
                DowncastTypedFamilyArray::Extension(GeometryFamily::FAMILY_ID, geo_array),
                DowncastTypedFamilyArray::String(uom_array),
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
        geo.geometries()
            .iter()
            .zip(uom.value_array().iter())
            .map(|p| match p {
                (Some(Ok(g)), Some(u)) => g.try_to_geometry().map(|g| (g, u)),
                _ => None,
            })
    }

    fn results_to_tf(
        results: Vec<Self::Return>,
        tf_encoding: &TypedFamilyEncodingRef,
    ) -> AResult<TypedFamilyArray> {
        tf_encoding.create_array_from_family(NumericFamilyArray::new_doubles(
            results
                .into_iter()
                .map(|opt_res| opt_res.transpose())
                .collect::<DFResult<_>>()?,
        ))
    }
}
