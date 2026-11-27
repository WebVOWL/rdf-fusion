mod bounding_box;
mod bounding_circle;
mod centroid;
mod concave_hull;
mod convex_hull;
mod union;

use datafusion::logical_expr::AggregateUDF;
use rdf_fusion_encoding::RdfFusionEncodings;
use std::{
    fmt::{Display, Formatter},
    sync::Arc,
};

use crate::aggregate::{
    bounding_box::BoundingBoxUDAF, bounding_circle::BoundingCircleUDAF,
    centroid::CentroidUDAF, concave_hull::ConcaveHullUDAF, convex_hull::ConvexHullUDAF,
    union::UnionUDAF,
};

pub fn geo_union_udaf(encoding: RdfFusionEncodings) -> Arc<AggregateUDF> {
    let udaf = AggregateUDF::new_from_impl(UnionUDAF::new(encoding));
    Arc::new(udaf)
}
pub fn geo_bounding_box_udaf(encoding: RdfFusionEncodings) -> Arc<AggregateUDF> {
    let udaf = AggregateUDF::new_from_impl(BoundingBoxUDAF::new(encoding));
    Arc::new(udaf)
}
pub fn geo_bounding_circle_udaf(encoding: RdfFusionEncodings) -> Arc<AggregateUDF> {
    let udaf = AggregateUDF::new_from_impl(BoundingCircleUDAF::new(encoding));
    Arc::new(udaf)
}
pub fn geo_centroid_udaf(encoding: RdfFusionEncodings) -> Arc<AggregateUDF> {
    let udaf = AggregateUDF::new_from_impl(CentroidUDAF::new(encoding));
    Arc::new(udaf)
}
pub fn geo_concave_hull_udaf(encoding: RdfFusionEncodings) -> Arc<AggregateUDF> {
    let udaf = AggregateUDF::new_from_impl(ConcaveHullUDAF::new(encoding));
    Arc::new(udaf)
}
pub fn geo_convex_hull_udaf(encoding: RdfFusionEncodings) -> Arc<AggregateUDF> {
    let udaf = AggregateUDF::new_from_impl(ConvexHullUDAF::new(encoding));
    Arc::new(udaf)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum SpatialAggregate {
    BoundingBox,
    BoundingCircle,
    Centroid,
    ConcaveHull,
    ConvexHull,
    Union,
}

impl Display for SpatialAggregate {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            Self::BoundingBox => {
                "http://www.opengis.net/def/function/geosparql/aggBoundingBox"
            }
            Self::BoundingCircle => {
                "http://www.opengis.net/def/function/geosparql/aggBoundingCircle"
            }
            Self::Centroid => "http://www.opengis.net/def/function/geosparql/aggCentroid",
            Self::ConcaveHull => {
                "http://www.opengis.net/def/function/geosparql/aggConcaveHull"
            }
            Self::ConvexHull => {
                "http://www.opengis.net/def/function/geosparql/aggConvexHull"
            }
            Self::Union => "http://www.opengis.net/def/function/geosparql/aggUnion",
        };
        f.write_str(name)
    }
}
