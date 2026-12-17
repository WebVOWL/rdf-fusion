use datafusion::arrow::array::{ArrayRef, StringArray};
use datafusion::arrow::datatypes::{Field, FieldRef};
use datafusion::common::exec_err;
use datafusion::logical_expr::function::StateFieldsArgs;
use datafusion::logical_expr::utils::format_state_name;
use datafusion::scalar::ScalarValue;
use datafusion::{
    arrow::datatypes::DataType,
    logical_expr::{
        Accumulator, AggregateUDFImpl, Signature, Volatility, function::AccumulatorArgs,
    },
};
use geo::algorithm::bool_ops::FillRule;
use geo::{BooleanOps, Geometry, LineString, MultiPolygon, Polygon};
use geo_traits::to_geo::ToGeoGeometry;
use geoarrow::array::Geometry as ArrowGeometry;
use geoarrow::array::{GeoArrowArrayAccessor, GeometryArray, MultiPolygonBuilder};
use geoarrow::datatypes::{Dimension, MultiPolygonType};
// geo re-exports `FillRule` from its own copy of i_overlay, which need not be this one.
use i_overlay::core::fill_rule::FillRule as OverlayFillRule;
use i_overlay::core::overlay::ShapeType;
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::float::overlay::{FloatOverlay, OverlayOptions};
use i_overlay::i_float::adapter::FloatPointAdapter;
use itertools::izip;
use rdf_fusion_common::DFResult;
use rdf_fusion_encoding::RdfFusionEncodings;
use rdf_fusion_encoding::typed_family::{
    DowncastTypedFamilyArray, FamilyArray, TypedFamily,
};
use rdf_fusion_encoding::{TermEncoding, typed_family::TypedFamilyEncodingRef};
use std::sync::Arc;

use crate::aggregate::SpatialAggregate;
use crate::constants::crs::WEB_MERCATOR;
use crate::encoding::{GeometryFamily, GeometryFamilyArray};
use crate::util::create_scalar_from_geometry_array;
use crate::util::projections::to_wm;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UnionUDAF {
    encoding: TypedFamilyEncodingRef,
    name: String,
    signature: Signature,
    typ: MultiPolygonType,
}

impl UnionUDAF {
    pub fn new(encoding: RdfFusionEncodings) -> Self {
        let family = encoding.typed_family();
        Self {
            encoding: Arc::clone(family),
            name: SpatialAggregate::Union.to_string(),
            signature: Signature::exact(
                vec![family.data_type().clone()],
                Volatility::Immutable,
            ),
            typ: MultiPolygonType::new(Dimension::XY, Default::default()),
        }
    }
}

impl AggregateUDFImpl for UnionUDAF {
    fn name(&self) -> &str {
        &self.name
    }

    fn signature(&self) -> &Signature {
        &self.signature
    }

    fn return_type(&self, _arg_types: &[DataType]) -> DFResult<DataType> {
        Ok(self.encoding.data_type().clone())
    }

    fn accumulator(&self, _acc_args: AccumulatorArgs) -> DFResult<Box<dyn Accumulator>> {
        Ok(Box::new(UnionAccumulator::new(
            Arc::clone(&self.encoding),
            self.typ.clone(),
        )))
    }

    fn state_fields(&self, args: StateFieldsArgs) -> DFResult<Vec<FieldRef>> {
        Ok(vec![Arc::new(Field::new(
            format_state_name(args.name, "union"),
            self.encoding.data_type().clone(),
            true,
        ))])
    }
}

#[derive(Debug)]
pub(crate) struct UnionAccumulator {
    union: MultiPolygon,
    encoding: TypedFamilyEncodingRef,
    typ: MultiPolygonType,
}

