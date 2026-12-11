use datafusion::arrow::array::{Array, BooleanArray};
use datafusion::arrow::datatypes::DataType;
use datafusion::common::exec_err;
use datafusion::logical_expr::{
    ColumnarValue, ScalarFunctionArgs, ScalarUDFImpl, Signature, Volatility,
};
use geo::{CoordNum, GeoFloat, Geometry, HasDimensions, Relate};
use geoarrow::array::{GeoArrowArray, GeoArrowArrayAccessor};
use itertools::izip;
use rdf_fusion_common::{AResult, DFResult};
use rdf_fusion_encoding::typed_family::{
    BooleanFamilyArray, DowncastTypedFamilyArray, FamilyArray, StringFamilyArray,
    TypedFamily, TypedFamilyArray, TypedFamilyChild, TypedFamilyEncodingRef,
};
use rdf_fusion_encoding::{
    DowncastEncodingArgs, EncodingArray, EncodingName, RdfFusionEncodings, TermEncoding,
    detect_encoding_from_types,
};
use rdf_fusion_functions::scalar::{
    ScalarSparqlFunctionArgs, SparqlUDFTypeSignatureBuilder,
};
use std::fmt::{Debug, Display, Formatter};
use std::hash::Hash;
use std::sync::Arc;

use crate::encoding::{GeometryFamily, GeometryFamilyArray};
use crate::geo_modular_udf;
use crate::scalar::modular::ModularUDFImpl;
use crate::util::functions::to_relatable_geometry;
use crate::util::modular_helpers::transpose_results;
use crate::util::projections::to_wm;

