use crate::plain_term::{PlainTermArray, PlainTermType};
use crate::typed_family::TypedFamilyId;
use crate::typed_family::families::{FamilyArray, TypeClaim, TypedFamily};
use datafusion::arrow::array::{
    Array, ArrayRef, BinaryArray, BooleanArray, GenericBinaryBuilder, StringArray,
};
use datafusion::arrow::datatypes::DataType;
use datafusion::arrow::error::ArrowError;
use geo_types::GeometryCollection;
use geoarrow::array::{
    GeoArrowArray, GeoArrowArrayAccessor, GeometryArray, GeometryBuilder,
};
use geoarrow::datatypes::{CoordType, GeometryType};
use geojson::GeoJson::{Feature, FeatureCollection, Geometry as GeoJsonGeometry};
use kml::Kml;
use rdf_fusion_common::{AResult, NamedNode};
use std::collections::BTreeSet;
use std::fmt::{Debug, Formatter};
use std::str::FromStr;
use std::sync::LazyLock;
use wkt::{ToWkt, Wkt};
/// geo:wktLiteral
pub const GEO_WKT_LITERAL: &str = "http://www.opengis.net/ont/geosparql#wktLiteral";

/// geo:geoJSONLiteral
pub const GEO_GEOJSON_LITERAL: &str =
    "http://www.opengis.net/ont/geosparql#geoJSONLiteral";

/// geo:kmlLiteral
pub const GEO_KML_LITERAL: &str = "http://www.opengis.net/ont/geosparql#kmlLiteral";

/// The default coordinate reference system (CRS84)
pub const CRS84: &str = "http://www.opengis.net/def/crs/OGC/1.3/CRS84";

/// Family for GeoSPARQL geometries of any type.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum GeometryFamily {}

/// The GeoArrow type of the family array.
static GEOMETRY_TYPE: LazyLock<GeometryType> =
    LazyLock::new(|| GeometryType::default().with_coord_type(CoordType::Separated));

static DATA_TYPE: LazyLock<DataType> = LazyLock::new(|| GEOMETRY_TYPE.data_type());

static CLAIM: LazyLock<TypeClaim> = LazyLock::new(|| {
    let mut types = BTreeSet::new();
    types.insert(NamedNode::new_unchecked(GEO_WKT_LITERAL));
    types.insert(NamedNode::new_unchecked(GEO_GEOJSON_LITERAL));
    types.insert(NamedNode::new_unchecked(GEO_KML_LITERAL));
    TypeClaim::Literal(types)
});

impl GeometryFamily {
    /// The GeoArrow type used for this family.
    pub fn geometry_type() -> &'static GeometryType {
        &GEOMETRY_TYPE
    }
}

impl TypedFamily for GeometryFamily {
    type Array = GeometryFamilyArray;

    const FAMILY_ID: TypedFamilyId = TypedFamilyId::Extension("rdf-fusion.geometry");

    fn data_type() -> &'static DataType {
        &DATA_TYPE
    }

    fn claim() -> &'static TypeClaim {
        &CLAIM
    }

    fn create_array_from_plain_term(array: &PlainTermArray) -> AResult<Self::Array> {
        validate_input(array)?;

        let parts = array.as_parts();
        let mut builder = GeometryBuilder::new(GEOMETRY_TYPE.clone());

        for i in 0..parts.struct_array.len() {
            let lexical = parts.value.value(i);
            let datatype = parts.data_type.value(i);
            let geometry = match datatype {
                GEO_WKT_LITERAL => parse_wkt(lexical),
                GEO_GEOJSON_LITERAL => parse_geojson(lexical),
                GEO_KML_LITERAL => parse_kml(lexical),
                _ => None,
            };
            match geometry {
                Some(geometry) => {
                    if builder.push_geometry(Some(&geometry)).is_err() {
                        builder.push_null();
                    }
                }
                None => builder.push_null(),
            }
        }

        let geometries = builder.finish();
        Ok(GeometryFamilyArray {
            array: geometries.to_array_ref(),
            geometries,
        })
    }
}

/// Error handing for input with terms not claimed by this family.
fn validate_input(array: &PlainTermArray) -> Result<(), ArrowError> {
    let parts = array.as_parts();
    for i in 0..parts.struct_array.len() {
        if parts.struct_array.is_null(i) {
            return Err(ArrowError::InvalidArgumentError(
                "Null value in PlainTermArray".to_string(),
            ));
        }
        let term_type = PlainTermType::try_from(parts.term_type.value(i))
            .map_err(|_| ArrowError::InvalidArgumentError("Invalid term type".into()))?;
        if term_type != PlainTermType::Literal {
            return Err(ArrowError::InvalidArgumentError(
                "Not a literal".to_string(),
            ));
        }
        let datatype = parts.data_type.value(i);
        if !CLAIM.is_responsible_for_datatype(datatype) {
            return Err(ArrowError::InvalidArgumentError(format!(
                "Wrong datatype: {datatype}"
            )));
        }
    }
    Ok(())
}

