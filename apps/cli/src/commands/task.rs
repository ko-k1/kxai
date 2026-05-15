use std::path::PathBuf;
use std::time::Duration;

use clap::Args;
use kxai_client::client::DaemonClient;
use kxai_core::runtime::RuntimeCommand;
use kxai_shared::event::Event;
use kxai_shared::protocol::SubscribeFilter;
use kxai_shared::task::{ContextRef, Task, TaskBudget, TaskKind, TaskState};
use tracing::{error, info};


use crate::commands::init::{initialize_runtime, CliConfig};
use crate::output::format;

#[derive(Args)]
pub struct TaskCommand {
    #[command(subcommand)]
    pub action: TaskAction,
}

#[derive(clap::Subcommand)]
pub enum TaskAction {
    Create(TaskCreateArgs),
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

    #[arg(long, default_value = "5")]
    pub workers: usize,

    #[arg(long, default_value = "3")]
    pub retry_limit: u8,

    #[arg(
        long,
        help = "Timeout in seconds to wait for task completion before force shutdown"
    )]
    pub timeout: Option<u64>,

    #[arg(long, default_value = "mock")]
    pub llm_provider: String,

    #[arg(long, env = "KXAI_LLM_API_KEY")]
    pub llm_api_key: Option<String>,

    #[arg(long)]
    pub llm_model: Option<String>,

    #[arg(long)]
    pub llm_base_url: Option<String>,

    #[arg(long, default_value = "0.7")]
    pub llm_temperature: f64,

    #[arg(long)]
    pub repo_path: Option<PathBuf>,

    /// Connect to running daemon instead of using self-contained runtime
    #[arg(long)]
    pub connect: bool,
}

pub async fn handle_task(command: TaskCommand) -> anyhow::Result<()> {
    match command.action {
        TaskAction::Create(args) => handle_task_create(args).await,
        TaskAction::List => handle_task_list().await,
        TaskAction::Status { task_id } => handle_task_status(task_id).await,
        TaskAction::Cancel { task_id } => handle_task_cancel(task_id).await,
        TaskAction::Retry { task_id } => handle_task_retry(task_id).await,
    }
}

async fn handle_task_create(args: TaskCreateArgs) -> anyhow::Result<()> {
    for target in &args.targets {
        if target.is_absolute() {
            anyhow::bail!("target path must be relative, got: {}", target.display());
        }
        for component in target.components() {
            if matches!(component, std::path::Component::ParentDir) {
                anyhow::bail!(
                    "target path contains '..', which is not allowed: {}",
                    target.display()
                );
            }
        }
    }
    if args.targets.is_empty() {
        anyhow::bail!("at least one --targets path is required");
    }

    let kind = match args.kind.to_lowercase().as_str() {
        "fix" => TaskKind::Fix,
        "refactor" => TaskKind::Refactor,
        "review" => TaskKind::Review,
        "test" => TaskKind::Test,
        _ => TaskKind::Implement,
    };

    if args.connect {
        handle_task_create_daemon(args, kind).await
    } else {
        handle_task_create_self_contained(args, kind).await
    }
}

async fn handle_task_create_daemon(
    args: TaskCreateArgs,
    kind: TaskKind,
) -> anyhow::Result<()> {
    let cwd = std::env::current_dir()?;

    let mut client = DaemonClient::connect(&cwd)
        .await
        .map_err(|e| anyhow::anyhow!("failed to connect to daemon: {e}"))?;

    let targets: Vec<&str> = args.targets.iter().map(|t| t.to_str().unwrap_or("")).collect();

    let result = client
        .submit_task(&args.description, &targets, &args.kind, Some(&args.llm_provider))
        .await?;

    let task_id = result.task_id;
    println!("Task {task_id} submitted to daemon: {}", args.description);

    // Open dedicated event stream
    let mut events = match client.subscribe_events(SubscribeFilter::task_str(&task_id)).await {
        Ok(s) => s,
        Err(e) => {
            println!("Task submitted but cannot stream events: {e}");
            return Ok(());
        }
    };

    let mut final_status = String::from("unknown");
    loop {
        match events.recv().await {
            Ok(Some(frame)) => {
                let display = match &frame.event.event {
                    Event::TaskStarted(id) => Some(format!("  task {id}: started")),
                    Event::TaskFailed(_, _) if matches_display(&frame) => {
                        final_status = format!("failed");
                        Some(format!("  task failed"))
                    }
                    Event::TaskCompleted(_, _) if matches_display(&frame) => {
                        final_status = String::from("completed");
                        Some(format!("  task completed"))
                    }
                    Event::AIThinkStarted {
                        agent_id, model, ..
                    } => Some(format!("  agent {agent_id}: thinking with {model}")),
                    Event::AIThinkCompleted {
                        agent_id, latency_ms, ..
                    } => {
                        Some(format!("  agent {agent_id}: thought completed in {latency_ms}ms"))
                    }
                    Event::SnapshotCreated(_) => Some("  snapshot created".into()),
                    Event::AgentSpawned(id) => Some(format!("  agent {id}: spawned")),
                    Event::AgentReady(id) => Some(format!("  agent {id}: ready")),
                    Event::AgentCompleted(id) => Some(format!("  agent {id}: completed")),
                    Event::AgentFailed(id, err) => {
                        Some(format!("  agent {id}: failed - {err}"))
                    }
                    Event::TaskBlocked(id, reason) => {
                        Some(format!("  task {id}: blocked - {reason:?}"))
                    }
                    Event::CommitRejected { id, error: e } => {
                        Some(format!("  commit {id} rejected: {e}"))
                    }
                    Event::CommitAccepted { id, agent } => {
                        Some(format!("  commit {id} accepted by {agent}"))
                    }
                    _ => None,
                };
                if let Some(msg) = display {
                    println!("{msg}");
                }

                // Check for terminal events
                match &frame.event.event {
                    Event::TaskFailed(_, _) | Event::TaskCompleted(_, _) => {
                        break;
                    }
                    _ => {}
                }
            }
            Ok(None) => {
                println!("event stream closed");
                break;
            }
            Err(e) => {
                println!("event stream error: {e}");
                break;
            }
        }
    }

    println!();
    println!("=== Task Result ===");
    format::print_table(
        &["Field", "Value"],
        &[
            vec!["Task ID".into(), task_id],
            vec!["Description".into(), args.description],
            vec!["Kind".into(), format!("{kind:?}")],
            vec!["Status".into(), final_status],
        ],
    );

    Ok(())
}

