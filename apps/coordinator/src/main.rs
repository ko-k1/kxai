use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use clap::Parser;
use kxai_agents::MockWorkerAgent;
use kxai_core::agent::{AgentBehavior, BehaviorFactory};
use kxai_core::event::EventBus;
use kxai_core::runtime::Runtime;
use kxai_core::scheduler::Scheduler;
use kxai_core::validation::ValidationPipeline;
use kxai_core::workflow::WorkflowDriver;
use kxai_infrastructure::fs_repo::FilesystemRepository;
use kxai_infrastructure::llm::MockBrain;
use kxai_infrastructure::repository::{MockRepository, Repository};
use kxai_infrastructure::validation::{
    CommandValidationPipeline, MockValidationPipeline, ValidationConfig,
};
use kxai_infrastructure::workflow::MockWorkflowDriver;
use kxai_shared::event::Event;
use kxai_shared::id::AgentId;
use kxai_shared::task::{ContextRef, Task, TaskBudget, TaskKind};
use tokio::sync::RwLock;
use tracing::{error, info};

#[derive(Parser)]
#[command(name = "kxai-coordinator")]
struct Cli {
    #[arg(long)]
    task: Option<String>,

    #[arg(
        long,
        value_delimiter = ',',
        help = "Repository-relative target file paths"
    )]
    targets: Vec<PathBuf>,

    #[arg(long, default_value = "implement")]
    kind: String,

    #[arg(long, default_value = "5")]
    workers: usize,

    #[arg(long)]
    repo_path: Option<PathBuf>,

    #[arg(long, default_value = "3")]
    retry_limit: u8,

    #[arg(
        long,
        help = "Timeout in seconds to wait for task completion before force shutdown"
    )]
    timeout: Option<u64>,
}

struct AppBehaviorFactory {
    brain: Arc<MockBrain>,
    repo: Arc<dyn Repository>,
}

impl AppBehaviorFactory {
    fn new(brain: Arc<MockBrain>, repo: Arc<dyn Repository>) -> Self {
        Self { brain, repo }
    }
}

#[async_trait::async_trait]
impl BehaviorFactory for AppBehaviorFactory {
    async fn create_behavior(
        &self,
        task: &Task,
        agent_id: AgentId,
    ) -> Result<Box<dyn AgentBehavior>, kxai_core::agent::BehaviorCreationError> {
        Ok(Box::new(MockWorkerAgent::new(
            task.clone(),
            agent_id,
            self.brain.clone(),
            self.repo.clone(),
        )))
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let cli = Cli::parse();

    // Validate targets for path traversal
    for target in &cli.targets {
        if target.is_absolute() {
            anyhow::bail!("target path must be relative, got: {}", target.display());
        }
        for component in target.components() {
            if matches!(component, std::path::Component::ParentDir) {
                anyhow::bail!("target path contains '..', which is not allowed: {}", target.display());
            }
        }
    }

    let event_bus = Arc::new(EventBus::new());
    let scheduler = Arc::new(RwLock::new(Scheduler::new(cli.workers)));

    let brain = Arc::new(MockBrain);
    let repo: Arc<dyn Repository> = match &cli.repo_path {
        Some(path) => {
            info!("using filesystem repository: {}", path.display());
            Arc::new(FilesystemRepository::new(path.clone()))
        }
        None => {
            info!("using in-memory mock repository");
            Arc::new(MockRepository::new())
        }
    };
    let validation: Arc<dyn ValidationPipeline> = match &cli.repo_path {
        Some(path) => Arc::new(CommandValidationPipeline::new(
            path.clone(),
            ValidationConfig {
                timeout: Duration::from_secs(cli.timeout.unwrap_or(120)),
                ..ValidationConfig::default()
            },
        )),
        None => Arc::new(MockValidationPipeline),
    };
    let workflow_driver: Arc<dyn WorkflowDriver> =
        Arc::new(MockWorkflowDriver::new(repo.clone(), validation.clone()));

    let behavior_factory: Arc<dyn BehaviorFactory> =
        Arc::new(AppBehaviorFactory::new(brain.clone(), repo.clone()));

    let mut runtime = Runtime::new(
        event_bus.clone(),
        scheduler.clone(),
        workflow_driver.clone(),
        behavior_factory.clone(),
    );
    let cmd_tx = runtime.command_sender();

    let runtime_handle = tokio::spawn(async move {
        runtime.run().await;
    });

    if let Some(description) = cli.task {
        if cli.targets.is_empty() {
            anyhow::bail!("at least one --targets path is required when --task is set");
        }

        let kind = match cli.kind.to_lowercase().as_str() {
            "fix" => TaskKind::Fix,
            "refactor" => TaskKind::Refactor,
            "review" => TaskKind::Review,
            "test" => TaskKind::Test,
            _ => TaskKind::Implement,
        };

        let task = Task {
            id: kxai_shared::id::TaskId::new(),
            description: description.clone(),
            kind,
            state: kxai_shared::task::TaskState::Pending,
            priority: 100,
            dependencies: vec![],
            owner: None,
            context_refs: cli
                .targets
                .iter()
                .map(|target| ContextRef {
                    kind: kxai_shared::task::ContextKind::File,
                    id: target.to_string_lossy().to_string(),
                    scope: kxai_shared::task::Scope::ReadWrite,
                })
                .collect(),
            budget: TaskBudget {
                max_retries: cli.retry_limit,
                ..TaskBudget::default()
            },
            created_at: chrono::Utc::now(),
            deadline: None,
        };

        let task_id = task.id;
        info!("submitting task: {} ({})", task_id, description);
        cmd_tx
            .send(kxai_core::runtime::RuntimeCommand::SubmitTask(task))
            .await?;

        let mut event_rx = event_bus.subscribe(kxai_shared::id::AgentId::new());
        let completion_waiter = async {
            loop {
                match event_rx.recv().await {
                    Ok(Event::TaskCompleted(event_task_id, _))
                    | Ok(Event::TaskFailed(event_task_id, _))
                        if event_task_id == task_id =>
                    {
                        break;
                    }
                    Ok(_) => continue,
                    Err(_) => break,
                }
            }
        };

        if let Some(timeout_secs) = cli.timeout {
            match tokio::time::timeout(Duration::from_secs(timeout_secs), completion_waiter).await {
                Ok(_) => info!("task completed before timeout"),
                Err(_) => info!("timeout reached waiting for task completion"),
            }
        } else {
            completion_waiter.await;
            info!("task completed");
        }

        info!("shutting down gracefully");
        if let Err(e) = cmd_tx
            .send(kxai_core::runtime::RuntimeCommand::Shutdown)
            .await
        {
            error!("failed to send Shutdown command: {}", e);
        }
    } else {
        info!("no task specified, waiting for ctrl-c");
        tokio::signal::ctrl_c().await?;
        info!("received ctrl-c, shutting down gracefully");
        if let Err(e) = cmd_tx
            .send(kxai_core::runtime::RuntimeCommand::Shutdown)
            .await
        {
            error!("failed to send Shutdown command: {}", e);
        }
    }

    match runtime_handle.await {
        Ok(_) => {}
        Err(e) => {
            error!("runtime task failed: {e}");
            std::process::exit(1);
        }
    }
    Ok(())
}
