use datafusion::arrow::array::StringArray;
use geo::Geometry;
use geo_traits::to_geo::ToGeoGeometry;
use geoarrow::array::GeoArrowArrayAccessor;
use itertools::izip;
use rdf_fusion_common::vocab::xsd;
use rdf_fusion_common::{AResult, DFResult};
use rdf_fusion_encoding::typed_family::{
    DowncastTypedFamilyArray, FamilyArray, TypedFamily, TypedFamilyArray,
    TypedFamilyEncodingRef, UnknownFamilyArray,
};
use std::fmt::{Debug, Display, Formatter};

use std::sync::Arc;

use crate::encoding::{GeometryFamily, GeometryFamilyArray};
use crate::scalar::modular::ModularUDFImpl;
use crate::scalar::non_topological::NonTopological;
use crate::util::functions::results_to_geo_family_arr;
use crate::util::projections::{iri_to_proj, transform_crs};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Transform;

impl Display for Transform {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(&NonTopological::Transform.to_string())
    }
}

impl ModularUDFImpl for Transform {
    const ARITY: usize = 2;
    type DowncastArgs = (GeometryFamilyArray, StringArray);
    type Args<'a> = Option<(Geometry, &'a str, &'a str)>;
    type Return<'b> = Option<DFResult<(Geometry, &'b str)>>;

    fn get_closure<'c>(&self) -> impl Fn(Self::Args<'c>) -> Self::Return<'c> {
        |args| {
            args.map(|(g, crs_from, crs_to)| {
                transform_crs(g, iri_to_proj(crs_from)?, iri_to_proj(crs_to)?)
                    .map(|g| (g, crs_to))
            })
        }
    }

    fn results_to_tf<'d>(
        results: impl Iterator<Item = Self::Return<'d>>,
        tf_encoding: &TypedFamilyEncodingRef,
    ) -> AResult<TypedFamilyArray> {
        // The geometries are already in the target CRS, so they are not projected from
        // Web Mercator. A transformation that is not possible (e.g., to an unsupported
        // CRS) raises an error, which leaves only its own result unbound instead of
        // failing the query.
        let results = results.map(|result| result.and_then(Result::ok)).collect();
        results_to_geo_family_arr(results, tf_encoding)
    }

    fn get_downcast_args(
        downcasts: Vec<DowncastTypedFamilyArray>,
    ) -> Option<Self::DowncastArgs> {
        match (&downcasts[0], &downcasts[1]) {
            (
                DowncastTypedFamilyArray::Extension(GeometryFamily::FAMILY_ID, lhs_array),
                DowncastTypedFamilyArray::Iri(iris),
            ) => Some((
                GeometryFamilyArray::from_array_unchecked(Arc::clone(lhs_array)),
                iris.inner().clone(),
            )),
            // The standard types the target as an `xsd:anyURI` (e.g., the result of
            // geof:getSRID), which is an unknown literal.
            (
                DowncastTypedFamilyArray::Extension(GeometryFamily::FAMILY_ID, lhs_array),
                DowncastTypedFamilyArray::Unknown(literals),
            ) => Some((
                GeometryFamilyArray::from_array_unchecked(Arc::clone(lhs_array)),
                any_uri_values(literals),
            )),
            _ => None,
        }
    }

    fn make_args(
        downcast_args: &Self::DowncastArgs,
    ) -> impl Iterator<Item = Self::Args<'_>> {
        let (geo_family_arr, iris) = downcast_args;
        izip!(
            geo_family_arr.geometries().iter(),
            geo_family_arr.crs_iter(),
            iris.iter()
        )
        .map(|p| match p {
            (Some(Ok(g)), crs_from, Some(crs_to)) => {
                Some((g.try_to_geometry()?, crs_from, crs_to))
            }
            _ => None,
        })
    }
}