fn matches_display(frame: &kxai_shared::protocol::EventFrame) -> bool {
    matches!(
        &frame.event.event,
        Event::TaskFailed(_, _) | Event::TaskCompleted(_, _)
    )
}

async fn handle_task_create_self_contained(
    args: TaskCreateArgs,
    kind: TaskKind,
) -> anyhow::Result<()> {
    let config = CliConfig {
        llm_provider: args.llm_provider,
        llm_api_key: args.llm_api_key,
        llm_model: args.llm_model,
        llm_base_url: args.llm_base_url,
        llm_temperature: args.llm_temperature,
        repo_path: args.repo_path,
        workers: args.workers,
        timeout: args.timeout,
    };

    let ctx = initialize_runtime(config).await?;

    let task = Task {
        id: kxai_shared::id::TaskId::new(),
        description: args.description.clone(),
        kind,
        state: TaskState::Pending,
        priority: 100,
        dependencies: vec![],
        owner: None,
        context_refs: args
            .targets
            .iter()
            .map(|target| ContextRef {
                kind: kxai_shared::task::ContextKind::File,
                id: target.to_string_lossy().to_string(),
                scope: kxai_shared::task::Scope::ReadWrite,
            })
            .collect(),
        budget: TaskBudget {
            max_retries: args.retry_limit,
            ..TaskBudget::default()
        },
        created_at: chrono::Utc::now(),
        deadline: None,
    };

    let task_id = task.id;
    info!("submitting task: {} ({})", task_id, args.description);
    println!("Task {task_id} created: {}", args.description);

    ctx.cmd_tx
        .send(RuntimeCommand::SubmitTask(task))
        .await?;

    let mut event_rx = ctx.event_bus.subscribe(kxai_shared::id::AgentId::new());
    let mut final_status = String::from("unknown");

    let completion_waiter = async {
        loop {
            match event_rx.recv().await {
                Ok(Event::TaskFailed(event_task_id, err))
                    if event_task_id == task_id =>
                {
                    final_status = format!("failed: {err}");
                    break;
                }
                Ok(Event::TaskCompleted(event_task_id, _))
                    if event_task_id == task_id =>
                {
                    final_status = String::from("completed");
                    break;
                }
                Ok(event) => {
                    let display = match &event {
                        Event::TaskStarted(id) => Some(format!("  task {id}: started")),
                        Event::AIThinkStarted {
                            agent_id, model, ..
                        } => Some(format!("  agent {agent_id}: thinking with {model}")),
                        Event::AIThinkCompleted {
                            agent_id, latency_ms, ..
                        } => {
                            Some(format!("  agent {agent_id}: thought completed in {latency_ms}ms"))
                        }
                        Event::SnapshotCreated(_) => Some("  snapshot created".into()),
                        Event::AgentSpawned(id) => Some(format!("  agent {id}: spawned")),
                        Event::AgentReady(id) => Some(format!("  agent {id}: ready")),
                        Event::AgentCompleted(id) => Some(format!("  agent {id}: completed")),
                        Event::AgentFailed(id, err) => {
                            Some(format!("  agent {id}: failed - {err}"))
                        }
                        Event::TaskBlocked(id, reason) => {
                            Some(format!("  task {id}: blocked - {reason:?}"))
                        }
                        Event::CommitAccepted { id, agent } => {
                            Some(format!("  commit {id} accepted by {agent}"))
                        }
                        Event::CommitRejected { id, error: e } => {
                            Some(format!("  commit {id} rejected: {e}"))
                        }
                        _ => None,
                    };
                    if let Some(msg) = display {
                        println!("{msg}");
                    }
                }
                Err(_) => {
                    final_status = String::from("event channel closed");
                    break;
                }
            }
        }
    };

    if let Some(timeout_secs) = args.timeout {
        match tokio::time::timeout(Duration::from_secs(timeout_secs), completion_waiter).await {
            Ok(_) => {}
            Err(_) => {
                println!("timeout reached waiting for task completion");
                final_status = format!("timeout after {timeout_secs}s");
            }
        }
    } else {
        completion_waiter.await;
    }

    println!();
    println!("=== Task Result ===");
    format::print_table(
        &["Field", "Value"],
        &[
            vec!["Task ID".into(), task_id.to_string()],
            vec!["Description".into(), args.description],
            vec!["Kind".into(), format!("{kind:?}")],
            vec!["Status".into(), final_status],
        ],
    );

    if let Err(e) = ctx.cmd_tx.send(RuntimeCommand::Shutdown).await {
        error!("failed to send Shutdown command: {e}");
    }

    match ctx.runtime_handle.await {
        Ok(_) => {}
        Err(e) => {
            error!("runtime task failed: {e}");
            std::process::exit(1);
        }
    }

    Ok(())
}

