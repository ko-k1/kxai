use clap::Parser;

mod commands;
mod output;

#[derive(Parser)]
#[command(name = "kxai", version, about = "Kxai AI agent orchestration CLI")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(clap::Subcommand)]
enum Command {
    /// Manage tasks (create, list, status, cancel, retry)
    Task(commands::task::TaskCommand),

    /// Manage agents (list, inspect, kill)
    Agent(commands::agent::AgentCommand),

    /// Interactive chat with conversational agent
    Chat(commands::chat::ChatCommand),

    /// Run runtime in daemon mode
    Start(commands::start::StartCommand),

    /// Show system status
    Status,

    /// Show trace for a task
    Trace(commands::trace::TraceCommand),

    /// Show log for a task
    Log(commands::trace::LogCommand),

    /// Show metrics
    Metrics,

    /// Manage configuration
    Config(commands::config::ConfigCommand),
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    dotenvy::dotenv().ok();
    let kxai_env = std::path::Path::new(".kxai/.env");
    if kxai_env.exists() {
        dotenvy::from_path(kxai_env).ok();
    }

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let cli = Cli::parse();

    match cli.command {
        Command::Task(cmd) => commands::task::handle_task(cmd).await,
        Command::Agent(cmd) => commands::agent::handle_agent(cmd).await,
        Command::Chat(cmd) => commands::chat::handle_chat(cmd).await,
        Command::Start(cmd) => commands::start::handle_start(cmd).await,
        Command::Status => commands::status::handle_status().await,
        Command::Trace(cmd) => commands::trace::handle_trace(cmd).await,
        Command::Log(cmd) => commands::trace::handle_log(cmd).await,
        Command::Metrics => commands::trace::handle_metrics().await,
        Command::Config(cmd) => commands::config::handle_config(cmd).await,
    }
}
