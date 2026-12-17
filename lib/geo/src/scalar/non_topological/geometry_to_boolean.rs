use std::fmt::{Display, Formatter};

use geo::HasDimensions;
use geo_traits::{Dimensions, GeometryTrait};
use geoarrow::array::Geometry as ArrowGeometry;
use rdf_fusion_common::{AResult, DFResult};
use rdf_fusion_encoding::typed_family::BooleanFamilyArray;
use rdf_fusion_encoding::typed_family::{TypedFamilyArray, TypedFamilyEncodingRef};

use crate::encoding::GeometryFamilyArray;
use crate::scalar::modular::ModularUDFImpl;
use crate::scalar::non_topological::NonTopological;
use crate::util::functions::{has_interiors, self_intersects, to_relatable_geometry};
use crate::util::modular_helpers::{
    get_downcast_to_geo_family_arr, make_unary_arrow_geometry_args_with_crs,
    transpose_results,
};
use crate::util::projections::to_wm;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum GeometryToBoolean {
    Is3D,
    /// Returns true iff there are no coordinates in the given geometry.
    IsEmpty,
    /// Returns true iff there is a measure-value in coordinate tuples. Shown as 'M' in [Dimensions].
    IsMeasured,
    /// Returns true iff the given geometry is [simple](https://en.wikipedia.org/wiki/Simple_polygon),
    /// i.e. does not intersect with itself and has no holes.
    IsSimple,
}

impl Display for GeometryToBoolean {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(&NonTopological::GeometryToBoolean(*self).to_string())
    }
}

impl ModularUDFImpl for GeometryToBoolean {
    const ARITY: usize = 1;
    type DowncastArgs = GeometryFamilyArray;
    type Args<'a> = Option<(ArrowGeometry<'a>, &'a str)>;
    type Return<'b> = Option<DFResult<bool>>;

    fn get_closure<'c>(&self) -> impl Fn(Self::Args<'c>) -> Self::Return<'c> {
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
                    Some(Ok(to_relatable_geometry(&g).is_empty()))
                },
                Self::IsMeasured => |(g, _crs): (ArrowGeometry<'_>, &str)| {
                    Some(Ok(matches!(g.dim(), Dimensions::Xym | Dimensions::Xyzm)))
                },
                Self::IsSimple => |(g, crs): (ArrowGeometry<'_>, &str)| {
                    let g = to_relatable_geometry(&g);
                    // Empty geometries are simple and have no coordinates to reproject, so
                    // their CRS may be unsupported.
                    if g.is_empty() {
                        return Some(Ok(true));
                    }
                    Some(
                        to_wm(g, crs).map(|g| !has_interiors(&g) && !self_intersects(&g)),
                    )
                },
            })
        }
    }

    fn results_to_tf<'d>(
        results: impl Iterator<Item = Self::Return<'d>>,
        tf_encoding: &TypedFamilyEncodingRef,
    ) -> AResult<TypedFamilyArray> {
        tf_encoding.create_array_from_family(BooleanFamilyArray::new(transpose_results(
            results,
        )?))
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

#[cfg(test)]
mod tests {
    use crate::constants::GEO_WKT_LITERAL;
    use crate::scalar::non_topological::{geo_is_empty_udf, geo_is_simple_udf};
    use crate::test_utils::{
        create_default_encodings, evaluate_function_for_test, literals,
    };
    use datafusion::arrow::array::Array;
    use datafusion::logical_expr::ScalarUDF;
    use rdf_fusion_encoding::RdfFusionEncodings;
    use rdf_fusion_encoding::typed_family::TypedFamilyArray;
    use std::sync::Arc;

    /// Asserts the result of the function for each WKT literal.
    async fn assert_evaluates(
        udf: fn(RdfFusionEncodings) -> Arc<ScalarUDF>,
        cases: &[(&str, bool)],
    ) {
        let encodings = create_default_encodings();
        let tf_encoding = Arc::clone(encodings.typed_family());
        let input = literals(
            &tf_encoding,
            &cases
                .iter()
                .map(|(value, _)| (*value, GEO_WKT_LITERAL))
                .collect::<Vec<_>>(),
        );

        let udf = udf(encodings);
        let batches = evaluate_function_for_test(input, Arc::clone(&udf))
            .collect()
            .await
            .unwrap();
        let output =
            TypedFamilyArray::try_new(tf_encoding, Arc::clone(batches[0].column(1)))
                .unwrap()
                .as_plain_term_array()
                .unwrap();
        let parts = output.as_parts();
        for (i, (value, expected)) in cases.iter().enumerate() {
            let name = udf.name();
            assert!(parts.struct_array.is_valid(i), "{name}({value})");
            assert_eq!(
                parts.value.value(i),
                expected.to_string(),
                "{name}({value})"
            );
        }
    }

    #[tokio::test]
    async fn test_is_empty_with_empty_points() {
        let cases = [
            ("", true),
            ("POINT EMPTY", true),
            ("LINESTRING EMPTY", true),
            ("GEOMETRYCOLLECTION (POINT EMPTY)", true),
            ("POINT (1 2)", false),
            // Empty points are left out, so the other points remain.
            ("MULTIPOINT ((5 2), EMPTY)", false),
            ("GEOMETRYCOLLECTION (POINT EMPTY, POINT (1 2))", false),
        ];
        assert_evaluates(geo_is_empty_udf, &cases).await;
    }

    #[tokio::test]
    async fn test_is_simple_with_empty_points() {
        let cases = [
            ("POINT EMPTY", true),
            // Empty geometries are not reprojected, so their CRS may be unsupported.
            (
                "<http://www.opengis.net/def/crs/EPSG/0/2056> POINT EMPTY",
                true,
            ),
            ("MULTIPOINT ((5 2), EMPTY)", true),
            ("GEOMETRYCOLLECTION (POINT EMPTY, POINT (1 2))", true),
            (
                "POLYGON ((0 0, 10 0, 10 10, 0 10, 0 0), (2 2, 4 2, 4 4, 2 2))",
                false,
            ),
        ];
        assert_evaluates(geo_is_simple_udf, &cases).await;
    }
}
