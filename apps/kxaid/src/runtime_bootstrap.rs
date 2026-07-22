use std::collections::HashMap;
use std::sync::Arc;

use kxai_agents::factory::AppBehaviorFactory;
use kxai_core::agent::AgentProfile;
use kxai_core::event::EventBus;
use kxai_core::runtime::{Runtime, RuntimeCommand};
use kxai_core::scheduler::Scheduler;
use kxai_core::validation::ValidationPipeline;
use kxai_core::workflow::WorkflowDriver;
use kxai_infrastructure::fs_repo::FilesystemRepository;
use kxai_infrastructure::llm::{SamplingBackend, provider};
use kxai_infrastructure::repository::{MockRepository, Repository};
use kxai_infrastructure::validation::{
    CommandValidationPipeline, MockValidationPipeline, ValidationConfig,
};
use kxai_infrastructure::workflow::MockWorkflowDriver;
use kxai_shared::error::ProviderErrorKind;
use kxai_shared::id::{AgentId, TaskId};
use kxai_shared::protocol::ProviderReadinessState;
use kxai_shared::task::Task;
use tokio::sync::{RwLock, mpsc};
use tokio::task::JoinHandle;
use tracing::info;

use crate::config::ResolvedDaemonConfig;
use crate::provider_health::{
    HealthTrackingBackend, ProviderHealth, UnavailableBackend, initial_status,
};

pub struct RuntimeBootstrap {
    pub event_bus: Arc<EventBus>,
    pub scheduler: Arc<RwLock<Scheduler>>,
    pub running_agents: Arc<RwLock<HashMap<AgentId, TaskId>>>,
    pub tasks: Arc<RwLock<HashMap<TaskId, Task>>>,
    pub cmd_tx: mpsc::Sender<RuntimeCommand>,
    pub provider_health: Arc<ProviderHealth>,
    pub behavior_factory: Arc<AppBehaviorFactory>,
    pub runtime_handle: JoinHandle<()>,
}

pub async fn bootstrap_runtime(config: &ResolvedDaemonConfig) -> RuntimeBootstrap {
    try_bootstrap_runtime(config)
        .await
        .expect("failed to initialize daemon runtime")
}

/// Fallible runtime bootstrap used by process boundaries so startup errors are
/// returned to the caller instead of panicking.
pub async fn try_bootstrap_runtime(
    config: &ResolvedDaemonConfig,
) -> anyhow::Result<RuntimeBootstrap> {
    let event_bus = Arc::new(EventBus::new());
    let scheduler = Arc::new(RwLock::new(Scheduler::new(config.workers)));

    let configured_model = config
        .llm_model
        .clone()
        .or_else(|| provider::provider_default_model(&config.llm_provider).map(str::to_string));
    let configured_base_url = config
        .llm_base_url
        .clone()
        .or_else(|| provider::provider_default_base_url(&config.llm_provider).map(str::to_string));
    let missing_api_key = provider::provider_needs_api_key(&config.llm_provider)
        && provider::resolve_api_key(&config.llm_provider, config.llm_api_key.clone()).is_none()
        && std::env::var("KXAI_LLM_API_KEY")
            .ok()
            .filter(|key| !key.trim().is_empty())
            .is_none();
    let provider_health = Arc::new(ProviderHealth::new(initial_status(
        config.llm_provider.clone(),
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
                "API key required for '{}'. Provide --llm-api-key or set KXAI_LLM_API_KEY",
                config.llm_provider
            )
        }),
    )));

    let backend: Arc<dyn SamplingBackend>;
    let model_name: String;
    match provider::create_backend(
        &config.llm_provider,
        config.llm_api_key.clone(),
        config.llm_model.as_deref(),
        config.llm_base_url.as_deref(),
        config.llm_temperature,
    ) {
        Ok((b, m)) => {
            let raw_backend: Arc<dyn SamplingBackend> = Arc::from(b);
            backend = Arc::new(HealthTrackingBackend::new(
                raw_backend,
                provider_health.clone(),
            ));
            model_name = m;
        }
        Err(err) => {
            let message = err.to_string();
            let state = if missing_api_key {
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
            let raw_backend: Arc<dyn SamplingBackend> = Arc::new(UnavailableBackend::new(
                config.llm_provider.clone(),
                kind,
                message,
            ));
            backend = Arc::new(HealthTrackingBackend::new(
                raw_backend,
                provider_health.clone(),
            ));
            model_name = configured_model.unwrap_or_else(|| "unavailable".to_string());
        }
    }
    info!(
        "using LLM provider '{}' with model '{}'",
        config.llm_provider, model_name
    );

    let repo: Arc<dyn Repository> = match &config.repo_path {
        Some(path) => {
            info!("using filesystem repository: {}", path.display());
            Arc::new(FilesystemRepository::try_create(
                path.clone(),
                config.sandbox,
            )?)
        }
        None => {
            info!("using in-memory mock repository");
            Arc::new(MockRepository::new())
        }
    };
    let validation: Arc<dyn ValidationPipeline> = match &config.repo_path {
        Some(path) => Arc::new(CommandValidationPipeline::new(
            path.clone(),
            ValidationConfig::default(),
        )),
        None => Arc::new(MockValidationPipeline),
    };
    let workflow_driver: Arc<dyn WorkflowDriver> =
        Arc::new(MockWorkflowDriver::new(repo.clone(), validation.clone()));

    let mut agent_profiles =
        kxai_infrastructure::agent_profiles::load_agent_profiles(&config.project_root);
    for profile in agent_profiles.values_mut() {
        profile.context_window = profile.context_window.or(config.context_window);
    }
    if !agent_profiles.is_empty() {
        info!("loaded {} agent profiles", agent_profiles.len());
    }

    let behavior_factory = create_behavior_factory(
        backend.clone(),
        repo.clone(),
        model_name,
        config.llm_provider.clone(),
        config.llm_api_key.clone(),
        config.context_window,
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
    let cmd_tx = runtime.command_sender();
    behavior_factory.set_runtime_channel(cmd_tx.clone(), event_bus.clone());

    let runtime_handle = tokio::spawn(async move {
        runtime.run().await;
    });

    Ok(RuntimeBootstrap {
        event_bus,
        scheduler,
        running_agents,
        tasks,
        cmd_tx,
        provider_health,
        behavior_factory,
        runtime_handle,
    })
}

fn create_behavior_factory(
    backend: Arc<dyn SamplingBackend>,
    repo: Arc<dyn Repository>,
    model_name: String,
    default_provider: String,
    default_api_key: Option<String>,
    default_context_window: Option<u64>,
    agent_profiles: HashMap<String, AgentProfile>,
) -> Arc<AppBehaviorFactory> {
    Arc::new(AppBehaviorFactory::with_profiles_and_context(
        backend,
        repo,
        model_name,
        default_provider,
        default_api_key,
        default_context_window,
        agent_profiles,
    ))
}
