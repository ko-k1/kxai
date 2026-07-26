use std::process::ExitCode;

#[tokio::main]
async fn main() -> ExitCode {
    use clap::Parser;

    kxai_cli::initialize_process();
    match kxai_cli::run(kxai_cli::Cli::parse()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            error.exit_code()
        }
    }
}