/// Defines a function that produces a [GeoSparqlRelationUDF] from a given `op`.
///
/// A [GeoSparqlRelationUDF] is a function that expects two geometry arguments and returns a boolean value.
///
/// The function is called in a SPARQL query by using the [Display] string of the `op`.
///
/// # Arguments:
///
/// - fn_name: The name of the function to define.
/// - op: An object implementing the [GeoRelationOp] trait.
///
/// # Examples
/// ```
/// geo_relation_udf!(sf_within_udf, SimpleFeatures::Within);
/// ```
/// generates the following function:
/// ```
/// pub fn sf_within_udf(
///    encodings: RdfFusionEncodings,
/// ) -> Arc<ScalarUDF> {
///    let udf = ScalarUDF::new_from_impl(GeoSparqlRelationUDF::new(
///        encodings,
///        SimpleFeatures::Within,
///    ));
///     Arc::new(udf)
/// }
/// ```
#[macro_export]
macro_rules! geo_relation_udf {
    ($(#[$meta:meta])* $fn_name:ident, $op:path) => {
        $(#[$meta])*
        pub fn $fn_name(
            encodings: $crate::__private::RdfFusionEncodings,
        ) -> std::sync::Arc<$crate::__private::ScalarUDF> {
            let udf = $crate::__private::ScalarUDF::new_from_impl(
                $crate::__private::GeoSparqlRelationUDF::new(encodings, $op),
            );
            std::sync::Arc::new(udf)
        }
    };
}

/// Trait defining binary relational GeoSPARQL query operators that can be expressed
/// by a disjunction of [DE-9IM](https://en.wikipedia.org/wiki/DE-9IM) spec strings.
/// That is, the intersection matrix must satisfy at least one of the spec strings.
pub trait GeoRelationOp:
    Debug + Display + Clone + PartialEq + Eq + Hash + Send + Sync + 'static
{
    /// Default implementation for matching a specification.
    ///
    /// Implementors of this trait should usually not redefine this function, unless the relation
    /// is not exactly a disjunction of spec strings (e.g., topological equality, which must also
    /// hold for points and empty geometries).
    ///
    /// # Errors
    /// If [`GeoRelationOp::get_specs`] returns an invalid DE-9IM spec string.
    fn apply<T: CoordNum + GeoFloat>(
        &self,
        lhs: &Geometry<T>,
        rhs: &Geometry<T>,
    ) -> DFResult<bool> {
        matches_any_spec(lhs, rhs, self.get_specs())
    }
    /// Returns one or more [DE-9IM](https://en.wikipedia.org/wiki/DE-9IM) spec strings
    /// where at least one must be satisfied by the intersection matrix of two geometries
    /// for the relation to be fulfilled.
    ///
    /// # Example
    /// The Simple Features function [sfContains](http://www.opengis.net/def/function/geosparql/sfContains)
    /// returns true iff `T*****FF*` matches the intersection matrix.
    fn get_specs(&self) -> &[&'static str];
}

/// Returns whether the intersection matrix of two geometries matches at least one of the
/// [DE-9IM](https://en.wikipedia.org/wiki/DE-9IM) spec strings.
///
/// # Errors
/// If a spec string is invalid.
pub(crate) fn matches_any_spec<T: CoordNum + GeoFloat>(
    lhs: &Geometry<T>,
    rhs: &Geometry<T>,
    specs: &[&str],
) -> DFResult<bool> {
    let matrix = lhs.relate(rhs);
    for spec in specs {
        if matrix.matches(spec).map_or_else(
            |e| exec_err!("'{spec}' is not a valid DE-9IM spec string: {e}"),
            Ok,
        )? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The [DE-9IM](https://en.wikipedia.org/wiki/DE-9IM) spec string with which GeoSPARQL defines
/// topological equality (e.g., `geof:sfEquals`), evaluated with [`is_topologically_equal`].
const EQUALS_SPEC: &str = "TFFFTFFFT";

/// Returns whether two geometries are topologically equal, i.e., whether they relate by
/// [`EQUALS_SPEC`].
///
/// The spec requires the boundaries to intersect, which never holds for geometries without a
/// boundary (e.g., points and closed line strings) or for empty geometries. Like JTS and GEOS,
/// `geo` tests equality with `T*F**FFF*` instead and treats any two empty geometries as equal.
pub(crate) fn is_topologically_equal<T: CoordNum + GeoFloat>(
    lhs: &Geometry<T>,
    rhs: &Geometry<T>,
) -> bool {
    lhs.relate(rhs).is_equal_topo()
}

geo_modular_udf!(
    /// [ScalarUDFImpl] for the [geof:relate](http://www.opengis.net/def/function/geosparql/relate) function.
    /// Essentially a version of [GeoSparqlRelationUDF] where the spec is given as a third argument.
    geo_relate_udf,
    RelateOp
);

/// [ScalarUDFImpl] for operators satisfying the trait [GeoRelationOp], i.e. binary operators
/// on geometries that return a boolean value.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct GeoSparqlRelationUDF<GeoRelationOp> {
    encodings: RdfFusionEncodings,
    signature: Signature,
    name: String,
    op: GeoRelationOp,
}

impl<T: GeoRelationOp> Debug for GeoSparqlRelationUDF<T> {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GeoSparqlRelationUDF")
            .field("relation", &self.op)
            .field("encodings", &self.encodings)
            .finish()
    }
}

impl<T: GeoRelationOp> GeoSparqlRelationUDF<T> {
    pub fn new(encodings: RdfFusionEncodings, op: T) -> Self {
        let type_signature = SparqlUDFTypeSignatureBuilder::new()
            .with_supported_encoding(encodings.typed_family().as_ref())
            .with_binary_arity()
            .build();
        Self {
            encodings,
            signature: Signature::new(type_signature, Volatility::Immutable),
            name: op.to_string(),
            op,
        }
    }

    fn evaluate(
        &self,
        lhs: &GeometryFamilyArray,
        rhs: &GeometryFamilyArray,
    ) -> AResult<BooleanArray> {
        let (lhs, rhs) = (lhs.geometries(), rhs.geometries());
        (0..lhs.len())
            .map(|i| {
                let lhs_opt = lhs.get(i)?.map(|a| to_relatable_geometry(&a));
                let rhs_opt = rhs.get(i)?.map(|b| to_relatable_geometry(&b));

                let result = match (lhs_opt, rhs_opt) {
                    (Some(lhs_geo), Some(rhs_geo)) => {
                        self.op.apply(&lhs_geo, &rhs_geo)?
                    }
                    _ => false,
                };
                Ok(result)
            })
            .collect()
    }
}

impl<T: GeoRelationOp> ScalarUDFImpl for GeoSparqlRelationUDF<T> {
    fn name(&self) -> &str {
        &self.name
    }

    fn signature(&self) -> &Signature {
        &self.signature
    }

    fn return_type(&self, arg_types: &[DataType]) -> DFResult<DataType> {
        match detect_encoding_from_types(&self.encodings, arg_types)? {
            Some(EncodingName::TypedFamily) => {
                Ok(self.encodings.typed_family().data_type().clone())
            }
            _ => exec_err!("{} is only supported for TypedFamily encoding", self.name()),
        }
    }

    fn invoke_with_args(&self, args: ScalarFunctionArgs) -> DFResult<ColumnarValue> {
        let args = ScalarSparqlFunctionArgs::try_from_args(&args, &self.encodings)?;

        let result = match args.downcast_arrays() {
            Some(DowncastEncodingArgs::TypedFamily(tf_args)) => {
                let tf_encoding = self.encodings.typed_family();
                tf_args
                    .map_children_tf_binary(
                        |lhs: TypedFamilyChild, rhs: TypedFamilyChild| match (
                            lhs.as_downcast_array(),
                            rhs.as_downcast_array(),
                        ) {
                            (
                                DowncastTypedFamilyArray::Extension(
                                    GeometryFamily::FAMILY_ID,
                                    lhs_array,
                                ),
                                DowncastTypedFamilyArray::Extension(
                                    GeometryFamily::FAMILY_ID,
                                    rhs_array,
                                ),
                            ) => {
                                let lhs =
                                    GeometryFamilyArray::from_array_unchecked(lhs_array);
                                let rhs =
                                    GeometryFamilyArray::from_array_unchecked(rhs_array);
                                tf_encoding.create_array_from_family(
                                    BooleanFamilyArray::new(self.evaluate(&lhs, &rhs)?),
                                )
                            }
                            _ => tf_encoding.create_null_array(lhs.to_array().len()),
                        },
                    )?
                    .into_array_ref()
            }
            _ => exec_err!("{} is only supported for TypedFamily encoding", self.name())?,
        };
        Ok(ColumnarValue::Array(result))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct RelateOp;

impl Display for RelateOp {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str("http://www.opengis.net/def/function/geosparql/relate")
    }
}

impl ModularUDFImpl for RelateOp {
    const ARITY: usize = 3;
    type DowncastArgs = (GeometryFamilyArray, GeometryFamilyArray, StringFamilyArray);
    type Args<'a> = Option<DFResult<(Geometry, Geometry, &'a str)>>;
    type Return<'b> = Option<DFResult<bool>>;

    fn get_closure<'c>(&self) -> impl Fn(Self::Args<'c>) -> Self::Return<'c> {
        |args| {
            args.map(|res| {
                res.and_then(|(lhs, rhs, spec)| {
                    // Agrees with the relations that GeoSPARQL defines by this spec.
                    if spec == EQUALS_SPEC {
                        return Ok(is_topologically_equal(&lhs, &rhs));
                    }
                    lhs.relate(&rhs)
                        .matches(spec)
                        .or_else(|err| exec_err!("Invalid input: {err}")?)
                })
            })
        }
    }

    fn get_downcast_args(
        downcasts: Vec<DowncastTypedFamilyArray>,
    ) -> Option<Self::DowncastArgs> {
        match (&downcasts[0], &downcasts[1], &downcasts[2]) {
            (
                DowncastTypedFamilyArray::Extension(GeometryFamily::FAMILY_ID, lhs_array),
                DowncastTypedFamilyArray::Extension(GeometryFamily::FAMILY_ID, rhs_array),
                DowncastTypedFamilyArray::String(spec_array),
            ) => Some((
                GeometryFamilyArray::from_array_unchecked(Arc::clone(lhs_array)),
                GeometryFamilyArray::from_array_unchecked(Arc::clone(rhs_array)),
                spec_array.clone(),
            )),
            _ => None,
        }
    }

    fn make_args(
        downcast_args: &Self::DowncastArgs,
    ) -> impl Iterator<Item = Self::Args<'_>> {
        let (lhs, rhs, spec_array) = downcast_args;
        izip!(
            lhs.geometries().iter(),
            lhs.crs_iter(),
            rhs.geometries().iter(),
            rhs.crs_iter(),
            spec_array.value_array().iter()
        )
        .map(|t| match t {
            (Some(Ok(a)), crs_a, Some(Ok(b)), crs_b, Some(spec)) => {
                // Empty geometries have no coordinates to reproject, so their CRS may be
                // unsupported.
                let project = |g: Geometry, crs: &str| {
                    if g.is_empty() { Ok(g) } else { to_wm(g, crs) }
                };
                Some(project(to_relatable_geometry(&a), crs_a).and_then(|a| {
                    Ok((a, project(to_relatable_geometry(&b), crs_b)?, spec))
                }))
            }
            _ => None,
        })
    }

    fn results_to_tf<'d>(
        results: impl Iterator<Item = Self::Return<'d>>,
        tf_encoding: &TypedFamilyEncodingRef,
    ) -> AResult<TypedFamilyArray> {
        tf_encoding.create_array_from_family(BooleanFamilyArray::new(transpose_results(
            results,
        )?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::constants::GEO_WKT_LITERAL;
    use crate::scalar::egenhofer::Egenhofer;
    use crate::scalar::region_connection_calc::RegionConnectionCalculus;
    use crate::scalar::simple_features::SimpleFeatures;
    use crate::test_utils::{create_default_encodings, literals};
    use datafusion::logical_expr::col;
    use datafusion::prelude::DataFrame;
    use geo::{GeometryCollection, LineString, Point};
    use rdf_fusion_common::vocab::xsd;

    const PARK: &str = "POLYGON ((0 0, 10 0, 10 10, 0 0))";

    /// Asserts whether the relation holds between an empty line string and an empty collection,
    /// and between an empty collection and a point.
    fn assert_relates_empty_geometries(
        op: impl GeoRelationOp,
        both_empty: bool,
        one_empty: bool,
    ) {
        let empty_line = Geometry::LineString(LineString::new(Vec::new()));
        let empty_collection = Geometry::GeometryCollection(GeometryCollection::empty());
        let point = Geometry::Point(Point::new(1.0, 2.0));
        assert_eq!(
            op.apply(&empty_line, &empty_collection).unwrap(),
            both_empty,
            "{op}"
        );
        assert_eq!(
            op.apply(&empty_collection, &point).unwrap(),
            one_empty,
            "{op}"
        );
    }

    #[test]
    fn equality_holds_for_empty_geometries() {
        assert_relates_empty_geometries(SimpleFeatures::Equals, true, false);
        assert_relates_empty_geometries(Egenhofer::Equals, true, false);
        assert_relates_empty_geometries(RegionConnectionCalculus::Eq, true, false);
        // The other relations follow the intersection matrix.
        assert_relates_empty_geometries(SimpleFeatures::Disjoint, true, true);
        assert_relates_empty_geometries(SimpleFeatures::Intersects, false, false);
        assert_relates_empty_geometries(SimpleFeatures::Within, false, false);
    }

    /// Asserts that the equality holds for geometries without a boundary, which the intersection
    /// matrix cannot match with `TFFFTFFFT`.
    fn assert_equates_geometries_without_boundary(op: impl GeoRelationOp) {
        let wkt = |value: &str| {
            to_relatable_geometry(&crate::encoding::parse_wkt(value).unwrap())
        };
        let pairs = [
            ("POINT (1 2)", "POINT (1 2)", true),
            ("POINT (1 2)", "MULTIPOINT ((1 2))", true),
            ("POINT (1 2)", "POINT (1 3)", false),
            (
                "MULTIPOINT ((1 2), (3 4))",
                "MULTIPOINT ((3 4), (1 2))",
                true,
            ),
            ("MULTIPOINT ((1 2), (3 4))", "POINT (1 2)", false),
            (
                "LINESTRING (0 0, 1 0, 1 1, 0 0)",
                "LINESTRING (0 0, 1 1, 1 0, 0 0)",
                true,
            ),
            (
                "LINESTRING (0 0, 1 0, 1 1, 0 0)",
                "LINESTRING (0 0, 1 0, 1 1)",
                false,
            ),
        ];
        for (lhs, rhs, expected) in pairs {
            assert_eq!(
                op.apply(&wkt(lhs), &wkt(rhs)).unwrap(),
                expected,
                "{op}({lhs}, {rhs})"
            );
        }
    }

    #[test]
    fn equality_holds_for_geometries_without_boundary() {
        assert_equates_geometries_without_boundary(SimpleFeatures::Equals);
        assert_equates_geometries_without_boundary(Egenhofer::Equals);
        assert_equates_geometries_without_boundary(RegionConnectionCalculus::Eq);
    }

    /// A relation by the spec string of equality that keeps the default [`GeoRelationOp::apply`].
    #[derive(Debug, Clone, PartialEq, Eq, Hash)]
    struct StrictEquals;

    impl Display for StrictEquals {
        fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
            f.write_str("strictEquals")
        }
    }

    impl GeoRelationOp for StrictEquals {
        fn get_specs(&self) -> &[&'static str] {
            &[EQUALS_SPEC]
        }
    }

    #[test]
    fn other_relations_match_the_spec_of_equality() {
        assert_relates_empty_geometries(StrictEquals, false, false);
        let wkt = |value: &str| {
            to_relatable_geometry(&crate::encoding::parse_wkt(value).unwrap())
        };
        let pairs = [
            ("POINT (1 2)", "POINT (1 2)", false),
            (
                "POLYGON ((0 0, 1 0, 1 1, 0 1, 0 0))",
                "POLYGON ((0 0, 1 0, 1 1, 0 1, 0 0))",
                true,
            ),
        ];
        for (lhs, rhs, expected) in pairs {
            assert_eq!(
                StrictEquals.apply(&wkt(lhs), &wkt(rhs)).unwrap(),
                expected,
                "{lhs}, {rhs}"
            );
        }
    }

    #[tokio::test]
    async fn test_relate() {
        let cases = [
            ("POINT EMPTY", "", "FFFFFFFF2", true),
            // Empty geometries are not reprojected, so their CRS may be unsupported.
            (
                "<http://www.opengis.net/def/crs/EPSG/0/2056> POINT EMPTY",
                "",
                "FFFFFFFF2",
                true,
            ),
            // The spec of equality is evaluated like `geof:sfEquals`.
            ("POINT (1 2)", "POINT (1 2)", "TFFFTFFFT", true),
            ("POINT (1 2)", "POINT (1 3)", "TFFFTFFFT", false),
            ("POINT EMPTY", "", "TFFFTFFFT", true),
            (
                "GEOMETRYCOLLECTION (POINT EMPTY, POINT (5 2))",
                "POINT (5 2)",
                "0FFFFFFF2",
                true,
            ),
            ("MULTIPOINT ((5 2), EMPTY)", PARK, "T*F**F***", true),
            ("MULTIPOINT ((5 20), EMPTY)", PARK, "T*F**F***", false),
        ];
        let encodings = create_default_encodings();
        let tf_encoding = Arc::clone(encodings.typed_family());
        let column = |values: Vec<(&str, &str)>| literals(&tf_encoding, &values);
        let input = DataFrame::from_columns(vec![
            (
                "lhs",
                column(cases.iter().map(|c| (c.0, GEO_WKT_LITERAL)).collect()),
            ),
            (
                "rhs",
                column(cases.iter().map(|c| (c.1, GEO_WKT_LITERAL)).collect()),
            ),
            (
                "spec",
                column(cases.iter().map(|c| (c.2, xsd::STRING.as_str())).collect()),
            ),
        ])
        .unwrap();

        let udf = geo_relate_udf(encodings);
        let batches = input
            .select([udf.call(vec![col("lhs"), col("rhs"), col("spec")])])
            .unwrap()
            .collect()
            .await
            .unwrap();
        let output =
            TypedFamilyArray::try_new(tf_encoding, Arc::clone(batches[0].column(0)))
                .unwrap()
                .as_plain_term_array()
                .unwrap();
        let parts = output.as_parts();
        for (i, (lhs, rhs, spec, expected)) in cases.into_iter().enumerate() {
            assert!(parts.struct_array.is_valid(i), "{lhs}, {rhs}");
            assert_eq!(
                parts.value.value(i),
                expected.to_string(),
                "relate({lhs}, {rhs}, {spec})"
            );
        }
    }
}
