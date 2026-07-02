use clap::Parser;

mod commands;
mod output;

#[derive(Parser)]
#[command(
    name = "kxai",
    version,
    about = "Kxai AI orchestration CLI — chat is the default"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(clap::Subcommand)]
enum Command {
    /// Manage tasks (create, list, status, cancel, retry)
    Task(commands::task::TaskCommand),

    /// Manage agents (list, inspect, kill)
    Agent(commands::agent::AgentCommand),

    /// Interactive chat with conversational agent (default)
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
        Some(Command::Task(cmd)) => commands::task::handle_task(cmd).await,
        Some(Command::Agent(cmd)) => commands::agent::handle_agent(cmd).await,
        Some(Command::Chat(cmd)) => commands::chat::handle_chat(cmd).await,
        Some(Command::Start(cmd)) => commands::start::handle_start(cmd).await,
        Some(Command::Status) => commands::status::handle_status().await,
        Some(Command::Trace(cmd)) => commands::trace::handle_trace(cmd).await,
        Some(Command::Log(cmd)) => commands::trace::handle_log(cmd).await,
        Some(Command::Metrics) => commands::trace::handle_metrics().await,
        Some(Command::Config(cmd)) => commands::config::handle_config(cmd).await,
        // Default: open chat
        None => {
            let cmd = commands::chat::ChatCommand::parse_from(["kxai", "--provider", "mock"]);
            commands::chat::handle_chat(cmd).await
        }
    }
}