/// Only accepts the CRS84 coordinate reference system (need fix to support other coordinate systems)
pub fn parse_wkt(lexical: &str) -> Option<Wkt<f64>> {
    let mut s = lexical.trim();

    if let Some(rest) = s.strip_prefix('<') {
        let (iri, rest) = rest.split_once('>')?;
        if iri != CRS84 {
            return None;
        }
        s = rest.trim_start();
    }

    Wkt::from_str(s).ok()
}

/// Parses the lexical form of a `geo:geoJSONLiteral`.
///
/// GeoJSON geometries and features are converted to WKT.
/// Feature collections are converted to a WKT geometry collection.
pub fn parse_geojson(lexical: &str) -> Option<Wkt<f64>> {
    let geojson = lexical.parse::<geojson::GeoJson>().ok()?;

    let geometry = match geojson {
        GeoJsonGeometry(geometry) => geometry,
        Feature(feature) => feature.geometry?,
        FeatureCollection(collection) => {
            let geometries = collection
                .features
                .into_iter()
                .filter_map(|feature| feature.geometry)
                .map(|geometry| geometry.value.try_into().ok())
                .collect::<Option<Vec<geo_types::Geometry<f64>>>>()?;
            return Some(GeometryCollection(geometries).to_wkt());
        }
    };

    let geometry: geo_types::Geometry<f64> = geometry.value.try_into().ok()?;

    Some(geometry.to_wkt())
}

impl Debug for GeometryFamily {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(Self::FAMILY_ID.as_str())
    }
}

/// Parses the lexical form of a `geo:kmlLiteral`.
///
/// A single KML geometry keeps its original geometry type.
/// KML documents and folders containing multiple geometries are converted to a WKT geometry collection.
pub fn parse_kml(lexical: &str) -> Option<Wkt<f64>> {
    let kml: Kml<f64> = lexical.trim().parse().ok()?;
    let geometries: Vec<geo_types::Geometry<f64>> = kml.try_into().ok()?;

    match geometries.len() {
        0 => Some(GeometryCollection(Vec::new()).to_wkt()),
        1 => geometries
            .into_iter()
            .next()
            .map(|geometry| geometry.to_wkt()),
        _ => Some(GeometryCollection(geometries).to_wkt()),
    }
}

#[derive(Debug, Clone)]
pub struct GeometryFamilyArray {
    array: ArrayRef,
    geometries: GeometryArray,
}

impl GeometryFamilyArray {
    pub fn geometries(&self) -> &GeometryArray {
        &self.geometries
    }

    /// Turns geometries into WKT text
    pub fn wkt(&self, index: usize) -> Option<String> {
        let geometry = self.geometries.get(index).ok()??;
        let mut out = String::new();
        wkt::to_wkt::write_geometry(&mut out, &geometry).ok()?;
        Some(out)
    }
}

impl FamilyArray for GeometryFamilyArray {
    type Family = GeometryFamily;

    fn from_array_unchecked(array: ArrayRef) -> Self {
        let geometries = GeometryArray::try_from((array.as_ref(), GEOMETRY_TYPE.clone()))
            .expect("Array of the geometry family must be a GeoArrow geometry array");
        Self { array, geometries }
    }

    fn inner_ref(&self) -> &ArrayRef {
        &self.array
    }

    fn into_array_ref(self) -> ArrayRef {
        self.array
    }

    fn pretty_print(&self) -> Result<StringArray, ArrowError> {
        Ok((0..self.array.len()).map(|i| self.wkt(i)).collect())
    }

    fn effective_boolean_value(&self) -> Result<BooleanArray, ArrowError> {
        Ok(BooleanArray::new_null(self.array.len()))
    }

    fn literal_data_types(&self) -> Result<StringArray, ArrowError> {
        Ok((0..self.array.len())
            .map(|i| (!self.geometries.is_null(i)).then_some(GEO_WKT_LITERAL))
            .collect())
    }

    fn cast_to_plain_term_array(&self) -> Result<PlainTermArray, ArrowError> {
        let values = self.pretty_print()?;
        let datatypes = self.literal_data_types()?;
        let nulls = values.nulls().cloned();
        PlainTermArray::try_new_literals(
            values,
            datatypes,
            StringArray::new_null(self.array.len()),
            nulls,
        )
    }

