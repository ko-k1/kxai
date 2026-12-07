use std::io::Read;
use std::process::ExitCode;

use wordstat::{count, report};

const USAGE: &str = "usage: wordstat [--top N] [FILE]  (reads standard input without FILE)";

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
    let mut file = None;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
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
    let counts = count::count(&text);
    let ranked = count::top(&text, top);
    Ok(report::render(&counts, &ranked))
}
