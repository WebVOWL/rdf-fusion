use datafusion::common::exec_err;
use rdf_fusion_common::DFResult;
use uom::si::area;
use uom::si::f64::{Area, Length};
use uom::si::length;

use std::f64::consts::PI;

/*
UoM-conversions are required as follows,
assuming meters/square meters are the default units:
|------------------|---------------|---------------|
|     Function     |   Quantity    |    In/Out     |
|------------------|---------------|---------------|
|   geof:area      |   area        |   output      |
|   geof:buffer    |   distance    |   input       |
|   geof:distance  |   distance    |   output      |
|   geof:length    |   distance    |   output      |
|   geof:perimeter |   distance    |   output      |
|------------------|---------------|---------------|
Note:
Some CRSs may express distances as angles,
e.g. the angle formed by two points on the surface of the Earth and the center.
Angles are a different quantity from distances and conversion depends on the involved CRSs
and/or the spatial position of the measured distance.
For that reason, we disregard quantity-conversions. For now, at least.
*/

/// Returns the name of the OGC unit that `uom` identifies. The identifiers are those of Apache
/// Jena's GeoSPARQL implementation (the OGC units of GeoSPARQL and the EPSG units) and the
/// abbreviations of GDAL, which are case-insensitive. Like in GDAL and aviation data, `nm` is a
/// nautical mile, although it is a nanometre in UCUM.
fn unit_name(uom: &str) -> Option<&str> {
    if let Some(name) = uom.strip_prefix("http://www.opengis.net/def/uom/OGC/1.0/") {
        return Some(name);
    }

    let epsg_code = uom
        .strip_prefix("urn:ogc:def:uom:EPSG::")
        .or_else(|| uom.strip_prefix("http://www.opengis.net/def/uom/EPSG/0/"));
    let name = match epsg_code {
        Some("9001") => "metre",
        Some("9036") => "kilometre",
        Some("1033") => "centimetre",
        Some("1025") => "millimetre",
        Some("9093") => "statuteMile",
        Some("9096") => "yard",
        Some("9002") => "foot",
        Some("9003") => "surveyFootUS",
        Some("9030") => "nauticalMile",
        Some("9102") => "degree",
        Some("9103") => "minute",
        Some("9104") => "second",
        Some("9105") => "grad",
        Some("9101") => "radian",
        Some("9109") => "microRadian",
        Some(_) => return None,
        None => {
            const ABBREVIATIONS: [(&str, &str); 7] = [
                ("m", "metre"),
                ("km", "kilometre"),
                ("mi", "statuteMile"),
                ("ft", "foot"),
                ("nm", "nauticalMile"),
                ("[nmi_i]", "nauticalMile"),
                ("deg", "degree"),
            ];
            ABBREVIATIONS
                .into_iter()
                .find(|(abbreviation, _)| uom.eq_ignore_ascii_case(abbreviation))?
                .1
        }
    };
    Some(name)
}

/// The size of a unit of length or angle.
pub(crate) enum UnitSize {
    Metres(f64),
    Degrees(f64),
}

/// Returns the size of one OGC or EPSG unit (see [`unit_name`]) in metres or degrees.
pub(crate) fn unit_size(uom: &str) -> Option<UnitSize> {
    let size = match unit_name(uom)? {
        "metre" | "meter" => UnitSize::Metres(1.0),
        "kilometre" | "kilometer" => UnitSize::Metres(1000.0),
        "centimetre" | "centimeter" => UnitSize::Metres(0.01),
        "millimetre" | "millimeter" => UnitSize::Metres(0.001),
        "mile" | "statuteMile" => UnitSize::Metres(1609.344),
        "yard" => UnitSize::Metres(0.9144),
        "foot" => UnitSize::Metres(0.3048),
        "inch" => UnitSize::Metres(0.0254),
        "surveyFootUS" => UnitSize::Metres(1200.0 / 3937.0),
        "nauticalMile" => UnitSize::Metres(1852.0),
        "degree" => UnitSize::Degrees(1.0),
        "minute" => UnitSize::Degrees(1.0 / 60.0),
        "second" => UnitSize::Degrees(1.0 / 3600.0),
        "grad" => UnitSize::Degrees(0.9),
        "radian" => UnitSize::Degrees(180.0 / PI),
        "microRadian" => UnitSize::Degrees(180.0 / PI * 1e-6),
        _ => return None,
    };
    Some(size)
}

