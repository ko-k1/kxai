use std::path::PathBuf;

use clap::Args;

use crate::error::CliResult;
use crate::gateway::DaemonGateway;
use crate::output::format::OutputFormat;

use super::ids::parse_task_id;

pub(crate) mod args;
pub(crate) mod create;
pub(crate) mod query;

#[derive(Args)]
pub struct TaskCommand {
    #[command(subcommand)]
    pub action: TaskAction,
}

#[derive(clap::Subcommand)]
pub enum TaskAction {
    Create(Box<TaskCreateArgs>),
    List,
    Status { task_id: String },
    Cancel { task_id: String },
    Retry { task_id: String },
}

#[derive(Args)]
pub struct TaskCreateArgs {
    pub description: String,

    #[arg(
        long,
        value_delimiter = ',',
        help = "Repository-relative target file paths"
    )]
    pub targets: Vec<PathBuf>,

    #[arg(long, default_value = "implement")]
    pub kind: String,

    #[arg(long)]
    pub workers: Option<usize>,

    #[arg(long, default_value = "3")]
    pub retry_limit: u8,

    #[arg(long, help = "Timeout in seconds to wait for a terminal task event")]
    pub timeout: Option<u64>,

    #[arg(long)]
    pub llm_provider: Option<String>,

    #[arg(long, env = "KOTELI_LLM_API_KEY")]
    pub llm_api_key: Option<String>,

    #[arg(long)]
    pub llm_model: Option<String>,

    #[arg(long)]
    pub llm_base_url: Option<String>,

    #[arg(long)]
    pub llm_temperature: Option<f64>,

    #[arg(long)]
    pub repo_path: Option<PathBuf>,

    /// Connect to a running daemon instead of using a self-contained runtime.
    #[arg(long)]
    pub connect: bool,
}

pub async fn handle_task(command: TaskCommand, output: OutputFormat) -> CliResult<()> {
    match command.action {
        TaskAction::Create(args) => create::handle_task_create(*args, output).await,
        TaskAction::List => {
            let mut gateway = DaemonGateway::connect_current_dir().await?;
            print!("{}", query::list_tasks(&mut gateway, output).await?);
            Ok(())
        }
        TaskAction::Status { task_id } => {
            let task_id = parse_task_id(&task_id)?;
            let mut gateway = DaemonGateway::connect_current_dir().await?;
            print!(
                "{}",
                query::task_status(&mut gateway, &task_id, output).await?
            );
            Ok(())
        }
        TaskAction::Cancel { task_id } => {
            let task_id = parse_task_id(&task_id)?;
            let mut gateway = DaemonGateway::connect_current_dir().await?;
            print!(
                "{}",
                query::cancel_task(&mut gateway, &task_id, output).await?
            );
            Ok(())
        }
        TaskAction::Retry { task_id } => {
            let task_id = parse_task_id(&task_id)?;
            let mut gateway = DaemonGateway::connect_current_dir().await?;
            print!(
                "{}",
                query::retry_task(&mut gateway, &task_id, output).await?
            );
            Ok(())
        }
    }
}
