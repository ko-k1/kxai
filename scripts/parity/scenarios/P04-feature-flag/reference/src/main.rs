use std::io::Read;
use std::process::ExitCode;

use wordstat::{count, report};

const USAGE: &str =
    "usage: wordstat [--verbose] [--top N] [FILE]  (reads standard input without FILE)";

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
    let mut verbose = false;
    let mut file = None;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--verbose" => verbose = true,
            "--top" => {
                let n = args.next().ok_or("--top needs a number")?;
                top = n
                    .parse()
                    .map_err(|_| format!("--top needs a number, not `{n}`"))?;
            }
            flag if flag.starts_with("--") => return Err(format!("unknown option `{flag}`")),
            _ if file.is_none() => file = Some(arg),
            _ => return Err("one file at most".to_string()),
        }
    }
    let step = |message: String| {
        if verbose {
            eprintln!("wordstat: {message}");
        }
    };
    step(format!(
        "reading {}",
        file.as_deref().unwrap_or("standard input")
    ));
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
    step(format!("counting {} characters", text.chars().count()));
    let counts = count::count(&text);
    step(format!("ranking the top {top} words"));
    let ranked = count::top(&text, top);
    step("printing".to_string());
    Ok(report::render(&counts, &ranked))
}