impl UnionAccumulator {
    /// Creates a new [`UnionAccumulator`].
    pub fn new(encoding: TypedFamilyEncodingRef, typ: MultiPolygonType) -> Self {
        UnionAccumulator {
            union: MultiPolygon::empty(),
            encoding,
            typ,
        }
    }
    /// Returns the polygons of `values` in Web Mercator. Other geometries are skipped.
    fn polygons(&self, values: &ArrayRef, ignore_nulls: bool) -> DFResult<Vec<Polygon>> {
        let arr = self.encoding.try_new_array(Arc::clone(values))?;
        let typed_arrays = arr.non_empty_children();
        let mut polygons = Vec::new();
        for child in typed_arrays {
            match child.as_downcast_array() {
                DowncastTypedFamilyArray::Null(_) if ignore_nulls => continue,
                DowncastTypedFamilyArray::Null(_) => {
                    exec_err!(
                        "Geometric union encountered Null value with ignore_nulls = false"
                    )?;
                }
                DowncastTypedFamilyArray::Extension(GeometryFamily::FAMILY_ID, array) => {
                    let geo_family_array =
                        GeometryFamilyArray::from_array_unchecked(array);
                    let multipolygons = izip!(
                        geo_family_array.geometries().iter(),
                        geo_family_array.crs_iter()
                    )
                    .map(|p| match p {
                        (Some(Ok(ArrowGeometry::Polygon(p))), crs) => {
                            p.try_to_geometry().map(|g| to_wm(g, crs))
                        }
                        (Some(Ok(ArrowGeometry::MultiPolygon(mp))), crs) => {
                            mp.try_to_geometry().map(|g| to_wm(g, crs))
                        }
                        _ => None,
                    })
                    .filter_map(|opt_res| {
                        opt_res.map(|res| {
                            res.map(|g| match g {
                                Geometry::Polygon(p) => MultiPolygon::from(p),
                                Geometry::MultiPolygon(mp) => mp,
                                _ => panic!("Expected Polygon or MultiPolygon"),
                            })
                        })
                    });
                    for multipolygon in multipolygons {
                        polygons.extend(multipolygon?);
                    }
                }
                _ => exec_err!("Geometric union encountered non-geometric value")?,
            }
        }
        Ok(polygons)
    }
}

/// Adds `polygons`, whose rings may be oriented either way, to `union`.
///
/// Each polygon is normalized first (see [`normalize`]), so that the fill rule can be fixed to the
/// one for counterclockwise exteriors and clockwise interiors (see [`add_normalized_to_union`]),
/// instead of letting geo's `unary_union` guess it from the winding order of the first ring.
///
/// i_overlay rounds the coordinates to a grid that it derives from the bounding box of its input.
/// All polygons are normalized on the grid of the bounding box of all of them, so that a
/// coordinate that several polygons share, e.g., on a common edge, is rounded to the same value in
/// each, and the union can merge them.
fn add_to_union(union: &mut MultiPolygon, polygons: impl IntoIterator<Item = Polygon>) {
    let polygons = polygons
        .into_iter()
        .map(|polygon| {
            let (exterior, interiors) = polygon.into_inner();
            (
                contour(exterior),
                interiors.into_iter().map(contour).collect::<Vec<_>>(),
            )
        })
        .collect::<Vec<_>>();
    let adapter = FloatPointAdapter::with_iter(polygons.iter().flat_map(
        |(exterior, interiors)| exterior.iter().chain(interiors.iter().flatten()),
    ));
    let polygons = polygons
        .into_iter()
        .flat_map(|(exterior, interiors)| normalize(&exterior, interiors, &adapter))
        .collect::<MultiPolygon>();
    add_normalized_to_union(union, polygons);
}

/// Adds `polygons`, which have counterclockwise exteriors and clockwise interiors, but may overlap,
/// to `union`. `union` is already oriented like this, as geo's boolean operations use
/// `OverlayOptions::ogc`, which returns such rings.
fn add_normalized_to_union(union: &mut MultiPolygon, polygons: MultiPolygon) {
    // The union is overlaid as a whole, so this is skipped when there is nothing to add.
    if !polygons.0.is_empty() {
        *union = union.union_with_fill_rule(&polygons, FillRule::Positive);
    }
}

