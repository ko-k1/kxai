//! The shapes the tool knows, and how a command line names them.

/// A shape with its dimensions.
#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    Square { side: f64 },
    Rect { w: f64, h: f64 },
    Trapezoid { a: f64, b: f64, h: f64 },
    Ellipse { a: f64, b: f64 },
    Hexagon { side: f64 },
}

impl Shape {
    /// The shape's name, as the command line spells it.
    pub fn name(&self) -> &'static str {
        match self {
            Shape::Square { .. } => "square",
            Shape::Rect { .. } => "rect",
            Shape::Trapezoid { .. } => "trapezoid",
            Shape::Ellipse { .. } => "ellipse",
            Shape::Hexagon { .. } => "hexagon",
        }
    }
}

/// Reads a shape from its name and its dimensions, such as `rect 2 3`.
pub fn parse(name: &str, dims: &[f64]) -> Result<Shape, String> {
    match (name, dims) {
        ("square", [side]) => Ok(Shape::Square { side: *side }),
        ("rect", [w, h]) => Ok(Shape::Rect { w: *w, h: *h }),
        ("trapezoid", [a, b, h]) => Ok(Shape::Trapezoid { a: *a, b: *b, h: *h }),
        ("ellipse", [a, b]) => Ok(Shape::Ellipse { a: *a, b: *b }),
        ("hexagon", [side]) => Ok(Shape::Hexagon { side: *side }),
        ("square", _) => Err("square takes one dimension: its side".to_string()),
        ("rect", _) => Err("rect takes two dimensions: its width and its height".to_string()),
        ("trapezoid", _) => Err("trapezoid takes three dimensions: its two parallel sides and its height".to_string()),
        ("ellipse", _) => Err("ellipse takes two dimensions: its two semi-axes".to_string()),
        ("hexagon", _) => Err("hexagon takes one dimension: its side".to_string()),
        _ => Err(format!("unknown shape `{name}`")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rect_reads_its_width_then_its_height() {
        assert_eq!(
            parse("rect", &[2.0, 3.0]),
            Ok(Shape::Rect { w: 2.0, h: 3.0 })
        );
    }

    #[test]
    fn an_unknown_shape_is_refused() {
        assert!(parse("hexagon_prism", &[1.0]).is_err());
    }
}
