//! The shapes the tool knows, and how a command line names them.

/// A shape with its dimensions.
#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    Square { side: f64 },
    Rect { w: f64, h: f64 },
    Triangle { base: f64, height: f64 },
}

impl Shape {
    /// The shape's name, as the command line spells it.
    pub fn name(&self) -> &'static str {
        match self {
            Shape::Square { .. } => "square",
            Shape::Rect { .. } => "rect",
            Shape::Triangle { .. } => "triangle",
        }
    }
}

/// Reads a shape from its name and its dimensions, such as `rect 2 3`.
pub fn parse(name: &str, dims: &[f64]) -> Result<Shape, String> {
    match (name, dims) {
        ("square", [side]) => Ok(Shape::Square { side: *side }),
        ("rect", [w, h]) => Ok(Shape::Rect { w: *w, h: *h }),
        ("triangle", [base, height]) => Ok(Shape::Triangle {
            base: *base,
            height: *height,
        }),
        ("square", _) => Err("square takes one dimension: its side".to_string()),
        ("rect", _) => Err("rect takes two dimensions: its width and its height".to_string()),
        ("triangle", _) => {
            Err("triangle takes two dimensions: its base and its height".to_string())
        }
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
        assert!(parse("hexagon", &[1.0]).is_err());
    }
}
