//! How much surface a shape covers.

use crate::shape::Shape;

/// The shape's area.
pub fn area(shape: &Shape) -> f64 {
    match shape {
        Shape::Square { side } => side * side,
        Shape::Rect { w, h } => w * h,
        Shape::Circle { radius } => std::f64::consts::PI * radius * radius,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_square_is_its_side_squared() {
        assert_eq!(area(&Shape::Square { side: 3.0 }), 9.0);
    }
}