/// Supports almost all of the units found at <http://qudt.org/vocab/quantitykind/Length>.
pub fn length_to_uom(l: Length, iri: &str) -> DFResult<f64> {
    Ok(match iri {
        "http://qudt.org/vocab/unit/ANGSTROM" => l.get::<length::angstrom>(),
        "http://qudt.org/vocab/unit/AU" => l.get::<length::astronomical_unit>(),
        "http://qudt.org/vocab/unit/CHAIN" => l.get::<length::chain>(),
        "http://qudt.org/vocab/unit/CHAIN_US" => l.get::<length::foot_survey>() / 66.,
        "http://qudt.org/vocab/unit/CentiM" => l.get::<length::centimeter>(),
        "http://qudt.org/vocab/unit/DecaM" => l.get::<length::decameter>(),
        "http://qudt.org/vocab/unit/DeciM" => l.get::<length::decimeter>(),
        "http://qudt.org/vocab/unit/FATH" => l.get::<length::fathom>(),
        "http://qudt.org/vocab/unit/FM" => l.get::<length::fermi>(),
        "http://qudt.org/vocab/unit/FT" => l.get::<length::foot>(),
        "http://qudt.org/vocab/unit/FT_US" => l.get::<length::foot_survey>(),
        "http://qudt.org/vocab/unit/FUR" => l.get::<length::yard>() / 220.,
        "http://qudt.org/vocab/unit/FemtoM" => l.get::<length::femtometer>(),
        "http://qudt.org/vocab/unit/HectoM" => l.get::<length::hectometer>(),
        "http://qudt.org/vocab/unit/IN" => l.get::<length::inch>(),
        "http://qudt.org/vocab/unit/KiloM" => l.get::<length::kilometer>(),
        "http://qudt.org/vocab/unit/LY" => l.get::<length::light_year>(),
        "http://qudt.org/vocab/unit/M" => l.get::<length::meter>(),
        "http://qudt.org/vocab/unit/MI" => l.get::<length::mile>(),
        "http://qudt.org/vocab/unit/MI_N" => l.get::<length::nautical_mile>(),
        "http://qudt.org/vocab/unit/MI_UK" => l.get::<length::mile>(),
        "http://qudt.org/vocab/unit/MI_US" => l.get::<length::mile_survey>(),
        "http://qudt.org/vocab/unit/MicroIN" => l.get::<length::microinch>(),
        "http://qudt.org/vocab/unit/MicroM" => l.get::<length::micrometer>(),
        "http://qudt.org/vocab/unit/MilLength" => l.get::<length::mil>(),
        "http://qudt.org/vocab/unit/MilliIN" => l.get::<length::inch>() * 1000.,
        "http://qudt.org/vocab/unit/MilliM" => l.get::<length::millimeter>(),
        "http://qudt.org/vocab/unit/NanoM" => l.get::<length::nanometer>(),
        "http://qudt.org/vocab/unit/PARSEC" => l.get::<length::parsec>(),
        "http://qudt.org/vocab/unit/PCA" => l.get::<length::pica_computer>(),
        "http://qudt.org/vocab/unit/PT" => l.get::<length::point_computer>(),
        "http://qudt.org/vocab/unit/PicoM" => l.get::<length::picometer>(),
        "http://qudt.org/vocab/unit/ROD" => l.get::<length::rod>(),
        "http://qudt.org/vocab/unit/YD" => l.get::<length::yard>(),
        "http://qudt.org/vocab/unit/ZOLL" => l.get::<length::inch>(),
        _ => unsupported_length_unit(iri)?,
    })
}

