use datafusion::scalar::ScalarValue;
use geoarrow::array::GeometryArray;
use rdf_fusion_common::DFResult;
use rdf_fusion_encoding::{
    EncodingScalar,
    typed_family::{
        FamilyArray, GeometryFamily, GeometryFamilyArray, TypedFamilyEncodingRef,
    },
};

pub mod spatial;

fn create_scalar_from_geometry_array(
    arr: GeometryArray,
    encoding: &TypedFamilyEncodingRef,
) -> DFResult<ScalarValue> {
    let family: GeometryFamilyArray = arr.into();
    let s = ScalarValue::try_from_array(&family.into_array_ref(), 0)?;
    let p = encoding
        .create_scalar_from_family::<GeometryFamily>(s)?
        .into_scalar_value();
    Ok(p)
}
