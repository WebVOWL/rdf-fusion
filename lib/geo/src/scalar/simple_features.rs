use crate::{
    geo_modular_udf,
    scalar::relation::{GeoRelationOp, is_topologically_equal, matches_any_spec},
};
use geo::{CoordNum, GeoFloat, Geometry};
use rdf_fusion_common::DFResult;
use std::fmt::{Debug, Display, Formatter};

geo_modular_udf!(sf_contains_udf, SimpleFeatures::Contains);
geo_modular_udf!(sf_crosses_udf, SimpleFeatures::Crosses);
geo_modular_udf!(sf_disjoint_udf, SimpleFeatures::Disjoint);
geo_modular_udf!(sf_equals_udf, SimpleFeatures::Equals);
geo_modular_udf!(sf_intersects_udf, SimpleFeatures::Intersects);
geo_modular_udf!(sf_overlaps_udf, SimpleFeatures::Overlaps);
geo_modular_udf!(sf_touches_udf, SimpleFeatures::Touches);
geo_modular_udf!(sf_within_udf, SimpleFeatures::Within);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum SimpleFeatures {
    Contains,
    Crosses,
    Disjoint,
    Equals,
    Intersects,
    Overlaps,
    Touches,
    Within,
}

impl Display for SimpleFeatures {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            Self::Contains => "http://www.opengis.net/def/function/geosparql/sfContains",
            Self::Crosses => "http://www.opengis.net/def/function/geosparql/sfCrosses",
            Self::Disjoint => "http://www.opengis.net/def/function/geosparql/sfDisjoint",
            Self::Equals => "http://www.opengis.net/def/function/geosparql/sfEquals",
            Self::Intersects => {
                "http://www.opengis.net/def/function/geosparql/sfIntersects"
            }
            Self::Overlaps => "http://www.opengis.net/def/function/geosparql/sfOverlaps",
            Self::Touches => "http://www.opengis.net/def/function/geosparql/sfTouches",
            Self::Within => "http://www.opengis.net/def/function/geosparql/sfWithin",
        };
        f.write_str(name)
    }
}

impl GeoRelationOp for SimpleFeatures {
    fn evaluate<T: CoordNum + GeoFloat>(
        &self,
        lhs: &Geometry<T>,
        rhs: &Geometry<T>,
    ) -> DFResult<bool> {
        match self {
            Self::Equals => Ok(is_topologically_equal(lhs, rhs)),
            _ => matches_any_spec(lhs, rhs, self.get_specs()),
        }
    }

