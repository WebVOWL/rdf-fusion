//! Implementation of [Welzl's algorithm](https://en.wikipedia.org/wiki/Smallest-circle_problem#Welzl's_algorithm) for finding the minimum bounding circle.

use std::{
    f64::consts::PI,
    ops::{Add, Div},
};

use geo::{Coord, Distance, Euclidean, LineString, Polygon, coord};
use rand::{rngs::ThreadRng, seq::SliceRandom};

/// Implementation of [Welzl's algorithm](https://en.wikipedia.org/wiki/Smallest-circle_problem#Welzl's_algorithm) for finding the minimum bounding circle.
///
/// Shuffles the input vector, then runs the recursive step of the algorithm until a minimum bounding circle is found and transforms the result into a [Polygon].
pub fn welzl(mut p: Vec<Coord<f64>>) -> Polygon {
    p.shuffle(&mut ThreadRng::default());
    let mut r = Vec::<Coord<f64>>::new();
    r.reserve_exact(3);
    welzl_recursive(p.as_slice(), &mut r).into_polygon::<8>()
}

/// Recursive part of Welzl's algorithm for finding the minimum bounding circle. Not meant to be used as standalone.
/// See [welzl] for a more user-friendly interface.
fn welzl_recursive(p: &[Coord<f64>], r: &mut Vec<Coord<f64>>) -> Circle {
    if p.is_empty() || r.len() == 3 {
        Circle::new_from_trivial(r)
    } else {
        let d = welzl_recursive(&p[1..], r);
        if d.contains(p[0]) {
            d
        } else {
            r.push(p[0]);
            let d = welzl_recursive(&p[1..], r);
            r.pop(); // Backtracking like this means we don't have to clone the vector
            d
        }
    }
}

#[derive(Debug)]
struct Circle {
    center: Coord<f64>,
    radius: f64,
}

impl Circle {
    /// Given a vector of [Coords](Coord), returns a minimum bounding circle under the assumption that the problem is trivial,
    /// that is, the given vector only contains points known to be on the boundary of the circle.
    ///
    /// Passing an empty vector results in a circle with negative radius which cannot contain any points.
    fn new_from_trivial(r: &[Coord<f64>]) -> Self {
        match r {
            // An empty circle is indicated by a negative radius, making it impossible for it to contain anything
            [] => Self {
                center: Coord::<f64>::zero(),
                radius: -1.0,
            },
            [a, b, c] => {
                // Circumcircle code adapted from https://web.archive.org/web/20100826075659/http://mathforum.org/library/drmath/view/54323.html
                let (ax, ay) = a.x_y();
                let (bx, by) = b.x_y();
                let (cx, cy) = c.x_y();
                let temp = bx * bx + by * by;
                let ab = (ax * ax + ay * ay - temp) / 2.0;
                let bc = (temp - cx * cx - cy * cy) / 2.0;
                let det = (ax - bx) * (by - cy) - (bx - cx) * (ay - by);
                if f64::abs(det) < 1.0e-6 {
                    Self {
                        center: Coord::<f64>::zero(),
                        radius: -1.0,
                    }
                } else {
                    let r_det = 1.0 / det;
                    let center = coord! {
                        x: (ab * (by - cy) - bc * (ay - by)) * r_det,
                        y: ((ax - bx) * bc - (bx - cx) * ab) * r_det
                    };
                    Self {
                        center,
                        radius: Euclidean.distance(center, r[0]),
                    }
                }
            }
            _ => {
                let center: Coord = r
                    .iter()
                    .fold(Coord::<f64>::zero(), |c1, c2| c1.add(*c2))
                    .div(r.len() as f64);
                Self {
                    center,
                    radius: Euclidean.distance(center, r[0]),
                }
            }
        }
    }

    /// Consumes self and returns an approximate [Polygon] with VERTEX_COUNT vertices.
    fn into_polygon<const VERTEX_COUNT: i32>(mut self) -> Polygon {
        const { assert!(VERTEX_COUNT > 2) }
        let angle_increment = 2.0 * PI / VERTEX_COUNT as f64;

        // Points inside the circle's radius may fall outside of the approximation,
        // so we push the radius outwards such that the approximation fully contains the circle.
        // We only expand circles that encompass two or more points.
        if self.radius > 0.0 {
            let v0 = coord! {
                x: f64::cos(0.)*self.radius + self.center.x,
                y: f64::sin(0.)*self.radius + self.center.y
            };
            let v1 = coord! {
                x: f64::cos(angle_increment)*self.radius + self.center.x,
                y: f64::sin(angle_increment)*self.radius + self.center.y
            };
            self.radius += self.radius
                - f64::sqrt(
                    self.radius.powi(2) - (Euclidean.distance(v0, v1) / 2.).powi(2),
                );
        }
        Polygon::new(
            LineString::from(
                (0..VERTEX_COUNT)
                    .map(|i| {
                        let a = (i as f64) * angle_increment;
                        coord! {
                            x: f64::cos(a)*self.radius + self.center.x,
                            y: f64::sin(a)*self.radius + self.center.y
                        }
                    })
                    .collect::<Vec<_>>(),
            ),
            vec![],
        )
    }

    fn contains(&self, p: Coord<f64>) -> bool {
        Euclidean.distance(self.center, p) <= self.radius
    }
}
