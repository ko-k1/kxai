use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use kxai_agents::MockWorkerAgent;
use kxai_core::agent::{AgentBehavior, BehaviorCreationError, BehaviorFactory};
use kxai_core::event::EventBus;
use kxai_core::runtime::{Runtime, RuntimeCommand};
use kxai_core::scheduler::Scheduler;
use kxai_core::validation::ValidationPipeline;
use kxai_core::workflow::WorkflowDriver;
use kxai_infrastructure::fs_repo::FilesystemRepository;
use kxai_infrastructure::llm::{
    AnthropicBrain, Brain, GeminiBrain, MockBrain, OpenAiCompatibleBrain, OpencodeBrain,
};
use kxai_infrastructure::llm::anthropic::AnthropicConfig;
use kxai_infrastructure::llm::gemini::GeminiConfig;
use kxai_infrastructure::llm::opencode::OpencodeConfig;
use kxai_infrastructure::llm::openai_compat::OpenAiCompatConfig;
use kxai_infrastructure::repository::{MockRepository, Repository};
use kxai_infrastructure::validation::{
    CommandValidationPipeline, MockValidationPipeline, ValidationConfig,
};
use kxai_infrastructure::workflow::MockWorkflowDriver;
use kxai_shared::id::AgentId;
use kxai_shared::task::Task;
use tokio::sync::RwLock;
use tokio::sync::mpsc;
use tracing::info;

pub struct CliConfig {
    pub llm_provider: String,
    pub llm_api_key: Option<String>,
    pub llm_model: Option<String>,
    pub llm_base_url: Option<String>,
    pub llm_temperature: f64,
    pub repo_path: Option<PathBuf>,
    pub workers: usize,
    pub timeout: Option<u64>,
}

pub struct RuntimeContext {
    pub cmd_tx: mpsc::Sender<RuntimeCommand>,
    pub event_bus: Arc<EventBus>,
    pub scheduler: Arc<RwLock<Scheduler>>,
    pub runtime_handle: tokio::task::JoinHandle<()>,
}

// ── AppBehaviorFactory ──────────────────────────────────────────────

pub struct AppBehaviorFactory {
    brain: Arc<dyn Brain>,
    repo: Arc<dyn Repository>,
    model_name: String,
}

