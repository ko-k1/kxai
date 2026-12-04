use std::process::ExitCode;

#[tokio::main]
async fn main() -> ExitCode {
    use clap::Parser;

    let cli = koteli_cli::Cli::parse();
    koteli_cli::initialize_process(koteli_cli::default_log_level(&cli));
    match koteli_cli::run(cli).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            error.exit_code()
        }
    }
}
