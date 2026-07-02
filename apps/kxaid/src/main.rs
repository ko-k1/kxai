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
use kxai_shared::error::ProviderErrorKind;
use kxai_shared::protocol::DaemonInfo;
use kxai_shared::protocol::ProviderReadinessState;
use tokio::net::TcpListener;
use tokio::sync::RwLock;
use tracing::{error, info};

mod config;
mod handler;
mod provider_health;
mod subscriber;

use config::DaemonConfig;
use handler::{DaemonState, handle_connection};
use provider_health::{HealthTrackingBackend, ProviderHealth, UnavailableBackend, initial_status};
use subscriber::SubscriberRegistry;

mod http;

#[derive(Parser)]
#[command(
    name = "kxaid",
    version,
    about = "Kxai daemon — TCP backend for CLI/TUI/GUI clients"
)]
struct Cli {
    #[arg(long, default_value = "42137")]
    port: u16,

    #[arg(long, default_value = "5")]
    workers: usize,

    #[arg(long)]
    repo_path: Option<PathBuf>,

    #[arg(
        long,
        help = "LLM provider (openai, anthropic, gemini, deepseek, groq, lm-studio, ollama, openrouter, z-ai, 302-ai, opencode, opencode-proxy, opencode-zen)"
    )]
    llm_provider: Option<String>,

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
    dotenvy::dotenv().ok();

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let cli = Cli::parse();

    // Discover project root by walking up from current dir
    // Always use the current working directory for the .kxai config directory.
    // Walking up via find_project_root can land on an ancestor project,
    // which silently prevents .kxai from being created where the user ran kxaid.
    let project_root = std::env::current_dir()?;

    // ── Generate config template (once) ──
    // Do this early so .kxai/ templates exist even if startup fails.
    if let Err(e) = kxai_infrastructure::agent_profiles::generate_config_template(&project_root) {
        error!("Failed to create .kxai config directory: {e}");
        return Err(e.into());
    }

    // Load .kxai/.env if it exists (after generate_config_template ensures .kxai/ exists)
    let kxai_env = project_root.join(".kxai/.env");
    if kxai_env.exists() {
        dotenvy::from_path(kxai_env).ok();
    }

    // Load config file, CLI overrides
    let file_config = DaemonConfig::load(&project_root);
    let port = file_config.port.unwrap_or(cli.port);
    let workers = file_config.workers.unwrap_or(cli.workers);
    let repo_path = cli.repo_path.or(file_config.repo_path);
    let llm_provider = cli
        .llm_provider
        .or(file_config.llm_provider)
        .ok_or_else(|| {
            anyhow::anyhow!("no LLM provider specified. Use --llm-provider or set llm_provider in .kxai/kxai.toml")
        })?;
    let configured_api_key = cli.llm_api_key.or(file_config.llm_api_key);
    let llm_api_key =
        kxai_infrastructure::llm::provider::resolve_api_key(&llm_provider, configured_api_key)
            .or_else(|| {
                std::env::var("KXAI_LLM_API_KEY")
                    .ok()
                    .filter(|k| !k.is_empty())
            });
    let llm_model = cli.llm_model.or(file_config.llm_model);
    let llm_base_url = cli.llm_base_url.or(file_config.llm_base_url);
    let llm_temperature = file_config.llm_temperature.unwrap_or(cli.llm_temperature);
    let http_port = cli.http_port.or(file_config.http_port).unwrap_or(42138);

    info!("kxaid v{} starting", env!("CARGO_PKG_VERSION"));

    // ── Initialize Runtime ──

    let event_bus = Arc::new(EventBus::new());
    let scheduler = Arc::new(RwLock::new(Scheduler::new(workers)));

    let configured_model = llm_model
        .clone()
        .or_else(|| provider::provider_default_model(&llm_provider).map(str::to_string));
    let configured_base_url = llm_base_url
        .clone()
        .or_else(|| provider::provider_default_base_url(&llm_provider).map(str::to_string));
    let missing_api_key = provider::provider_needs_api_key(&llm_provider)
        && llm_api_key
            .as_deref()
            .map(str::trim)
            .filter(|key| !key.is_empty())
            .is_none();
    let provider_health = Arc::new(ProviderHealth::new(initial_status(
        llm_provider.clone(),
        configured_model.clone(),
        configured_base_url,
        if missing_api_key {
            ProviderReadinessState::MissingApiKey
        } else {
            ProviderReadinessState::Configured
        },
        missing_api_key.then_some(ProviderErrorKind::Auth),
        missing_api_key.then(|| {
            format!(
                "API key required for '{llm_provider}'. Provide --llm-api-key or set KXAI_LLM_API_KEY"
            )
        }),
    )));

    let backend: Arc<dyn kxai_infrastructure::llm::SamplingBackend>;
    let model_name: String;
    match provider::create_backend(
        &llm_provider,
        llm_api_key.clone(),
        llm_model.as_deref(),
        llm_base_url.as_deref(),
        llm_temperature,
    ) {
        Ok((b, m)) => {
            let raw_backend: Arc<dyn kxai_infrastructure::llm::SamplingBackend> = Arc::from(b);
            backend = Arc::new(HealthTrackingBackend::new(
                raw_backend,
                provider_health.clone(),
            ));
            model_name = m;
        }
        Err(err) => {
            let message = err.to_string();
            let state = if missing_api_key || message.contains("API key required") {
                ProviderReadinessState::MissingApiKey
            } else {
                ProviderReadinessState::InvalidConfig
            };
            let kind = if matches!(state, ProviderReadinessState::MissingApiKey) {
                ProviderErrorKind::Auth
            } else {
                ProviderErrorKind::InvalidRequest
            };
            provider_health
                .mark_startup_error(state, kind, message.clone())
                .await;
            let raw_backend: Arc<dyn kxai_infrastructure::llm::SamplingBackend> =
                Arc::new(UnavailableBackend::new(llm_provider.clone(), kind, message));
            backend = Arc::new(HealthTrackingBackend::new(
                raw_backend,
                provider_health.clone(),
            ));
            model_name = configured_model.unwrap_or_else(|| "unavailable".to_string());
        }
    }
    info!("using LLM provider '{llm_provider}' with model '{model_name}'");

    let repo: Arc<dyn Repository> = match &repo_path {
        Some(path) => {
            info!("using filesystem repository: {}", path.display());
            Arc::new(FilesystemRepository::create(
                path.clone(),
                file_config.sandbox,
            ))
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

    // Load agent profiles from .kxai/agents.toml
    let agent_profiles = kxai_infrastructure::agent_profiles::load_agent_profiles(&project_root);
    if !agent_profiles.is_empty() {
        info!("loaded {} agent profiles", agent_profiles.len());
    }

    let behavior_factory = create_behavior_factory(
        backend.clone(),
        repo.clone(),
        model_name,
        llm_provider.clone(),
        llm_api_key.clone(),
        agent_profiles,
    );

    let mut runtime = Runtime::new(
        event_bus.clone(),
        scheduler.clone(),
        workflow_driver.clone(),
        behavior_factory.clone(),
    );
    let running_agents = runtime.running_agents_arc();
    let tasks = runtime.tasks_arc();
    let _cmd_tx = runtime.command_sender();
    behavior_factory.set_runtime_channel(_cmd_tx.clone(), event_bus.clone());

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
    info!(
        "port file written to {}/.kxai/daemon.json",
        project_root.display()
    );

    // ── Start TCP listener ──

    let addr = format!("127.0.0.1:{port}");
    let listener = TcpListener::bind(&addr).await?;
    info!("daemon listening on {addr}");

    let subs = Arc::new(SubscriberRegistry::new());
    subs.spawn_fan_out(&event_bus);
    let start_time = Instant::now();

    let daemon_state = Arc::new(DaemonState {
        cmd_tx: _cmd_tx.clone(),
        running_agents,
        tasks,
        scheduler: scheduler.clone(),
        event_bus: event_bus.clone(),
        subs: subs.clone(),
        start_time,
        project_root: project_root.clone(),
        llm_provider,
        llm_api_key,
        llm_model,
        llm_base_url,
        llm_temperature,
        provider_health,
    });

    // Optional HTTP server
    let http_handle = {
        let http_state = daemon_state.clone();
        info!("HTTP dashboard at http://127.0.0.1:{http_port}");
        Some(tokio::spawn(async move {
            if let Err(e) = http::start_http_server(http_state, http_port).await {
                error!("HTTP server failed: {e}");
            }
        }))
    };

    // ── Accept loop ──

    let accept_handle = tokio::spawn(async move {
        loop {
            match listener.accept().await {
                Ok((stream, peer)) => {
                    info!("new connection from {peer}");
                    let state = daemon_state.clone();
                    tokio::spawn(async move {
                        handle_connection(stream, &state).await;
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

    if let Err(e) = _cmd_tx
        .send(kxai_core::runtime::RuntimeCommand::Shutdown)
        .await
    {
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

// ── Backend creation (via shared provider module) ──

use kxai_agents::factory::AppBehaviorFactory;
use kxai_infrastructure::llm::{SamplingBackend, provider};

fn create_behavior_factory(
    backend: Arc<dyn SamplingBackend>,
    repo: Arc<dyn Repository>,
    model_name: String,
    default_provider: String,
    default_api_key: Option<String>,
    agent_profiles: std::collections::HashMap<String, kxai_core::agent::AgentProfile>,
) -> Arc<AppBehaviorFactory> {
    if agent_profiles.is_empty() {
        Arc::new(AppBehaviorFactory::new(
            backend,
            repo,
            model_name,
            default_provider,
            default_api_key,
        ))
    } else {
        Arc::new(AppBehaviorFactory::with_profiles(
            backend,
            repo,
            model_name,
            default_provider,
            default_api_key,
            agent_profiles,
        ))
    }
}
