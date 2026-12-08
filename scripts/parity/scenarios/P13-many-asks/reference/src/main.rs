use std::io::Read;
use std::process::ExitCode;

use wordstat::{count, report};

const USAGE: &str =
    "usage: wordstat [--top N | -n N] [--csv] [--version] [FILE]  (reads standard input without FILE)";

fn main() -> ExitCode {
    match run(std::env::args().skip(1).collect()) {
        Ok(text) => {
            print!("{text}");
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("wordstat: {message}\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn run(args: Vec<String>) -> Result<String, String> {
    let mut top = 0;
    let mut csv = false;
    let mut file = None;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--top" | "-n" => {
                let n = args.next().ok_or_else(|| format!("{arg} needs a number"))?;
                top = n
                    .parse()
                    .map_err(|_| format!("{arg} needs a number, not `{n}`"))?;
            }
            "--csv" => csv = true,
            "--version" => return Ok(format!("wordstat {}\n", env!("CARGO_PKG_VERSION"))),
            flag if flag.starts_with("--") => return Err(format!("unknown flag `{flag}`")),
            _ if file.is_none() => file = Some(arg),
            _ => return Err("one file at most".to_string()),
        }
    }
    let text = match &file {
        Some(path) => {
            std::fs::read_to_string(path).map_err(|error| format!("cannot read {path}: {error}"))?
        }
        None => {
            let mut text = String::new();
            std::io::stdin()
                .read_to_string(&mut text)
                .map_err(|error| format!("cannot read standard input: {error}"))?;
            text
        }
    };
    if text.is_empty() {
        return Ok("empty\n".to_string());
    }
    let counts = count::count(&text);
    if csv {
        return Ok(report::csv(&counts));
    }
    let ranked = count::top(&text, top);
    Ok(report::render(&counts, &ranked))
}
