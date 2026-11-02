use super::CRS84;
use geo::{Coord, Geometry, MapCoords};
use proj4rs::proj::Proj;
use proj4rs::transform::transform;
use std::collections::HashMap;

const EPSG_PREFIX: &str = "http://www.opengis.net/def/crs/EPSG/0/";

#[derive(Debug, Clone)]
pub struct Crs {
    proj: Proj,
    axis: AxisOrder,
}

impl Crs {
    pub fn from_iri(iri: &str) -> Option<Self> {
        let (proj_string, axis) = if iri == CRS84 {
            (
                "+proj=longlat +datum=WGS84 +no_defs".to_owned(),
                AxisOrder::EastNorth,
            )
        } else {
            let code = iri.strip_prefix(EPSG_PREFIX)?.parse::<u16>().ok()?;
            let def = crs_definitions::from_code(code)?;
            let axis = axis_order_from_wkt(def.wkt)?;
            let proj_string = def
                .proj4
                .split_whitespace()
                .filter(|param| !param.starts_with("+axis="))
                .collect::<Vec<_>>()
                .join(" ");
            (proj_string, axis)
        };
        let proj = Proj::from_proj_string(&proj_string).ok()?;
        Some(Self { proj, axis })
    }

    pub fn reproject_coord(&self, target: &Crs, coord: Coord<f64>) -> Option<Coord<f64>> {
        let (x,y) = self.axis.to_east_north(coord.x, coord.y);
        let to_internal = |v: f64| {
            if self.proj.is_latlong() {
                v.to_radians()
            } else {
                v
            }
        };
        let from_internal = |v: f64| {
            if target.proj.is_latlong() {
                v.to_degrees()
            } else {
                v
            }
        };

        let mut point = (to_internal(x), to_internal(y), 0.0);
        transform(&self.proj, &target.proj, &mut point).ok()?;
        let (x, y) = (from_internal(point.0), from_internal(point.1));
        if !(x.is_finite() && y.is_finite()){
            return None;
        }
        let (x,y) = target.axis.east_north_to_own_order(x,y);
        Some(Coord {x,y})
    }

    pub fn reproject(
        &self,
        target: &Crs,
        geometry: &Geometry<f64>,
    ) -> Option<Geometry<f64>> {
        geometry
            .try_map_coords(|coord| self.reproject_coord(target, coord).ok_or(()))
            .ok()
    }
}

#[derive(Debug, Default)]
pub struct CrsCache {
    entries: HashMap<String, Option<Crs>>,
}

impl CrsCache {
    pub fn get(&mut self, iri: &str) -> Option<&Crs> {
        if !self.entries.contains_key(iri) {
            self.entries.insert(iri.to_owned(), Crs::from_iri(iri));
        }
        self.entries.get(iri)?.as_ref()
    }

