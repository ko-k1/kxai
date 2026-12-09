use std::io::Read;
use std::process::ExitCode;

use ledger::entry::{calc, money, parse, parse_cents};
use ledger::{audit, budget, export, report};

const USAGE: &str =
    "usage: ledger <balance|report|budget LIMIT|audit|export|count>  (entries on standard input)";

fn main() -> ExitCode {
    match run(std::env::args().skip(1).collect()) {
        Ok(text) => {
            print!("{text}");
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("ledger: {message}\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn run(args: Vec<String>) -> Result<String, String> {
    let mut input = String::new();
    std::io::stdin()
        .read_to_string(&mut input)
        .map_err(|error| format!("cannot read standard input: {error}"))?;
    let entries = parse(&input)?;
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["balance"] => Ok(format!("balance {}\n", money(calc(&entries)))),
        ["report"] => Ok(report::render(&entries)),
        ["budget", limit] => {
            let limit = parse_cents(limit).ok_or(format!("`{limit}` is not an amount"))?;
            Ok(budget::check(&entries, limit) + "\n")
        }
        ["audit"] => Ok(match audit::first_overdraft(&entries) {
            Some(index) => format!(
                "overdrawn after entry {}: {}\n",
                index + 1,
                entries[index].note
            ),
            None => "never overdrawn\n".to_string(),
        }),
        ["export"] => Ok(export::csv(&entries)),
        ["count"] => Ok(match entries.len() {
            1 => "1 entry\n".to_string(),
            count => format!("{count} entries\n"),
        }),
        _ => Err("unknown command".to_string()),
    }
}
