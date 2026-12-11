use std::process::ExitCode;

use temps::report::{crest, summary, trough};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = args.first().map(String::as_str);
    let skip = usize::from(matches!(flag, Some("--max" | "--min")));
    let readings: Vec<&str> = args[skip..].iter().map(String::as_str).collect();
    let line = match flag {
        Some("--max") => crest(&readings),
        Some("--min") => trough(&readings),
        _ => summary(&readings),
    };
    match line {
        Ok(line) => {
            println!("{line}");
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!(
                "temps: {message}\nusage: temps [--max | --min] <reading>...  (such as 20C or 68F)"
            );
            ExitCode::from(2)
        }
    }
}
