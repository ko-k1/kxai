use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use clap::Parser;
use kxai_client::discovery;
use kxai_core::event::EventBus;
use kxai_core::runtime::Runtime;
use kxai_core::scheduler::Scheduler;
use kxai_core::validation::ValidationPipeline;
use kxai_core::workflow::WorkflowDriver;
use kxai_infrastructure::fs_repo::FilesystemRepository;
use kxai_infrastructure::repository::{MockRepository, Repository};
use kxai_infrastructure::validation::{
    CommandValidationPipeline, MockValidationPipeline, ValidationConfig,
};
use kxai_infrastructure::workflow::MockWorkflowDriver;
use kxai_shared::protocol::DaemonInfo;
use tokio::net::TcpListener;
use tokio::sync::RwLock;
use tracing::{error, info};

mod config;
mod handler;
mod subscriber;

use config::DaemonConfig;
use handler::{handle_connection, DaemonState};
use subscriber::SubscriberRegistry;

mod http;

#[derive(Parser)]
#[command(name = "kxaid", version, about = "Kxai daemon — TCP backend for CLI/TUI/GUI clients")]
struct Cli {
    #[arg(long, default_value = "42137")]
    port: u16,

    #[arg(long, default_value = "5")]
    workers: usize,

    #[arg(long)]
    repo_path: Option<PathBuf>,

    #[arg(long, default_value = "mock")]
    llm_provider: String,

    #[arg(long, env = "KXAI_LLM_API_KEY")]
    llm_api_key: Option<String>,

    #[arg(long)]
    llm_model: Option<String>,

    #[arg(long)]
    llm_base_url: Option<String>,

    #[arg(long, default_value = "0.7")]
    llm_temperature: f64,

    #[arg(long)]
    http_port: Option<u16>,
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

    // Discover project root from current dir (for config and port file)
    let project_root = std::env::current_dir()?;

    // Load config file, CLI overrides
    let file_config = DaemonConfig::load(&project_root);
    let port = cli.port;
    let workers = cli.workers;
    let repo_path = cli.repo_path.or(file_config.repo_path);
    let llm_provider = if cli.llm_provider == "mock" && file_config.llm_provider.is_some() {
        file_config.llm_provider.as_deref().unwrap_or("mock").to_string()
    } else {
        cli.llm_provider
    };
    let llm_model = cli.llm_model.or(file_config.llm_model);
    let llm_base_url = cli.llm_base_url.or(file_config.llm_base_url);
    let llm_temperature = cli.llm_temperature;
    let http_port = cli.http_port.or(file_config.http_port);

    info!("kxaid v{} starting", env!("CARGO_PKG_VERSION"));

    // ── Initialize Runtime ──

    let event_bus = Arc::new(EventBus::new());
    let scheduler = Arc::new(RwLock::new(Scheduler::new(workers)));

    let (brain, model_name) = create_brain(
        &llm_provider,
        cli.llm_api_key,
        llm_model.as_deref(),
        llm_base_url.as_deref(),
        llm_temperature,
    )?;
    info!("using LLM provider '{llm_provider}' with model '{model_name}'");

    let repo: Arc<dyn Repository> = match &repo_path {
        Some(path) => {
            info!("using filesystem repository: {}", path.display());
            Arc::new(FilesystemRepository::new(path.clone()))
        }
        None => {
            info!("using in-memory mock repository");
            Arc::new(MockRepository::new())
        }
    };
    let validation: Arc<dyn ValidationPipeline> = match &repo_path {
        Some(path) => Arc::new(CommandValidationPipeline::new(
            path.clone(),
            ValidationConfig::default(),
        )),
        None => Arc::new(MockValidationPipeline),
    };
    let workflow_driver: Arc<dyn WorkflowDriver> =
        Arc::new(MockWorkflowDriver::new(repo.clone(), validation.clone()));

    // Reuse AppBehaviorFactory from the CLI init crate
    let behavior_factory = create_behavior_factory(brain.clone(), repo.clone(), model_name);

    let mut runtime = Runtime::new(
        event_bus.clone(),
        scheduler.clone(),
        workflow_driver.clone(),
        behavior_factory,
    );
    let running_agents = runtime.running_agents_arc();
    let tasks = runtime.tasks_arc();
    let cmd_tx = runtime.command_sender();

    let runtime_handle = tokio::spawn(async move {
        runtime.run().await;
    });

    // ── Write port file ──

    let daemon_info = DaemonInfo {
        pid: std::process::id(),
        port,
        version: env!("CARGO_PKG_VERSION").to_string(),
    };
    discovery::write_port_file(&project_root, &daemon_info)?;
    info!("port file written to {}/.kxai/daemon.json", project_root.display());

    // ── Start TCP listener ──

    let addr = format!("127.0.0.1:{port}");
    let listener = TcpListener::bind(&addr).await?;
    info!("daemon listening on {addr}");

    let subs = Arc::new(SubscriberRegistry::new());
    let start_time = Instant::now();

