//! How much surface a shape covers.

use std::f64::consts::PI;

use crate::shape::Shape;

/// The shape's area.
pub fn area(shape: &Shape) -> f64 {
    match shape {
        Shape::Square { side } => side * side,
        Shape::Rect { w, h } => w * h,
        Shape::Trapezoid { a, b, h } => (a + b) / 2.0 * h,
        Shape::Ellipse { a, b } => PI * a * b,
        Shape::Hexagon { side } => 3.0 * 3f64.sqrt() / 2.0 * side * side,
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
    fn a_trapezoid_is_its_mean_side_times_its_height() {
        assert!((area(&Shape::Trapezoid { a: 2.0, b: 4.0, h: 3.0 }) - 9.0).abs() < 1e-3);
    }

    #[test]
    fn an_ellipse_is_pi_times_its_semi_axes() {
        assert!((area(&Shape::Ellipse { a: 2.0, b: 3.0 }) - 18.8496).abs() < 1e-3);
    }

    #[test]
    fn a_regular_hexagon_of_side_two() {
        assert!((area(&Shape::Hexagon { side: 2.0 }) - 10.3923).abs() < 1e-3);
    }
}