/// Returns the area that the polygon with the given `exterior` and `interiors` covers as polygons
/// with counterclockwise exteriors and clockwise interiors, however its rings are oriented.
///
/// The exterior is filled by the non-zero rule, so both lobes of a self-intersecting exterior are
/// kept, and an exterior without area yields no polygons. The interiors are oriented alike, so that
/// overlapping interiors add up instead of cancelling out, and are subtracted from the exterior
/// alone, so they cannot cut holes into other polygons, even if they lie outside it.
///
/// `adapter` must cover all the coordinates of the polygon.
fn normalize(
    exterior: &[[f64; 2]],
    interiors: Vec<Vec<[f64; 2]>>,
    adapter: &FloatPointAdapter<[f64; 2], f64>,
) -> MultiPolygon {
    let interiors = interiors
        .into_iter()
        .map(|mut interior| {
            if is_clockwise(&interior) {
                interior.reverse();
            }
            interior
        })
        .collect::<Vec<_>>();
    let capacity = exterior.len() + interiors.iter().map(Vec::len).sum::<usize>();
    FloatOverlay::new_custom(
        adapter.clone(),
        OverlayOptions::ogc(),
        Default::default(),
        capacity,
    )
    .unsafe_add_contour(exterior, ShapeType::Subject)
    .unsafe_add_source(&interiors, ShapeType::Clip)
    .overlay(OverlayRule::Difference, OverlayFillRule::NonZero)
    .into_iter()
    .map(|shape| {
        let mut rings = shape.into_iter().map(LineString::from);
        let exterior = rings.next().unwrap_or_else(LineString::empty);
        Polygon::new(exterior, rings.collect())
    })
    .collect()
}

/// Returns the coordinates of `ring` as a contour of i_overlay, which is closed implicitly.
fn contour(ring: LineString) -> Vec<[f64; 2]> {
    let mut contour = ring.into_iter().map(|c| [c.x, c.y]).collect::<Vec<_>>();
    // Rings of geo end with their first coordinate.
    contour.pop();
    contour
}

/// Returns whether `contour` is clockwise, judging by the sign of its area, which, unlike geo's
/// winding order, also works for rings with a spike at their lowest vertex.
fn is_clockwise(contour: &[[f64; 2]]) -> bool {
    let Some(&[x0, y0]) = contour.first() else {
        return false;
    };
    // The coordinates are taken relative to the first one, which keeps the products small, and
    // makes the term of the closing edge zero.
    let twice_area = contour
        .iter()
        .zip(&contour[1..])
        .map(|([x1, y1], [x2, y2])| (x1 - x0) * (y2 - y0) - (x2 - x0) * (y1 - y0))
        .sum::<f64>();
    twice_area < 0.0
}

impl Accumulator for UnionAccumulator {
    fn update_batch(&mut self, values: &[ArrayRef]) -> DFResult<()> {
        let polygons = self.polygons(&values[0], true)?;
        add_to_union(&mut self.union, polygons);
        Ok(())
    }

    fn evaluate(&mut self) -> DFResult<ScalarValue> {
        Ok(self.state()?[0].clone())
    }

    fn size(&self) -> usize {
        size_of_val(self)
    }

    fn state(&mut self) -> DFResult<Vec<ScalarValue>> {
        let mut builder: MultiPolygonBuilder = MultiPolygonBuilder::new(self.typ.clone());
        builder
            .push_multi_polygon(Some(&self.union))
            .or_else(|err| exec_err!("{}", err.to_string()))?;
        let arr: GeometryArray = builder.finish().into();
        Ok(vec![create_scalar_from_geometry_array(
            arr,
            StringArray::from(vec![WEB_MERCATOR]),
            &self.encoding,
        )?])
    }