    let daemon_state = Arc::new(DaemonState {
        cmd_tx: cmd_tx.clone(),
        running_agents,
        tasks,
        scheduler: scheduler.clone(),
        event_bus: event_bus.clone(),
        subs: subs.clone(),
        start_time,
    });

    // Optional HTTP server
    let http_handle = if let Some(http_port) = http_port {
        let http_state = daemon_state.clone();
        info!("starting HTTP dashboard on port {http_port}");
        Some(tokio::spawn(async move {
            if let Err(e) = http::start_http_server(http_state, http_port).await {
                error!("HTTP server failed: {e}");
            }
        }))
    } else {
        None
    };

    // ── Accept loop ──

    let accept_handle = tokio::spawn(async move {
        loop {
            match listener.accept().await {
                Ok((stream, peer)) => {
                    info!("new connection from {peer}");
                    let state = daemon_state.clone();
                    tokio::spawn(async move {
                        handle_connection(stream, &*state).await;
                    });
                }
                Err(e) => {
                    error!("accept error: {e}");
                }
            }
        }
    });

    // ── Wait for shutdown ──

    tokio::signal::ctrl_c().await?;
    info!("received ctrl-c, shutting down daemon");

    if let Err(e) = cmd_tx.send(kxai_core::runtime::RuntimeCommand::Shutdown).await {
        error!("failed to send shutdown: {e}");
    }

    accept_handle.abort();
    if let Some(h) = http_handle {
        h.abort();
    }

    match runtime_handle.await {
        Ok(_) => info!("runtime shut down cleanly"),
        Err(e) => error!("runtime task failed: {e}"),
    }

    discovery::remove_port_file(&project_root);
    info!("daemon stopped");
    Ok(())
}

// ── Inline brain/behavior factory setup ──
// Replicating the essential pieces from CLI's init.rs to avoid circular deps.

use std::sync::Arc as StdArc;

use kxai_agents::MockWorkerAgent;
use kxai_core::agent::{AgentBehavior, BehaviorCreationError, BehaviorFactory};
use kxai_infrastructure::llm::{
    Brain, MockBrain, OpenAiCompatibleBrain, OpencodeBrain,
};
use kxai_infrastructure::llm::opencode::OpencodeConfig;
use kxai_infrastructure::llm::openai_compat::OpenAiCompatConfig;
use kxai_shared::id::AgentId;
use kxai_shared::task::Task;

fn create_brain(
    provider: &str,
    api_key: Option<String>,
    model: Option<&str>,
    base_url: Option<&str>,
    temperature: f64,
) -> anyhow::Result<(StdArc<dyn Brain>, String)> {
    if provider == "mock" {
        return Ok((StdArc::new(MockBrain), "mock-brain".into()));
    }

    if provider == "opencode" {
        let password = api_key.clone().unwrap_or_default();
        let model = model.unwrap_or("default").to_string();
        return Ok((
            StdArc::new(OpencodeBrain::new(OpencodeConfig {
                base_url: base_url.unwrap_or("http://localhost:4096").to_string(),
                password,
                model: model.clone(),
                max_tokens: 4000,
                temperature,
            })),
            model,
        ));
    }

    // OpenAI-compatible fallback
    let resolved_model = model.unwrap_or("gpt-4o").to_string();
    let resolved_base_url = base_url.unwrap_or("https://api.openai.com/v1").to_string();
    let resolved_key = api_key.unwrap_or_default();

    Ok((
        StdArc::new(OpenAiCompatibleBrain::new(OpenAiCompatConfig {
            base_url: resolved_base_url,
            api_key: resolved_key,
            model: resolved_model.clone(),
            provider_name: provider.to_string(),
            temperature,
        })?),
        resolved_model,
    ))
}

pub struct AppBehaviorFactory {
    brain: StdArc<dyn Brain>,
    repo: StdArc<dyn Repository>,
    model_name: String,
}

impl AppBehaviorFactory {
    fn new(brain: StdArc<dyn Brain>, repo: StdArc<dyn Repository>, model_name: String) -> Self {
        Self { brain, repo, model_name }
    }
}

#[async_trait::async_trait]
impl BehaviorFactory for AppBehaviorFactory {
    async fn create_behavior(
        &self,
        task: &Task,
        agent_id: AgentId,
    ) -> Result<Box<dyn AgentBehavior>, BehaviorCreationError> {
        let agent = MockWorkerAgent::new(
            task.clone(),
            agent_id,
            self.brain.clone(),
            self.repo.clone(),
            self.model_name.clone(),
        )
        .map_err(|e| -> BehaviorCreationError { e.into() })?;
        Ok(Box::new(agent))
    }
}

fn create_behavior_factory(
    brain: StdArc<dyn Brain>,
    repo: StdArc<dyn Repository>,
    model_name: String,
) -> StdArc<dyn BehaviorFactory> {
    StdArc::new(AppBehaviorFactory::new(brain, repo, model_name))
}
