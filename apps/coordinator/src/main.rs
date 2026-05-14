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
}

struct AppBehaviorFactory {
    brain: Arc<dyn Brain>,
    repo: Arc<dyn Repository>,
    model_name: String,
}

impl AppBehaviorFactory {
    fn new(brain: Arc<dyn Brain>, repo: Arc<dyn Repository>, model_name: String) -> Self {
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
    ) -> Result<Box<dyn AgentBehavior>, kxai_core::agent::BehaviorCreationError> {
        let agent = MockWorkerAgent::new(
            task.clone(),
            agent_id,
            self.brain.clone(),
            self.repo.clone(),
            self.model_name.clone(),
        )
        .map_err(|e| -> kxai_core::agent::BehaviorCreationError { e.into() })?;
        Ok(Box::new(agent))
    }
}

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

fn resolve_opencode_key(cli: &Cli) -> anyhow::Result<String> {
    cli.llm_api_key
        .clone()
        .or_else(|| {
            std::env::var("OPENCODE_API_KEY")
                .ok()
                .filter(|k| !k.is_empty())
        })
        .or_else(|| {
            std::env::var("KXAI_LLM_API_KEY")
                .ok()
                .filter(|k| !k.is_empty())
        })
        .ok_or_else(|| {
            anyhow::anyhow!(
                "API key required for 'opencode'. Provide --llm-api-key, set OPENCODE_API_KEY, or set KXAI_LLM_API_KEY"
            )
        })
}

fn resolve_api_key(cli: &Cli, provider: &str) -> Option<String> {
    cli.llm_api_key.clone().or_else(|| {
        let var_name = format!("{}_API_KEY", provider.to_uppercase().replace('-', "_"));
        std::env::var(&var_name).ok().filter(|k| !k.is_empty())
    })
}

fn create_brain(cli: &Cli) -> anyhow::Result<(Arc<dyn Brain>, String)> {
    let provider = cli.llm_provider.as_str();

    if provider == "mock" {
        return Ok((Arc::new(MockBrain), "mock-brain".into()));
    }

    if provider == "opencode" {
        let password = resolve_opencode_key(cli)?;
        let model = cli
            .llm_model
            .clone()
            .unwrap_or_else(|| "default".into());
        return Ok((
            Arc::new(OpencodeBrain::new(OpencodeConfig {
                base_url: cli
                    .llm_base_url
                    .clone()
                    .unwrap_or_else(|| "http://localhost:4096".into()),
                password,
                model: model.clone(),
                max_tokens: 4000,
                temperature: cli.llm_temperature,
            })),
            model,
        ));
    }

    if provider == "opencode-proxy" {
        let api_key = resolve_opencode_key(cli)?;
        let model = cli
            .llm_model
            .clone()
            .unwrap_or_else(|| "default".into());
        return Ok((
            Arc::new(OpenAiCompatibleBrain::new(OpenAiCompatConfig {
                base_url: cli
                    .llm_base_url
                    .clone()
                    .unwrap_or_else(|| "http://localhost:18080/v1".into()),
                api_key,
                model: model.clone(),
                provider_name: "opencode-proxy".into(),
                temperature: cli.llm_temperature,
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

    let base_url = cli
        .llm_base_url
        .as_deref()
        .unwrap_or(preset.base_url)
        .to_string();
    let model = cli
        .llm_model
        .as_deref()
        .unwrap_or(preset.model)
        .to_string();
    let temperature = cli.llm_temperature;

    if preset.needs_key {
        let key = resolve_api_key(cli, provider).ok_or_else(|| {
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
        resolve_api_key(cli, provider).unwrap_or_default()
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

    let (brain, model_name) = create_brain(&cli)?;
    info!("using LLM provider '{}' with model '{}'", cli.llm_provider, model_name);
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