    fn merge_batch(&mut self, states: &[ArrayRef]) -> DFResult<()> {
        // The states are unions, whose polygons are normalized already.
        let polygons = self.polygons(&states[0], true)?;
        add_normalized_to_union(&mut self.union, MultiPolygon::new(polygons));
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use datafusion::arrow::array::{Array, ArrayRef, RecordBatch, StringArray};
    use datafusion::arrow::datatypes::{Field, Schema};
    use datafusion::datasource::MemTable;
    use datafusion::logical_expr::col;
    use datafusion::physical_plan::displayable;
    use datafusion::prelude::SessionContext;
    use rdf_fusion_encoding::EncodingArray;
    use rdf_fusion_encoding::plain_term::PlainTermArray;
    use rdf_fusion_encoding::typed_family::{TypedFamilyArray, TypedFamilyEncodingRef};
    use std::sync::Arc;

    use geo::{Area, Geometry, LineString, MultiPolygon, Polygon, wkt};
    use wkt::TryFromWkt;

    use super::add_to_union;
    use crate::aggregate::geo_union_udaf;
    use crate::constants::GEO_WKT_LITERAL;
    use crate::constants::crs::{CRS84, WEB_MERCATOR};
    use crate::test_utils::create_default_encodings;
    use crate::util::projections::to_wm;

    fn union_of(polygons: impl IntoIterator<Item = Polygon>) -> MultiPolygon {
        let mut union = MultiPolygon::empty();
        add_to_union(&mut union, polygons);
        union
    }

    fn wkt_literals(encoding: &TypedFamilyEncodingRef, values: &[&str]) -> ArrayRef {
        let input = PlainTermArray::try_new_literals(
            StringArray::from(values.to_vec()),
            StringArray::from(vec![GEO_WKT_LITERAL; values.len()]),
            StringArray::new_null(values.len()),
            None,
        )
        .unwrap();
        encoding
            .cast_from_plain_term_array(&input)
            .unwrap()
            .into_array_ref()
    }

    #[test]
    fn add_to_union_removes_polygons_without_area() {
        // The first polygon has no area, but an interior that would cut a hole into the square.
        // The square is clockwise.
        let polygons = wkt!(MULTIPOLYGON(
            ((0. 0., 2. 0., 4. 0., 0. 0.), (1. 1., 1. 2., 2. 2., 2. 1., 1. 1.)),
            ((0. 0., 0. 4., 4. 4., 4. 0., 0. 0.))
        ));
        assert_eq!(
            union_of(polygons),
            wkt!(MULTIPOLYGON(((0. 4., 0. 0., 4. 0., 4. 4., 0. 4.))))
        );
    }

    #[test]
    fn add_to_union_orients_rings_with_spike_at_lowest_vertex() {
        // A clockwise square with a spike at its lowest vertex, (0 1), which has no winding
        // order in geo.
        let polygons = wkt!(MULTIPOLYGON(((
            0. 1., 5. 1., 5. 10., 10. 10., 10. 0., 5. 0., 5. 1., 0. 1.
        ))));
        assert_eq!(
            union_of(polygons),
            wkt!(MULTIPOLYGON(((5. 10., 5. 0., 10. 0., 10. 10., 5. 10.))))
        );
    }

    #[test]
    fn add_to_union_ignores_interiors_outside_their_exterior() {
        // The exterior of the first polygon is a sliver, whose interior lies outside it and must
        // not cut a hole into the square.
        let polygons = wkt!(MULTIPOLYGON(
            ((0. 0., 4. 0., 4. 0.001, 0. 0.), (1. 1., 1. 2., 2. 2., 2. 1., 1. 1.)),
            ((0. 0., 0. 4., 4. 4., 4. 0., 0. 0.))
        ));
        assert_eq!(
            union_of(polygons),
            wkt!(MULTIPOLYGON(((0. 4., 0. 0., 4. 0., 4. 4., 0. 4.))))
        );
    }

    #[test]
    fn add_to_union_keeps_both_lobes_of_self_intersecting_exterior() {
        // A bow tie, whose lobes have the same area and opposite orientations.
        let polygons = wkt!(MULTIPOLYGON(((0. 0., 2. 2., 2. 0., 0. 2., 0. 0.))));
        let union = union_of(polygons);
        assert_eq!(union.0.len(), 2);
        assert_eq!(union.unsigned_area(), 2.0);
    }

    #[test]
    fn add_to_union_subtracts_overlapping_interiors_of_either_orientation() {
        // The first interior is clockwise, and the second counterclockwise.
        let polygons = wkt!(MULTIPOLYGON((
            (0. 0., 10. 0., 10. 10., 0. 10., 0. 0.),
            (2. 2., 2. 6., 6. 6., 6. 2., 2. 2.),
            (4. 4., 8. 4., 8. 8., 4. 8., 4. 4.)
        )));
        let union = union_of(polygons);
        assert_eq!(union.0.len(), 1);
        assert_eq!(union.unsigned_area(), 100.0 - (16.0 + 16.0 - 4.0));
    }

    #[test]
    fn add_to_union_merges_polygons_that_share_an_edge() {
        // Polygons in Web Mercator, whose shared edge is not on the grid of i_overlay. Rounding
        // each polygon on a grid of its own would move the copies of the edge apart.
        for i in 0..100 {
            let x = 1_001_234.567 + f64::from(i) * 1.234_567;
            let rectangle = |min_x: f64, max_x: f64| {
                Polygon::new(
                    LineString::from(vec![
                        (min_x, 6_000_000.),
                        (max_x, 6_000_000.),
                        (max_x, 6_000_100.),
                        (min_x, 6_000_100.),
                    ]),
                    Vec::new(),
                )
            };
            let polygons = [rectangle(1_000_000., x), rectangle(x, x + 333.)];
            let union = union_of(polygons);
            assert_eq!(union.0.len(), 1, "{x}: {union:?}");
        }
    }

    /// Returns the union of the WKT literals `left` and `right`, which lie in separate partitions,
    /// so that the union has separate partial and final phases.
    async fn union_of_partitions(left: &str, right: &str) -> String {
        let encodings = create_default_encodings();
        let encoding = Arc::clone(encodings.typed_family());

        let left = wkt_literals(&encoding, &[left]);
        let right = wkt_literals(&encoding, &[right]);
        let schema = Arc::new(Schema::new(vec![Field::new(
            "g",
            left.data_type().clone(),
            true,
        )]));
        let partitions = [left, right]
            .into_iter()
            .map(|array| {
                vec![RecordBatch::try_new(Arc::clone(&schema), vec![array]).unwrap()]
            })
            .collect();
        let table = MemTable::try_new(schema, partitions).unwrap();

        let df = SessionContext::new()
            .read_table(Arc::new(table))
            .unwrap()
            .aggregate(vec![], vec![geo_union_udaf(encodings).call(vec![col("g")])])
            .unwrap();

        let plan = df.clone().create_physical_plan().await.unwrap();
        let plan = displayable(plan.as_ref()).indent(true).to_string();
        assert!(plan.contains("mode=Partial"), "{plan}");

        let batches = df.collect().await.unwrap();
        assert_eq!(batches.iter().map(|b| b.num_rows()).sum::<usize>(), 1);
        let union = TypedFamilyArray::try_new(encoding, Arc::clone(batches[0].column(0)))
            .unwrap()
            .as_plain_term_array()
            .unwrap();
        union.as_parts().value.value(0).to_owned()
    }

    #[tokio::test]
    async fn test_union_with_separate_partial_and_final_phases() {
        // In Web Mercator, which the union is computed in, so that the result is exact.
        let union = union_of_partitions(
            "<http://www.opengis.net/def/crs/EPSG/0/3857> POLYGON((0 0, 0 4, 4 4, 4 0, 0 0))",
            "<http://www.opengis.net/def/crs/EPSG/0/3857> POLYGON((4 0, 4 4, 8 4, 8 0, 4 0))",
        )
        .await;
        // The squares of the two partitions are merged.
        assert_eq!(
            union,
            "<http://www.opengis.net/def/crs/EPSG/0/3857> MULTIPOLYGON(((0 4,0 0,8 0,8 4,0 4)))"
        );
    }

    #[tokio::test]
    async fn test_union_of_crs84_polygons_with_separate_partial_and_final_phases() {
        // In CRS84, so that each partition projects its polygons to Web Mercator.
        let union = union_of_partitions(
            "POLYGON((0 0, 0 4, 4 4, 4 0, 0 0))",
            "POLYGON((4 0, 4 4, 8 4, 8 0, 4 0))",
        )
        .await;
        let union = union
            .strip_prefix(&format!("<{WEB_MERCATOR}> "))
            .unwrap_or_else(|| panic!("Expected Web Mercator: {union}"));
        let union = MultiPolygon::<f64>::try_from_wkt_str(union).unwrap();
        // The squares of the two partitions are merged.
        assert_eq!(union.0.len(), 1, "{union:?}");
        let Geometry::Polygon(expected) = to_wm(
            wkt!(POLYGON((0. 0., 0. 4., 8. 4., 8. 0., 0. 0.))).into(),
            CRS84,
        )
        .unwrap() else {
            panic!("Expected a polygon");
        };
        // i_overlay rounds the coordinates to its grid, which moves them by less than a millimetre.
        let relative_error = (union.unsigned_area() - expected.unsigned_area()).abs()
            / expected.unsigned_area();
        assert!(relative_error < 1e-8, "{union:?} {expected:?}");
    }
}
