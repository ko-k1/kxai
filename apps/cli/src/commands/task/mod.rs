use clap::Args;

use crate::error::CliResult;
use crate::gateway::DaemonGateway;
use crate::output::format::OutputFormat;

use super::ids::parse_task_id;

mod cost;
pub(crate) mod create;
pub(crate) mod query;

#[derive(Args)]
pub struct TaskCommand {
    #[command(subcommand)]
    pub action: TaskAction,
}

#[derive(clap::Subcommand)]
pub enum TaskAction {
    /// Removed: only agents create tasks. Kept for one migration release so
    /// old invocations, whatever their flags, learn what to do instead.
    #[command(hide = true)]
    Create {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true, hide = true)]
        args: Vec<String>,
    },
    /// The tasks the daemon keeps for this project: state, verification, and
    /// the conversation that delegated each.
    List,
    /// One task's attempts, checks, plan, cost, and what each attempt read.
    Status { task_id: String },
    /// Cost over the usage kotelid logged for this project, at the prices
    /// in ~/.koteli/koteli.toml; given a task id, that task's cost and where
    /// its time went.
    Cost { task_id: Option<String> },
    /// Statistics over the tasks the daemon keeps for this project: modes,
    /// attempts and why they failed, split tasks and re-plans, parents that
    /// failed after a sub-task passed, time, and cost.
    Stats,
    /// Stop a queued or running task; nothing it did is applied.
    Cancel { task_id: String },
    /// Run a finished task again as a new task, resuming an interrupted
    /// attempt from its checkpoint when one exists; prints the new id.
    Retry {
        task_id: String,
        /// Start over even when an interrupted attempt could resume from
        /// its last checkpoint.
        #[arg(long)]
        fresh: bool,
    },
    /// List who each queued task waits on, and why
    Waits,
    /// Answer the merge approval a task waits on with no chat turn to ask
    /// (a task resumed after a restart): allow the merge, or refuse it.
    Approve {
        task_id: String,
        /// Refuse the merge instead of allowing it.
        #[arg(long)]
        deny: bool,
    },
}

pub async fn handle_task(command: TaskCommand, output: OutputFormat) -> CliResult<()> {
    match command.action {
        TaskAction::Create { .. } => create::task_create_removed(),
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
        TaskAction::Stats => {
            let mut gateway = DaemonGateway::connect_current_dir().await?;
            print!("{}", query::task_stats(&mut gateway, output).await?);
            Ok(())
        }
        TaskAction::Cost { task_id: None } => {
            print!("{}", cost::task_cost(output).await?);
            Ok(())
        }
        TaskAction::Cost {
            task_id: Some(task_id),
        } => {
            let task_id = parse_task_id(&task_id)?;
            let mut gateway = DaemonGateway::connect_current_dir().await?;
            print!(
                "{}",
                query::task_cost_of(&mut gateway, &task_id, output).await?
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
        TaskAction::Waits => {
            let mut gateway = DaemonGateway::connect_current_dir().await?;
            print!("{}", query::task_waits(&mut gateway, output).await?);
            Ok(())
        }
        TaskAction::Approve { task_id, deny } => {
            let task_id = parse_task_id(&task_id)?;
            let mut gateway = DaemonGateway::connect_current_dir().await?;
            print!(
                "{}",
                query::approve_task(&mut gateway, &task_id, deny, output).await?
            );
            Ok(())
        }
        TaskAction::Retry { task_id, fresh } => {
            let task_id = parse_task_id(&task_id)?;
            let mut gateway = DaemonGateway::connect_current_dir().await?;
            print!(
                "{}",
                query::retry_task(&mut gateway, &task_id, fresh, output).await?
            );
            Ok(())
        }
    }
}
