use std::io::IsTerminal;

use kotelid::config::Cli;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        // WHY: colour codes in a log file, `--daemonize`'s own among them,
        // are noise to whoever reads it.
        .with_ansi(std::io::stdout().is_terminal())
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let cli = Cli::parse();
    if cli.daemonize {
        return kotelid::daemonize::launch().await;
    }
    kotelid::server::run(cli).await
}