/// Supports the same units as [`length_to_uom`].
pub fn as_length(value: f64, iri: &str) -> DFResult<Length> {
    Ok(match iri {
        "http://qudt.org/vocab/unit/ANGSTROM" => Length::new::<length::angstrom>(value),
        "http://qudt.org/vocab/unit/AU" => {
            Length::new::<length::astronomical_unit>(value)
        }
        "http://qudt.org/vocab/unit/CHAIN" => Length::new::<length::chain>(value),
        "http://qudt.org/vocab/unit/CHAIN_US" => {
            Length::new::<length::foot_survey>(value * 66.)
        }
        "http://qudt.org/vocab/unit/CentiM" => Length::new::<length::centimeter>(value),
        "http://qudt.org/vocab/unit/DecaM" => Length::new::<length::decameter>(value),
        "http://qudt.org/vocab/unit/DeciM" => Length::new::<length::decimeter>(value),
        "http://qudt.org/vocab/unit/FATH" => Length::new::<length::fathom>(value),
        "http://qudt.org/vocab/unit/FM" => Length::new::<length::fermi>(value),
        "http://qudt.org/vocab/unit/FT" => Length::new::<length::foot>(value),
        "http://qudt.org/vocab/unit/FT_US" => Length::new::<length::foot_survey>(value),
        "http://qudt.org/vocab/unit/FUR" => Length::new::<length::yard>(value * 220.),
        "http://qudt.org/vocab/unit/FemtoM" => Length::new::<length::femtometer>(value),
        "http://qudt.org/vocab/unit/HectoM" => Length::new::<length::hectometer>(value),
        "http://qudt.org/vocab/unit/IN" => Length::new::<length::inch>(value),
        "http://qudt.org/vocab/unit/KiloM" => Length::new::<length::kilometer>(value),
        "http://qudt.org/vocab/unit/LY" => Length::new::<length::light_year>(value),
        "http://qudt.org/vocab/unit/M" => Length::new::<length::meter>(value),
        "http://qudt.org/vocab/unit/MI" => Length::new::<length::mile>(value),
        "http://qudt.org/vocab/unit/MI_N" => Length::new::<length::nautical_mile>(value),
        "http://qudt.org/vocab/unit/MI_UK" => Length::new::<length::mile>(value),
        "http://qudt.org/vocab/unit/MI_US" => Length::new::<length::mile_survey>(value),
        "http://qudt.org/vocab/unit/MicroIN" => Length::new::<length::microinch>(value),
        "http://qudt.org/vocab/unit/MicroM" => Length::new::<length::micrometer>(value),
        "http://qudt.org/vocab/unit/MilLength" => Length::new::<length::mil>(value),
        "http://qudt.org/vocab/unit/MilliIN" => {
            Length::new::<length::inch>(value * 0.001)
        }
        "http://qudt.org/vocab/unit/MilliM" => Length::new::<length::millimeter>(value),
        "http://qudt.org/vocab/unit/NanoM" => Length::new::<length::nanometer>(value),
        "http://qudt.org/vocab/unit/PARSEC" => Length::new::<length::parsec>(value),
        "http://qudt.org/vocab/unit/PCA" => Length::new::<length::pica_computer>(value),
        "http://qudt.org/vocab/unit/PT" => Length::new::<length::point_computer>(value),
        "http://qudt.org/vocab/unit/PicoM" => Length::new::<length::picometer>(value),
        "http://qudt.org/vocab/unit/ROD" => Length::new::<length::rod>(value),
        "http://qudt.org/vocab/unit/YD" => Length::new::<length::yard>(value),
        "http://qudt.org/vocab/unit/ZOLL" => Length::new::<length::inch>(value),
        _ => unsupported_length_unit(iri)?,
    })
}

