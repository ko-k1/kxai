use std::process::ExitCode;

#[tokio::main]
async fn main() -> ExitCode {
    use clap::Parser;

    koteli_cli::initialize_process();
    match koteli_cli::run(koteli_cli::Cli::parse()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            error.exit_code()
        }
    }
}