/// Returns the values of the `xsd:anyURI` literals, and null for other literals.
fn any_uri_values(literals: &UnknownFamilyArray) -> StringArray {
    let any_uri = Some(xsd::ANY_URI.as_str());
    literals
        .values()
        .iter()
        .zip(literals.data_types().iter())
        .map(|(value, datatype)| value.filter(|_| datatype == any_uri))
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::constants::GEO_WKT_LITERAL;
    use crate::constants::crs::CRS84;
    use crate::scalar::non_topological::geo_transform_udf;
    use crate::test_utils::{
        create_default_encodings, evaluate_binary_function_for_test,
    };
    use datafusion::arrow::array::{Array, ArrayRef, StringArray};
    use rdf_fusion_encoding::EncodingArray;
    use rdf_fusion_encoding::plain_term::PlainTermArray;
    use rdf_fusion_encoding::typed_family::{TypedFamilyArray, TypedFamilyEncodingRef};
    use std::sync::Arc;

    pub const GEOF_TRANSFORM: &str =
        "http://www.opengis.net/def/function/geosparql/transform";
    const XSD_ANY_URI: &str = "http://www.w3.org/2001/XMLSchema#anyURI";
    const EPSG_4326: &str = "http://www.opengis.net/def/crs/EPSG/0/4326";
    const EPSG_25832: &str = "http://www.opengis.net/def/crs/EPSG/0/25832";

    fn literals(encoding: &TypedFamilyEncodingRef, values: &[(&str, &str)]) -> ArrayRef {
        let input = PlainTermArray::try_new_literals(
            StringArray::from(values.iter().map(|(v, _)| *v).collect::<Vec<_>>()),
            StringArray::from(values.iter().map(|(_, d)| *d).collect::<Vec<_>>()),
            StringArray::new_null(values.len()),
            None,
        )
        .unwrap();
        encoding
            .cast_from_plain_term_array(&input)
            .unwrap()
            .into_array_ref()
    }

    fn parse_point(lexical: &str) -> (Option<&str>, f64, f64) {
        let (crs, wkt) = match lexical.strip_prefix('<') {
            Some(rest) => {
                let (crs, wkt) = rest.split_once('>').unwrap();
                (Some(crs), wkt)
            }
            None => (None, lexical),
        };
        let coords = wkt
            .trim()
            .trim_start_matches("POINT")
            .trim()
            .trim_start_matches('(')
            .trim_end_matches(')');
        let mut coords = coords.split_whitespace().map(|c| c.parse::<f64>().unwrap());
        (crs, coords.next().unwrap(), coords.next().unwrap())
    }

    #[tokio::test]
    async fn test_transform() {
        let encodings = create_default_encodings();
        let tf_encoding = Arc::clone(encodings.typed_family());

        let geometries = literals(
            &tf_encoding,
            &[
                ("POINT (12.57 55.68)", GEO_WKT_LITERAL),
                ("POINT (9 0)", GEO_WKT_LITERAL),
                (&format!("<{EPSG_25832}> POINT (500000 0)"), GEO_WKT_LITERAL),
                ("POINT (9 0)", GEO_WKT_LITERAL),
                ("POINT (9 0)", GEO_WKT_LITERAL),
            ],
        );
        let targets = literals(
            &tf_encoding,
            &[
                (EPSG_4326, XSD_ANY_URI),
                (EPSG_25832, XSD_ANY_URI),
                (CRS84, XSD_ANY_URI),
                ("http://example.com/unknown-crs", XSD_ANY_URI),
                ("5", "http://www.w3.org/2001/XMLSchema#integer"),
            ],
        );

        let udf = geo_transform_udf(encodings);
        assert_eq!(udf.name(), GEOF_TRANSFORM);
        let batches = evaluate_binary_function_for_test(geometries, targets, udf)
            .collect()
            .await
            .unwrap();
        let output =
            TypedFamilyArray::try_new(tf_encoding, Arc::clone(batches[0].column(2)))
                .unwrap()
                .as_plain_term_array()
                .unwrap();
        let parts = output.as_parts();

        let close = |a: f64, b: f64, tolerance: f64| (a - b).abs() < tolerance;

        assert_eq!(parts.data_type.value(0), GEO_WKT_LITERAL);
        let (crs, x, y) = parse_point(parts.value.value(0));
        assert_eq!(crs, Some(EPSG_4326));
        assert!(close(x, 55.68, 1e-9) && close(y, 12.57, 1e-9), "{x} {y}");

        let (crs, x, y) = parse_point(parts.value.value(1));
        assert_eq!(crs, Some(EPSG_25832));
        assert!(close(x, 500_000.0, 1e-3) && close(y, 0.0, 1e-3), "{x} {y}");

        // The target CRS is written explicitly, also for CRS84.
        let (crs, x, y) = parse_point(parts.value.value(2));
        assert_eq!(crs, Some(CRS84));
        assert!(close(x, 9.0, 1e-9) && close(y, 0.0, 1e-9), "{x} {y}");

        assert!(parts.struct_array.is_null(3));
        assert!(parts.struct_array.is_null(4));
    }
}
