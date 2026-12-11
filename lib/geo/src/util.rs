use datafusion::{arrow::array::StringArray, scalar::ScalarValue};
use geoarrow::array::GeometryArray;
use rdf_fusion_common::DFResult;
use rdf_fusion_encoding::{
    EncodingScalar,
    typed_family::{FamilyArray, TypedFamilyEncodingRef},
};

use crate::encoding::{GeometryFamily, GeometryFamilyArray};

pub mod functions;
pub mod modular_helpers;
pub mod projections;
pub(crate) mod uom;
pub(crate) mod welzl;

/// Returns `gs` as a [`ScalarValue`], preserving the coordinate reference system of the geometry.
pub(crate) fn create_scalar_from_geometry_array(
    gs: GeometryArray,
    crss: StringArray,
    encoding: &TypedFamilyEncodingRef,
) -> DFResult<ScalarValue> {
    let family: GeometryFamilyArray = (gs, crss).into();
    let s = ScalarValue::try_from_array(&family.into_array_ref(), 0)?;
    let p = encoding
        .create_scalar_from_family::<GeometryFamily>(s)?
        .into_scalar_value();
    Ok(p)
}
