use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use kxai_agents::factory::AppBehaviorFactory;
use kxai_client::discovery;
use kxai_core::event::EventBus;
use kxai_core::runtime::{Runtime, RuntimeCommand};
use kxai_core::scheduler::Scheduler;
use kxai_core::validation::ValidationPipeline;
use kxai_core::workflow::WorkflowDriver;
use kxai_infrastructure::fs_repo::FilesystemRepository;
use kxai_infrastructure::llm::provider;
use kxai_infrastructure::repository::{MockRepository, Repository};
use kxai_infrastructure::validation::{
    CommandValidationPipeline, MockValidationPipeline, ValidationConfig,
};
use kxai_infrastructure::workflow::MockWorkflowDriver;
use serde::Deserialize;
use tokio::sync::RwLock;
use tokio::sync::mpsc;
use tracing::info;

pub struct CliConfig {
    pub llm_provider: Option<String>,
    pub llm_api_key: Option<String>,
    pub llm_model: Option<String>,
    pub llm_base_url: Option<String>,
    pub llm_temperature: Option<f64>,
    pub repo_path: Option<PathBuf>,
    pub workers: Option<usize>,
    pub timeout: Option<u64>,
    pub sandbox: Option<kxai_infrastructure::sandbox::SandboxConfig>,
}

/// Flat kxai.toml config file at .kxai/ (project root).
/// CLI args override these values in CliConfig.
#[derive(Debug, Clone, Deserialize)]
struct FileConfig {
    llm_provider: Option<String>,
    llm_api_key: Option<String>,
    llm_model: Option<String>,
    llm_base_url: Option<String>,
    llm_temperature: Option<f64>,
    repo_path: Option<PathBuf>,
    workers: Option<usize>,
    timeout: Option<u64>,
    sandbox: Option<kxai_infrastructure::sandbox::SandboxConfig>,
}

impl FileConfig {
    fn load() -> Option<Self> {
        let cwd = std::env::current_dir().ok()?;
        let root = discovery::find_project_root(&cwd)?;
        let contents = std::fs::read_to_string(root.join(".kxai/kxai.toml")).ok()?;
        toml::from_str(&contents).ok()
    }
}

/// Merge file config into CLI-provided config.
/// CLI args (explicit) override .kxai/kxai.toml values.
fn resolve_config(config: CliConfig) -> CliConfig {
    let Some(file) = FileConfig::load() else {
        return config;
    };

    CliConfig {
        llm_provider: config.llm_provider.or(file.llm_provider),
        llm_api_key: config.llm_api_key.or(file.llm_api_key),
        llm_model: config.llm_model.or(file.llm_model),
        llm_base_url: config.llm_base_url.or(file.llm_base_url),
        llm_temperature: config.llm_temperature.or(file.llm_temperature),
        repo_path: config.repo_path.or(file.repo_path),
        workers: config.workers.or(file.workers),
        timeout: config.timeout.or(file.timeout),
        sandbox: config.sandbox.or(file.sandbox),
    }
}

pub struct RuntimeContext {
    pub cmd_tx: mpsc::Sender<RuntimeCommand>,
    pub event_bus: Arc<EventBus>,
    pub scheduler: Arc<RwLock<Scheduler>>,
    pub runtime_handle: tokio::task::JoinHandle<()>,
}

// ── Runtime initialization ──────────────────────────────────────────

pub async fn initialize_runtime(config: CliConfig) -> anyhow::Result<RuntimeContext> {
    let config = resolve_config(config);
    let event_bus = Arc::new(EventBus::new());

    // Discover project root for agent profiles
    let project_root = std::env::current_dir()?;
    kxai_infrastructure::agent_profiles::generate_config_template(&project_root)
        .map_err(|e| anyhow::anyhow!("Failed to create .kxai config directory: {e}"))?;
    let agent_profiles = kxai_infrastructure::agent_profiles::load_agent_profiles(&project_root);
    let scheduler = Arc::new(RwLock::new(Scheduler::new(config.workers.unwrap_or(5))));

    let backend: Arc<dyn kxai_infrastructure::llm::SamplingBackend>;
    let model_name: String;
    let default_provider: String;
    {
        let provider_name = config.llm_provider.as_deref().ok_or_else(|| {
        anyhow::anyhow!("no LLM provider specified. Use --llm-provider or set llm_provider in .kxai/kxai.toml")
    })?;
        let api_key = provider::resolve_api_key(provider_name, config.llm_api_key).or_else(|| {
            std::env::var("KXAI_LLM_API_KEY")
                .ok()
                .filter(|k| !k.is_empty())
        });
        let (b, m) = provider::create_backend(
            provider_name,
            api_key,
            config.llm_model.as_deref(),
            config.llm_base_url.as_deref(),
            config.llm_temperature.unwrap_or(0.7),
        )?;
        backend = Arc::from(b);
        model_name = m;
        default_provider = provider_name.to_string();
    }
    info!(
        "using LLM provider '{}' with model '{}'",
        config.llm_provider.as_deref().unwrap_or("unknown"),
        model_name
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
            ValidationConfig {
                timeout: Duration::from_secs(config.timeout.unwrap_or(120)),
                ..ValidationConfig::default()
            },
        )),
        None => Arc::new(MockValidationPipeline),
    };
    let workflow_driver: Arc<dyn WorkflowDriver> =
        Arc::new(MockWorkflowDriver::new(repo.clone(), validation.clone()));

    let behavior_factory = if agent_profiles.is_empty() {
        Arc::new(AppBehaviorFactory::new(
            backend.clone(),
            repo.clone(),
            model_name,
            default_provider.clone(),
            None,
        ))
    } else {
        info!("loaded {} agent profiles", agent_profiles.len());
        Arc::new(AppBehaviorFactory::with_profiles(
            backend.clone(),
            repo.clone(),
            model_name,
            default_provider,
            None,
            agent_profiles,
        ))
    };

    let mut runtime = Runtime::new(
        event_bus.clone(),
        scheduler.clone(),
        workflow_driver.clone(),
        behavior_factory.clone(),
    );
    let cmd_tx = runtime.command_sender();
    behavior_factory.set_runtime_channel(cmd_tx.clone(), event_bus.clone());

    let runtime_handle = tokio::spawn(async move {
        runtime.run().await;
    });

    Ok(RuntimeContext {
        cmd_tx,
        event_bus,
        scheduler,
        runtime_handle,
    })
}
