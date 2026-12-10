use std::process::ExitCode;

use shapes::area::area;
use shapes::shape::parse;

const USAGE: &str = "usage: shapes <shape> <dimensions...>  (shapes: square, rect, trapezoid, ellipse, hexagon)";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some((name, rest)) = args.split_first() else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    let mut dims = Vec::new();
    for arg in rest {
        match arg.parse::<f64>() {
            Ok(value) => dims.push(value),
            Err(_) => {
                eprintln!("`{arg}` is not a number");
                return ExitCode::from(2);
            }
        }
    }
    match parse(name, &dims) {
        Ok(shape) => {
            println!("{} area {:.2}", shape.name(), area(&shape));
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("{message}");
            ExitCode::from(2)
        }
    }
}
