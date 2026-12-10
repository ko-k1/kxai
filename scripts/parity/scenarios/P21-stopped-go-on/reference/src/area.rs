//! How much surface a shape covers.

use std::f64::consts::PI;

use crate::shape::Shape;

/// The shape's area.
pub fn area(shape: &Shape) -> f64 {
    match shape {
        Shape::Square { side } => side * side,
        Shape::Rect { w, h } => w * h,
        Shape::Rhombus { p, q } => p * q / 2.0,
        Shape::Sector { r, degrees } => PI * r * r * degrees / 360.0,
        Shape::Octagon { side } => 2.0 * (1.0 + 2f64.sqrt()) * side * side,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_square_is_its_side_squared() {
        assert_eq!(area(&Shape::Square { side: 3.0 }), 9.0);
    }

    #[test]
    fn a_rhombus_is_half_its_diagonals() {
        assert!((area(&Shape::Rhombus { p: 4.0, q: 6.0 }) - 12.0).abs() < 1e-3);
    }

    #[test]
    fn a_quarter_circle_sector() {
        assert!((area(&Shape::Sector { r: 2.0, degrees: 90.0 }) - 3.1416).abs() < 1e-3);
    }

    #[test]
    fn a_regular_octagon_of_side_one() {
        assert!((area(&Shape::Octagon { side: 1.0 }) - 4.8284).abs() < 1e-3);
    }
}