    fn get_specs(&self) -> &[&'static str] {
        match self {
            Self::Contains => &["T*****FF*"],
            Self::Crosses => &["0*T***T**", "T*T***T**"],
            Self::Disjoint => &["FF*FF****"],
            Self::Equals => &["TFFFTFFFT"],
            Self::Intersects => &["T********", "*T*******", "***T*****", "****T****"],
            Self::Overlaps => &["1*T***T**", "T*T***T**"],
            Self::Touches => &["FT*******", "F**T*****", "F***T****"],
            Self::Within => &["T*F**F***"],
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::constants::GEO_WKT_LITERAL;
    use crate::scalar::simple_features::SimpleFeatures;
    use crate::scalar::{
        sf_disjoint_udf, sf_equals_udf, sf_intersects_udf, sf_within_udf,
    };
    use crate::test_utils::{
        create_default_encodings, evaluate_binary_function_for_test, literals,
    };
    use datafusion::arrow::array::Array;
    use datafusion::logical_expr::ScalarUDF;
    use rdf_fusion_encoding::RdfFusionEncodings;
    use rdf_fusion_encoding::typed_family::TypedFamilyArray;
    use std::sync::Arc;

    const XSD_BOOLEAN: &str = "http://www.w3.org/2001/XMLSchema#boolean";
    const XSD_INTEGER: &str = "http://www.w3.org/2001/XMLSchema#integer";
    const PARK: &str = "POLYGON ((0 0, 10 0, 10 10, 0 0))";

    #[tokio::test]
    async fn test_sf_within() {
        let encodings = create_default_encodings();
        let tf_encoding = Arc::clone(encodings.typed_family());

        let lhs = literals(
            &tf_encoding,
            &[
                ("POINT (5 2)", GEO_WKT_LITERAL),
                ("POINT (10 20)", GEO_WKT_LITERAL),
                ("POINT (5 0)", GEO_WKT_LITERAL),
                ("POINT (5 2)", GEO_WKT_LITERAL),
                ("5", XSD_INTEGER),
            ],
        );
        let rhs = literals(
            &tf_encoding,
            &[
                (PARK, GEO_WKT_LITERAL),
                (PARK, GEO_WKT_LITERAL),
                (PARK, GEO_WKT_LITERAL),
                ("garbage", GEO_WKT_LITERAL),
                (PARK, GEO_WKT_LITERAL),
            ],
        );

        let udf = sf_within_udf(encodings);
        assert_eq!(udf.name(), SimpleFeatures::Within.to_string());

        let batches = evaluate_binary_function_for_test(lhs, rhs, udf)
            .collect()
            .await
            .unwrap();
        let output =
            TypedFamilyArray::try_new(tf_encoding, Arc::clone(batches[0].column(2)))
                .unwrap()
                .as_plain_term_array()
                .unwrap();
        let parts = output.as_parts();

        assert_eq!(parts.data_type.value(0), XSD_BOOLEAN);
        assert_eq!(parts.value.value(0), "true");
        assert_eq!(parts.value.value(1), "false");
        assert_eq!(parts.value.value(2), "false");
        assert!(parts.struct_array.is_null(3));
        assert!(parts.struct_array.is_null(4));
    }

    /// Creates the UDF of a relation.
    type RelationUdf = fn(RdfFusionEncodings) -> Arc<ScalarUDF>;

    /// Evaluates the relation for each pair of WKT literals.
    async fn relate(udf: RelationUdf, pairs: &[(&str, &str)]) -> Vec<String> {
        let encodings = create_default_encodings();
        let tf_encoding = Arc::clone(encodings.typed_family());
        let wkt = |values: Vec<&str>| {
            let values = values
                .into_iter()
                .map(|value| (value, GEO_WKT_LITERAL))
                .collect::<Vec<_>>();
            literals(&tf_encoding, &values)
        };
        let lhs = wkt(pairs.iter().map(|(lhs, _)| *lhs).collect());
        let rhs = wkt(pairs.iter().map(|(_, rhs)| *rhs).collect());

        let batches = evaluate_binary_function_for_test(lhs, rhs, udf(encodings))
            .collect()
            .await
            .unwrap();
        let output = TypedFamilyArray::try_new(
            Arc::clone(&tf_encoding),
            Arc::clone(batches[0].column(2)),
        )
        .unwrap()
        .as_plain_term_array()
        .unwrap();
        let parts = output.as_parts();
        (0..pairs.len())
            .map(|i| {
                assert_eq!(parts.data_type.value(i), XSD_BOOLEAN, "{:?}", pairs[i]);
                parts.value.value(i).to_owned()
            })
            .collect()
    }

    #[tokio::test]
    async fn test_relations_of_empty_geometries() {
        let pairs = [
            // The queries of requirement 13 (wkt-literal-empty) of the GeoSPARQL compliance
            // benchmark. An empty literal is an empty geometry.
            ("LINESTRING EMPTY", ""),
            ("POINT EMPTY", ""),
            ("POINT EMPTY", "GEOMETRYCOLLECTION (POINT EMPTY)"),
            ("POINT EMPTY", PARK),
            // Empty points are left out of the point set.
            ("MULTIPOINT ((5 2), EMPTY)", PARK),
        ];
        let expected: [(RelationUdf, [&str; 5]); 4] = [
            (sf_equals_udf, ["true", "true", "true", "false", "false"]),
            (sf_disjoint_udf, ["true", "true", "true", "true", "false"]),
            (
                sf_intersects_udf,
                ["false", "false", "false", "false", "true"],
            ),
            (sf_within_udf, ["false", "false", "false", "false", "true"]),
        ];
        for (udf, values) in expected {
            let name = udf(create_default_encodings()).name().to_owned();
            assert_eq!(relate(udf, &pairs).await, values, "{name}");
        }
    }
}