/// Returns the error for `iri`, which is not one of the units of length that
/// [`length_to_uom`] supports.
fn unsupported_length_unit<T>(iri: &str) -> DFResult<T> {
    // TODO: Support the OGC and EPSG units of length (see [`unit_size`]), e.g., `uom:metre`, once
    // lengths are measured on the ground instead of in Web Mercator, whose units are metres only
    // at the equator.
    if unit_size(iri).is_some() {
        exec_err!("Unsupported UoM in Web Mercator: {iri}")
    } else {
        exec_err!("Unrecognized UoM: {iri}")
    }
}

/// Supports almost all of the units found at <http://qudt.org/vocab/quantitykind/Area>
pub fn area_to_uom(a: Area, iri: &str) -> DFResult<f64> {
    Ok(match iri {
        "http://qudt.org/vocab/unit/AC" => a.get::<area::acre>(),
        "http://qudt.org/vocab/unit/ARE" => a.get::<area::are>(),
        "http://qudt.org/vocab/unit/BARN" => a.get::<area::barn>(),
        "http://qudt.org/vocab/unit/CentiM2" => a.get::<area::square_centimeter>(),
        "http://qudt.org/vocab/unit/DecaARE" => a.get::<area::are>() * 0.1,
        "http://qudt.org/vocab/unit/DeciM2" => a.get::<area::square_decimeter>(),
        "http://qudt.org/vocab/unit/FT2" => a.get::<area::square_foot>(),
        "http://qudt.org/vocab/unit/HA" => a.get::<area::hectare>(),
        "http://qudt.org/vocab/unit/IN2" => a.get::<area::square_inch>(),
        "http://qudt.org/vocab/unit/KiloM2" => a.get::<area::square_kilometer>(),
        "http://qudt.org/vocab/unit/KiloMIL_Circ" => {
            a.get::<area::circular_mil>() * 0.001
        }
        "http://qudt.org/vocab/unit/M2" => a.get::<area::square_meter>(),
        "http://qudt.org/vocab/unit/MI2" => a.get::<area::square_mile>(),
        "http://qudt.org/vocab/unit/MIL_Circ" => a.get::<area::circular_mil>(),
        "http://qudt.org/vocab/unit/MI_US2" => a.get::<area::square_mile>() * 1.000004,
        "http://qudt.org/vocab/unit/MicroM2" => a.get::<area::square_micrometer>(),
        "http://qudt.org/vocab/unit/MilliM2" => a.get::<area::square_millimeter>(),
        "http://qudt.org/vocab/unit/NanoM2" => a.get::<area::square_nanometer>(),
        "http://qudt.org/vocab/unit/YD2" => a.get::<area::square_yard>(),
        _ => exec_err!("Unrecognized UoM: {iri}")?,
    })
}

pub fn meters_to_uom(value: f64, iri: &str) -> DFResult<f64> {
    length_to_uom(Length::new::<length::meter>(value), iri)
}
pub fn square_meters_to_uom(value: f64, iri: &str) -> DFResult<f64> {
    area_to_uom(Area::new::<area::square_meter>(value), iri)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_ogc_and_epsg_units() {
        for iri in [
            "http://www.opengis.net/def/uom/OGC/1.0/metre",
            "http://www.opengis.net/def/uom/OGC/1.0/kilometre",
            "http://www.opengis.net/def/uom/EPSG/0/9001",
            // Angles are not lengths.
            "http://www.opengis.net/def/uom/OGC/1.0/degree",
        ] {
            let error = meters_to_uom(1.0, iri).unwrap_err().to_string();
            assert!(error.contains("Unsupported UoM"), "{error}");
            let error = as_length(1.0, iri).unwrap_err().to_string();
            assert!(error.contains("Unsupported UoM"), "{error}");
        }
        let error = meters_to_uom(1.0, "http://example.com/unit")
            .unwrap_err()
            .to_string();
        assert!(error.contains("Unrecognized UoM"), "{error}");
        assert_eq!(
            meters_to_uom(1500.0, "http://qudt.org/vocab/unit/KiloM").unwrap(),
            1.5
        );
    }
}
