use std::io::Read;
use std::process::ExitCode;

use orders::filter::Filter;
use orders::{order, report};

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("orders: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let mut filter = Filter::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--min-total" => {
                let value = args.next().ok_or("--min-total needs an amount")?;
                let amount = value
                    .parse::<f64>()
                    .map_err(|_| format!("not an amount: {value}"))?;
                filter = filter.min_total(amount);
            }
            "--sku" => {
                let pattern = args.next().ok_or("--sku needs a pattern")?;
                filter = filter.sku(&pattern)?;
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    let mut input = String::new();
    std::io::stdin()
        .read_to_string(&mut input)
        .map_err(|error| error.to_string())?;
    let orders = order::parse_lines(&input)?;
    let kept = filter.apply(&orders);
    for order in &kept {
        println!("{}", report::line(order));
    }
    println!("{}", report::summary(&kept));
    Ok(())
}