async fn handle_task_list() -> anyhow::Result<()> {
    // Try daemon first, fall back to stub message
    let cwd = match std::env::current_dir() {
        Ok(d) => d,
        Err(_) => {
            println!("Task listing requires a running daemon.");
            return Ok(());
        }
    };

    if let Ok(mut client) = DaemonClient::connect(&cwd).await {
        match client.list_tasks().await {
            Ok(tasks) => {
                if tasks.is_empty() {
                    println!("No tasks.");
                    return Ok(());
                }
                let rows: Vec<Vec<String>> = tasks
                    .into_iter()
                    .map(|t| vec![t.id, t.description, t.kind, t.state])
                    .collect();
                format::print_table(&["ID", "Description", "Kind", "State"], &rows);
            }
            Err(e) => {
                println!("failed to list tasks: {e}");
            }
        }
    } else {
        println!("Task listing requires a running daemon. Start one with `kxaid` or use `kxai task create` in self-contained mode.");
    }
    Ok(())
}

async fn handle_task_status(_task_id: String) -> anyhow::Result<()> {
    let cwd = match std::env::current_dir() {
        Ok(d) => d,
        Err(_) => {
            println!("Task status requires a running daemon.");
            return Ok(());
        }
    };

    if let Ok(mut client) = DaemonClient::connect(&cwd).await {
        let id = match parse_task_id(&_task_id) {
            Ok(id) => id,
            Err(e) => {
                println!("invalid task id '{_task_id}': {e}");
                return Ok(());
            }
        };

        match client.get_task(&id).await {
            Ok(summary) => {
                format::print_table(
                    &["Field", "Value"],
                    &[
                        vec!["Task ID".into(), summary.id],
                        vec!["Description".into(), summary.description],
                        vec!["Kind".into(), summary.kind],
                        vec!["State".into(), summary.state],
                    ],
                );
            }
            Err(e) => {
                println!("failed to get task status: {e}");
            }
        }
    } else {
        println!("Task status requires a running daemon.");
    }
    Ok(())
}

async fn handle_task_cancel(task_id: String) -> anyhow::Result<()> {
    let cwd = match std::env::current_dir() {
        Ok(d) => d,
        Err(_) => {
            println!("Task cancel requires a running daemon.");
            return Ok(());
        }
    };

    if let Ok(mut client) = DaemonClient::connect(&cwd).await {
        let id = match parse_task_id(&task_id) {
            Ok(id) => id,
            Err(e) => {
                println!("invalid task id '{task_id}': {e}");
                return Ok(());
            }
        };

        match client.cancel_task(&id).await {
            Ok(_) => println!("Cancellation request sent for task {task_id}"),
            Err(e) => println!("failed to cancel task: {e}"),
        }
    } else {
        println!("Task cancel requires a running daemon.");
    }
    Ok(())
}

async fn handle_task_retry(task_id: String) -> anyhow::Result<()> {
    let cwd = match std::env::current_dir() {
        Ok(d) => d,
        Err(_) => {
            println!("Task retry requires a running daemon.");
            return Ok(());
        }
    };

    if let Ok(mut client) = DaemonClient::connect(&cwd).await {
        let id = match parse_task_id(&task_id) {
            Ok(id) => id,
            Err(e) => {
                println!("invalid task id '{task_id}': {e}");
                return Ok(());
            }
        };

        match client.retry_task(&id).await {
            Ok(_) => println!("Retry request sent for task {task_id}"),
            Err(e) => println!("failed to retry task: {e}"),
        }
    } else {
        println!("Task retry requires a running daemon.");
    }
    Ok(())
}

fn parse_task_id(s: &str) -> Result<kxai_shared::id::TaskId, String> {
    s.trim().parse().map_err(|e| format!("invalid task id: {e}"))
}