    pub fn reproject(
        &mut self,
        geometry: Geometry<f64>,
        from: &str,
        to: &str,
    ) -> Option<Geometry<f64>> {
        if from == to {
            return Some(geometry);
        }
        let from = self.get(from)?.clone();
        let to = self.get(to)?;
        from.reproject(to, &geometry)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AxisOrder {
    EastNorth,
    NorthEast,
}

impl AxisOrder {
    fn to_east_north(self, x:f64, y:f64) -> (f64, f64) {
        match self {
            AxisOrder::EastNorth => (x,y),
            AxisOrder::NorthEast => (y,x),
        }
    }

    fn east_north_to_own_order(self, east:f64, north:f64) -> (f64, f64) {
        match self {
            AxisOrder::EastNorth => (east, north),
            AxisOrder::NorthEast => (north, east),
        }
    }
}

fn own_axis_directions(wkt: &str) -> Vec<&str> {
    let mut directions = Vec::new();
    let mut depth = 0usize;
    let mut in_quotes = false;
    for (i, c) in wkt.char_indices() {
        match c {
            '"' => in_quotes = !in_quotes,
            '[' if !in_quotes => depth += 1,
            ']' if !in_quotes => depth = depth.saturating_sub(1),
            'A' if !in_quotes && depth == 1 && wkt[i..].starts_with("AXIS[") => {
                let entry = &wkt[i..];
                if let Some(end) = entry.find(']') {
                    if let Some(direction) = entry[..end].rsplit(',').next() {
                        directions.push(direction.trim());
                    }
                }
            }
            _ => {}
        }
    }
    directions
}

fn axis_order_from_wkt(wkt: &str) -> Option<AxisOrder> {
    match own_axis_directions(wkt).as_slice() {
        [] if wkt.trim_start().starts_with("GEOGCS") => Some(AxisOrder::NorthEast),
        [] => Some(AxisOrder::EastNorth),
        [first, second, ..] => match (*first, *second) {
            ("EAST", "NORTH") => Some(AxisOrder::EastNorth),
            ("NORTH", "EAST") => Some(AxisOrder::NorthEast),
            _ => None,
        },
        [_] => None,
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use geo::{Point, point};

    const EPSG_4326: &str = "http://www.opengis.net/def/crs/EPSG/0/4326";
    const EPSG_25832: &str = "http://www.opengis.net/def/crs/EPSG/0/25832";

    fn assert_close(actual: Coord<f64>, expected: Coord<f64>, tolerance: f64) {
        assert!(
            (actual.x - expected.x).abs() < tolerance && (actual.y - expected.y).abs() < tolerance,
            "{actual:?} is not within {tolerance} of {expected:?}"
        );
    }

    #[test]
    fn read_axis_order_from_wkt() {
        assert_eq!(
            axis_order_from_wkt(
                r#"PROJCS["x",AXIS["Easting",EAST],AXIS["Northing",NORTH]]"#
            ),
            Some(AxisOrder::EastNorth)
        );
        assert_eq!(
            axis_order_from_wkt(
                r#"GEOGCS["x",AXIS["Latitude",NORTH],AXIS["Longitude",EAST]]"#
            ),
            Some(AxisOrder::NorthEast)
        );
        assert_eq!(
            axis_order_from_wkt(
                r#"GEOGCS["x",AXIS["Longitude",EAST],AXIS["Latitude",NORTH]]"#
            ),
            Some(AxisOrder::EastNorth)
        );
        assert_eq!(
            axis_order_from_wkt(
                r#"PROJCS["x",GEOGCS["y",AXIS["Lat",NORTH],AXIS["Lon",EAST]],AXIS["E",EAST],AXIS["N",NORTH]]"#
            ),
            Some(AxisOrder::EastNorth)
        );
        assert_eq!(
            axis_order_from_wkt(
                r#"PROJCS["x",GEOGCS["y",AXIS["Lat",NORTH],AXIS["Lon",EAST]]]"#
            ),
            Some(AxisOrder::EastNorth)
        );
        assert_eq!(
            axis_order_from_wkt(
                r#"GEOGCS["WGS 84",AUTHORITY["EPSG","4326"]]"#
            ),
            Some(AxisOrder::NorthEast)
        );
        assert_eq!(
            axis_order_from_wkt(r#"PROJCS["x"]"#),
            Some(AxisOrder::EastNorth)
        );
        assert_eq!(
            axis_order_from_wkt(r#"PROJCS["a]b",AXIS["E",EAST],AXIS["N",NORTH]]"#),
            Some(AxisOrder::EastNorth)
        );
        assert_eq!(
            axis_order_from_wkt(r#"PROJCS["x",AXIS["W",WEST],AXIS["S",SOUTH]]"#),
            None
        );
    }

    #[test]
    fn real_definitions_have_the_epsg_axis_order() {
        assert_eq!(Crs::from_iri(CRS84).unwrap().axis, AxisOrder::EastNorth);
        assert_eq!(Crs::from_iri(EPSG_4326).unwrap().axis, AxisOrder::NorthEast);
        assert_eq!(Crs::from_iri(EPSG_25832).unwrap().axis, AxisOrder::EastNorth);
    }

    #[test]
    fn look_up_crs_iris() {
        assert!(Crs::from_iri(CRS84).is_some());
        assert!(Crs::from_iri(EPSG_4326).is_some());
        assert!(Crs::from_iri(EPSG_25832).is_some());
        assert!(Crs::from_iri("http://example.com/my-crs").is_none());
        assert!(Crs::from_iri("http://www.opengis.net/def/crs/EPSG/0/not-a-code").is_none());
    }

    #[test]
    fn swaps_axes_between_crs84_and_epsg_4326() {
        let crs84 = Crs::from_iri(CRS84).unwrap();
        let epsg_4326 = Crs::from_iri(EPSG_4326).unwrap();

        let result = crs84
            .reproject_coord(&epsg_4326, Coord { x: 12.57, y: 55.68 })
            .unwrap();
        assert_close(result, Coord { x: 55.68, y: 12.57}, 1e-9);
    }

    #[test]
    fn reprojects_to_utm_and_back() {
        let crs84 = Crs::from_iri(CRS84).unwrap();
        let utm = Crs::from_iri(EPSG_25832).unwrap();

        let on_meridian = crs84
            .reproject_coord(&utm, Coord { x: 9.0, y: 0.0 })
            .unwrap();
        assert_close(
            on_meridian,
            Coord {
                x: 500_000.0,
                y: 0.0,
            },
            1e-3,
        );

        let copenhagen: Point<f64> = point!(x: 12.57, y: 55.68);
        let in_utm = crs84.reproject(&utm, &Geometry::Point(copenhagen)).unwrap();
        let back = utm.reproject(&crs84, &in_utm).unwrap();
        let Geometry::Point(back) = back else {
            panic!("Expected a point");
        };
        assert_close(back.0, copenhagen.0, 1e-9);
    }

    #[test]
    fn cache_reprojects_and_rejects_unkown() {
        let mut cache = CrsCache::default();
        let point = Geometry::Point(point!(x: 9.0, y: 0.0));

        assert_eq!(
            cache.reproject(
                point.clone(),
                "http://example.com/x",
                "http://example.com/x"
            ),
            Some(point.clone())
        );

        assert_eq!(
            cache.reproject(point.clone(), CRS84, "http://example.com/x"),
            None
        );

        let Some(Geometry::Point(utm)) = cache.reproject(point, CRS84, EPSG_25832) else {
            panic!("Expected a point");
        };
        assert_close(
            utm.0,
            Coord {
                x: 500_000.0,
                y: 0.0,
            },
            1e-3
        );
    }
}