impl AppBehaviorFactory {
    pub fn new(brain: Arc<dyn Brain>, repo: Arc<dyn Repository>, model_name: String) -> Self {
        Self {
            brain,
            repo,
            model_name,
        }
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

// ── Provider presets ────────────────────────────────────────────────

struct ProviderDefaults {
    base_url: &'static str,
    model: &'static str,
    needs_key: bool,
}

const PROVIDER_PRESETS: &[(&str, ProviderDefaults)] = &[
    (
        "openai",
        ProviderDefaults {
            base_url: "https://api.openai.com/v1",
            model: "gpt-4o",
            needs_key: true,
        },
    ),
    (
        "anthropic",
        ProviderDefaults {
            base_url: "https://api.anthropic.com",
            model: "claude-sonnet-4-20250514",
            needs_key: true,
        },
    ),
    (
        "gemini",
        ProviderDefaults {
            base_url: "https://generativelanguage.googleapis.com",
            model: "gemini-2.5-flash",
            needs_key: true,
        },
    ),
    (
        "deepseek",
        ProviderDefaults {
            base_url: "https://api.deepseek.com/v1",
            model: "deepseek-chat",
            needs_key: true,
        },
    ),
    (
        "groq",
        ProviderDefaults {
            base_url: "https://api.groq.com/openai/v1",
            model: "mixtral-8x7b-32768",
            needs_key: true,
        },
    ),
    (
        "lm-studio",
        ProviderDefaults {
            base_url: "http://localhost:1234/v1",
            model: "local-model",
            needs_key: false,
        },
    ),
    (
        "ollama",
        ProviderDefaults {
            base_url: "http://localhost:11434/v1",
            model: "llama3.2",
            needs_key: false,
        },
    ),
    (
        "openrouter",
        ProviderDefaults {
            base_url: "https://openrouter.ai/api/v1",
            model: "auto",
            needs_key: true,
        },
    ),
    (
        "z-ai",
        ProviderDefaults {
            base_url: "https://api.z.ai/v1",
            model: "default",
            needs_key: true,
        },
    ),
    (
        "302-ai",
        ProviderDefaults {
            base_url: "https://api.302.ai/v1",
            model: "default",
            needs_key: true,
        },
    ),
];

// ── Key resolution helpers ──────────────────────────────────────────

fn resolve_opencode_key(config: &CliConfig) -> anyhow::Result<String> {
    config
        .llm_api_key
        .clone()
        .or_else(|| std::env::var("OPENCODE_API_KEY").ok().filter(|k| !k.is_empty()))
        .or_else(|| std::env::var("KXAI_LLM_API_KEY").ok().filter(|k| !k.is_empty()))
        .ok_or_else(|| {
            anyhow::anyhow!(
                "API key required for 'opencode'. Provide --llm-api-key, set OPENCODE_API_KEY, or set KXAI_LLM_API_KEY"
            )
        })
}

fn resolve_api_key(config: &CliConfig, provider: &str) -> Option<String> {
    config.llm_api_key.clone().or_else(|| {
        let var_name = format!("{}_API_KEY", provider.to_uppercase().replace('-', "_"));
        std::env::var(&var_name).ok().filter(|k| !k.is_empty())
    })
}

// ── Brain creation ──────────────────────────────────────────────────

pub fn create_brain(config: &CliConfig) -> anyhow::Result<(Arc<dyn Brain>, String)> {
    let provider = config.llm_provider.as_str();

    if provider == "mock" {
        return Ok((Arc::new(MockBrain), "mock-brain".into()));
    }

    if provider == "opencode" {
        let password = resolve_opencode_key(config)?;
        let model = config
            .llm_model
            .clone()
            .unwrap_or_else(|| "default".into());
        return Ok((
            Arc::new(OpencodeBrain::new(OpencodeConfig {
                base_url: config
                    .llm_base_url
                    .clone()
                    .unwrap_or_else(|| "http://localhost:4096".into()),
                password,
                model: model.clone(),
                max_tokens: 4000,
                temperature: config.llm_temperature,
            })),
            model,
        ));
    }

    if provider == "opencode-proxy" {
        let api_key = resolve_opencode_key(config)?;
        let model = config
            .llm_model
            .clone()
            .unwrap_or_else(|| "default".into());
        return Ok((
            Arc::new(OpenAiCompatibleBrain::new(OpenAiCompatConfig {
                base_url: config
                    .llm_base_url
                    .clone()
                    .unwrap_or_else(|| "http://localhost:18080/v1".into()),
                api_key,
                model: model.clone(),
                provider_name: "opencode-proxy".into(),
                temperature: config.llm_temperature,
            })?),
            model,
        ));
    }

    let preset = PROVIDER_PRESETS
        .iter()
        .find(|(name, _)| *name == provider)
        .map(|(_, defaults)| defaults)
        .ok_or_else(|| {
            let supported: Vec<&str> = ["mock", "opencode", "opencode-proxy"]
                .iter()
                .chain(PROVIDER_PRESETS.iter().map(|(n, _)| n))
                .copied()
                .collect();
            anyhow::anyhow!(
                "unknown LLM provider '{provider}'. Supported: {}",
                supported.join(", ")
            )
        })?;

    let base_url = config
        .llm_base_url
        .as_deref()
        .unwrap_or(preset.base_url)
        .to_string();
    let model = config
        .llm_model
        .as_deref()
        .unwrap_or(preset.model)
        .to_string();
    let temperature = config.llm_temperature;

    if preset.needs_key {
        let key = resolve_api_key(config, provider).ok_or_else(|| {
            let var_name = format!("{}_API_KEY", provider.to_uppercase().replace('-', "_"));
            anyhow::anyhow!(
                "API key required for '{provider}'. Provide --llm-api-key, set {var_name}, or set KXAI_LLM_API_KEY"
            )
        })?;

        match provider {
            "anthropic" => {
                return Ok((
                    Arc::new(AnthropicBrain::new(AnthropicConfig {
                        api_key: key,
                        model: model.clone(),
                        max_tokens: 4000,
                        temperature,
                    })?),
                    model,
                ));
            }
            "gemini" => {
                return Ok((
                    Arc::new(GeminiBrain::new(GeminiConfig {
                        api_key: key,
                        model: model.clone(),
                        max_tokens: 4000,
                        temperature,
                    })?),
                    model,
                ));
            }
            _ => {}
        }
    }

    let api_key = if preset.needs_key {
        resolve_api_key(config, provider).unwrap_or_default()
    } else {
        String::new()
    };

    Ok((
        Arc::new(OpenAiCompatibleBrain::new(OpenAiCompatConfig {
            base_url,
            api_key,
            model: model.clone(),
            provider_name: provider.to_string(),
            temperature,
        })?),
        model,
    ))
}

// ── Runtime initialization ──────────────────────────────────────────

pub async fn initialize_runtime(config: CliConfig) -> anyhow::Result<RuntimeContext> {
    let event_bus = Arc::new(EventBus::new());
    let scheduler = Arc::new(RwLock::new(Scheduler::new(config.workers)));

    let (brain, model_name) = create_brain(&config)?;
    info!(
        "using LLM provider '{}' with model '{}'",
        config.llm_provider, model_name
    );

    let repo: Arc<dyn Repository> = match &config.repo_path {
        Some(path) => {
            info!("using filesystem repository: {}", path.display());
            Arc::new(FilesystemRepository::new(path.clone()))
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

    let behavior_factory: Arc<dyn BehaviorFactory> =
        Arc::new(AppBehaviorFactory::new(brain.clone(), repo.clone(), model_name));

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

    Ok(RuntimeContext {
        cmd_tx,
        event_bus,
        scheduler,
        runtime_handle,
    })
}
