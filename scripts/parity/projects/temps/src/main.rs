use std::process::ExitCode;

use temps::report::summary;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let readings: Vec<&str> = args.iter().map(String::as_str).collect();
    match summary(&readings) {
        Ok(line) => {
            println!("{line}");
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("temps: {message}\nusage: temps <reading>...  (such as 20C or 68F)");
            ExitCode::from(2)
        }
    }
}
