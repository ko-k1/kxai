use std::process::ExitCode;

use temps::report::{Style, summary_with};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut style = Style::default();
    let mut readings = Vec::new();
    for arg in &args {
        match arg.as_str() {
            "--fahrenheit" => style.fahrenheit = true,
            "--precise" => style.precise = true,
            reading => readings.push(reading),
        }
    }
    match summary_with(&readings, style) {
        Ok(line) => {
            println!("{line}");
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!(
                "temps: {message}\nusage: temps [--fahrenheit] [--precise] <reading>...  (such as 20C, 68F, or 293.15K)"
            );
            ExitCode::from(2)
        }
    }
}