    fn cast_to_sortable_bytes(&self) -> Result<BinaryArray, ArrowError> {
        let len = self.array.len();
        let mut builder = GenericBinaryBuilder::<i32>::with_capacity(len, len * 16);
        for i in 0..len {
            match self.wkt(i) {
                Some(wkt) => builder.append_value(wkt.as_bytes()),
                None => builder.append_null(),
            }
        }
        Ok(builder.finish())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use geo_traits::{CoordTrait, GeometryTrait, GeometryType as Kind, PointTrait};

    fn wkt_terms(values: &[&str]) -> PlainTermArray {
        PlainTermArray::try_new_literals(
            StringArray::from(values.to_vec()),
            StringArray::from(vec![GEO_WKT_LITERAL; values.len()]),
            StringArray::new_null(values.len()),
            None,
        )
        .unwrap()
    }

    fn geojson_terms(values: &[&str]) -> PlainTermArray {
        PlainTermArray::try_new_literals(
            StringArray::from(values.to_vec()),
            StringArray::from(vec![GEO_GEOJSON_LITERAL; values.len()]),
            StringArray::new_null(values.len()),
            None,
        )
        .unwrap()
    }

    fn same_wkt(actual: &str, expected: &str) -> bool {
        let strip = |s: &str| s.split_whitespace().collect::<String>();
        strip(actual) == strip(expected)
    }

    #[test]
    fn parses_wkt() {
        assert!(parse_wkt("POINT(10 20)").is_some());
        assert!(parse_wkt("POLYGON ((0 0, 10 0, 10 10, 0 0))").is_some());
        assert!(parse_wkt(&format!("<{CRS84}> POINT(1 2)")).is_some());
    }

    #[test]
    fn rejects_unsupported() {
        assert!(parse_wkt("POINT(a b)").is_none());
        assert!(parse_wkt("NOT WKT").is_none());
        assert!(
            parse_wkt("<http://www.opengis.net/def/crs/EPSG/0/4326> POINT(1 2)")
                .is_none()
        );
    }

    #[test]
    fn creates_mixed_geometry_array() {
        let array = GeometryFamily::create_array_from_plain_term(&wkt_terms(&[
            "POINT (10 20)",
            "POLYGON ((0 0, 10 0, 10 10, 0 0))",
            "LINESTRING (0 0, 1 1)",
            "garbage",
        ]))
        .unwrap();

        assert_eq!(array.inner_ref().data_type(), GeometryFamily::data_type());
        assert_eq!(array.geometries().len(), 4);

        let point = array.geometries().value(0).unwrap();
        let Kind::Point(point) = point.as_type() else {
            panic!("Expected a point");
        };
        let coord = point.coord().unwrap();
        assert_eq!((coord.x(), coord.y()), (10.0, 20.0));

        assert!(matches!(
            array.geometries().value(1).unwrap().as_type(),
            Kind::Polygon(_)
        ));
        assert!(matches!(
            array.geometries().value(2).unwrap().as_type(),
            Kind::LineString(_)
        ));
        assert!(array.geometries().is_null(3));
        assert_eq!(array.null_buffer().null_count(), 1);
    }

    #[test]
    fn survives_from_array_unchecked() {
        let array =
            GeometryFamily::create_array_from_plain_term(&wkt_terms(&["POINT (1 2)"]))
                .unwrap();

        let rebuilt = GeometryFamilyArray::from_array_unchecked(array.into_array_ref());
        assert!(same_wkt(&rebuilt.wkt(0).unwrap(), "POINT (1 2)"));
    }

    #[test]
    fn rejects_foreign_datatype() {
        let input = PlainTermArray::try_new_literals(
            StringArray::from(vec!["1"]),
            StringArray::from(vec!["http://www.w3.org/2001/XMLSchema#integer"]),
            StringArray::new_null(1),
            None,
        )
        .unwrap();
        assert!(GeometryFamily::create_array_from_plain_term(&input).is_err());
    }

    #[test]
    fn roundtrips_to_plain_terms() {
        let array = GeometryFamily::create_array_from_plain_term(&wkt_terms(&[
            "Point(10.0 20)",
            "POLYGON ((0 0, 10 0, 10 10, 0 0))",
            "garbage",
        ]))
        .unwrap();
        let plain = array.cast_to_plain_term_array().unwrap();
        let parts = plain.as_parts();

        assert!(same_wkt(parts.value.value(0), "POINT (10 20)"));
        assert!(same_wkt(
            parts.value.value(1),
            "POLYGON ((0 0, 10 0, 10 10, 0 0))"
        ));
        assert_eq!(parts.data_type.value(0), GEO_WKT_LITERAL);
        assert!(parts.struct_array.is_null(2));
    }

    #[test]
    fn parses_geojson_point() {
        let geometry =
            parse_geojson(r#"{"type":"Point","coordinates":[10,20]}"#).unwrap();
        assert!(same_wkt(&geometry.to_string(), "POINT (10 20)"));
    }

    #[test]
    fn rejects_invalid_geojson() {
        assert!(parse_geojson("not JSON").is_none());
    }

    #[test]
    fn parses_geojson_feature_collection_as_geometry_collection() {
        let geometry = parse_geojson(
            r#"{
                "type": "FeatureCollection",
                "features": [
                    {
                        "type": "Feature",
                        "properties": {"name": "Alice"},
                        "geometry": {
                            "type": "Point",
                            "coordinates": [10, 20]
                        }
                    },
                    {
                        "type": "Feature",
                        "properties": {"name": "Bob"},
                        "geometry": {
                            "type": "Point",
                            "coordinates": [5, 2]
                        }
                    }
                ]
            }"#,
        )
        .unwrap();

        assert!(same_wkt(
            &geometry.to_string(),
            "GEOMETRYCOLLECTION(POINT(10 20), POINT(5 2))"
        ));
    }

    #[test]
    fn parses_empty_geojson_feature_collection_as_empty_geometry_collection() {
        let geometry =
            parse_geojson(r#"{"type":"FeatureCollection","features":[]}"#).unwrap();

        assert_eq!(geometry.to_string(), "GEOMETRYCOLLECTION EMPTY");
    }

    #[test]
    fn converts_geojson_to_wkt_literal() {
        let array = GeometryFamily::create_array_from_plain_term(&geojson_terms(&[
            r#"{"type":"Point","coordinates":[10,20]}"#,
        ]))
        .unwrap();
        let plain = array.cast_to_plain_term_array().unwrap();
        let parts = plain.as_parts();

        assert!(same_wkt(parts.value.value(0), "POINT (10 20)"));
        assert_eq!(parts.data_type.value(0), GEO_WKT_LITERAL);
    }
    #[test]
    fn parses_geojson_geometry_collection() {
        let geometry = parse_geojson(
            r#"{
                "type": "GeometryCollection",
                "geometries": [
                    {
                        "type": "Point",
                        "coordinates": [10, 20]
                    },
                    {
                        "type": "LineString",
                        "coordinates": [[0, 0], [1, 1]]
                    }
                ]
            }"#,
        )
        .unwrap();

        let wkt = geometry.to_string();
        assert!(wkt.starts_with("GEOMETRYCOLLECTION"));
        assert!(wkt.contains("POINT"));
        assert!(wkt.contains("LINESTRING"));
    }

    #[test]
    fn parses_kml_point() {
        let geometry = parse_kml(
            r#"
            <Point>
                <coordinates>10,20,0</coordinates>
            </Point>
            "#,
        )
        .unwrap();
        assert!(same_wkt(&geometry.to_string(), "POINT (10 20)"));
    }

    #[test]
    fn rejects_invalid_kml() {
        assert!(parse_kml("not XML").is_none());
    }

    #[test]
    fn parses_kml_polygon() {
        let geometry = parse_kml(
            r#"
            <Polygon>
                <outerBoundaryIs>
                    <LinearRing>
                        <coordinates>
                            0,0,0
                            10,0,0
                            10,10,0
                            0,0,0
                        </coordinates>
                    </LinearRing>
                </outerBoundaryIs>
            </Polygon>
            "#,
        )
        .unwrap();

        assert!(same_wkt(
            &geometry.to_string(),
            "POLYGON ((0 0, 10 0, 10 10, 0 0))"
        ));
    }

    #[test]
    fn parses_kml_document_as_geometry_point() {
        let geometry = parse_kml(
            r#"
            <Document>
                <Placemark>
                    <Point>
                        <coordinates>10,20,0</coordinates>
                    </Point>
                </Placemark>
            </Document>
            "#,
        )
        .unwrap();
        assert!(same_wkt(&geometry.to_string(), "POINT (10 20)"));
    }

    #[test]
    fn parses_kml_document_with_folder_as_geometry_collection() {
        let geometry = parse_kml(
            r#"
            <Document>
                <Placemark>
                    <name>document point</name>
                    <Point>
                        <coordinates>10,20,0</coordinates>
                    </Point>
                </Placemark>
                <Folder>
                    <name>Places</name>
                    <Placemark>
                        <name>folder point 1</name>
                        <Point>
                            <coordinates>5,2,0</coordinates>
                        </Point>
                    </Placemark>
                    <Placemark>
                        <name>folder point 2</name>
                        <Point>
                            <coordinates>8,4,0</coordinates>
                        </Point>
                    </Placemark>
                </Folder>
            </Document>
            "#,
        )
        .unwrap();

        assert!(same_wkt(
            &geometry.to_string(),
            "GEOMETRYCOLLECTION(POINT(10 20), POINT(5 2), POINT(8 4))"
        ));
    }
}
