use std::sync::Arc;

use clap::Parser;
use koteli_core::chat::ChatBackend;
use koteli_core::tool::AgentToolRuntime;
#[cfg(test)]
use koteli_core::tool::Tool;

use crate::error::{CliError, CliResult};
use crate::gateway::{ChatGateway, LocalGateway, StatusGateway};

use super::init::{self, CliConfig};

pub(super) mod render;
pub(super) mod session;

#[derive(Parser)]
pub struct ChatCommand {
    /// LLM provider (openai, anthropic, gemini, deepseek, groq, lm-studio, ollama, etc.)
    #[arg(long)]
    pub provider: Option<String>,

    /// Model name (default varies by provider)
    #[arg(long)]
    pub model: Option<String>,

    /// API key
    #[arg(long)]
    pub api_key: Option<String>,

    /// Base URL for provider
    #[arg(long)]
    pub base_url: Option<String>,

    /// Temperature (0.0 - 2.0)
    #[arg(long)]
    pub temperature: Option<f64>,

    /// Skip confirmation prompts for destructive operations
    #[arg(long)]
    pub allow_destructive: bool,

    /// System prompt
    #[arg(long)]
    pub system: Option<String>,

    /// Project root directory (default: current dir)
    #[arg(long)]
    pub root: Option<String>,

    /// Number of worker threads for coding tasks
    #[arg(long)]
    pub workers: Option<usize>,

    /// Repository path for coding tasks
    #[arg(long)]
    pub repo_path: Option<std::path::PathBuf>,
}

pub async fn handle_chat(cmd: ChatCommand) -> CliResult<()> {
    let root_dir = cmd.root.clone().unwrap_or_else(|| ".".to_string());
    let root = std::path::PathBuf::from(&root_dir);
    let root_canonical = std::fs::canonicalize(&root)
        .map_err(|error| {
            CliError::InvalidInput(format!("invalid chat root {}: {error}", root.display()))
        })?
        .to_string_lossy()
        .to_string();

    let rt_config = CliConfig {
        llm_provider: cmd.provider.clone(),
        llm_api_key: cmd.api_key.clone(),
        llm_model: cmd.model.clone(),
        llm_base_url: cmd.base_url.clone(),
        llm_temperature: cmd.temperature,
        repo_path: cmd.repo_path.clone(),
        workers: cmd.workers,
    };
    let runtime = init::initialize_runtime_at(rt_config, &root_canonical).await?;
    let mut gateway = LocalGateway::new(runtime);
    let run_result = session::run_chat_session(
        &mut gateway,
        &root_canonical,
        cmd.allow_destructive,
        cmd.system,
    )
    .await;
    init::join_run_and_shutdown(run_result, gateway.shutdown().await)
}

async fn prepare_chat(
    gateway: &mut (impl ChatGateway + StatusGateway),
    root: &str,
) -> CliResult<(Arc<dyn ChatBackend>, String, AgentToolRuntime)> {
    let backend = gateway.chat_backend().await?;
    let provider_name = gateway
        .status()
        .await?
        .llm_provider
        .unwrap_or_else(|| "unknown".into());
    // `koteli chat` boots a daemon runtime at `root`, so the project store is
    // this process's to write; see `DaemonRuntime::local_chat_tools`.
    let web_cache_dir =
        koteli_infrastructure::tools::daemon_web_cache_dir(std::path::Path::new(root));
    let runtime = koteli_application::chat_tools::per_agent_runtime(
        root,
        koteli_shared::task::ToolPermissions {
            read: true,
            write: true,
            bash: false,
            web: true,
        },
        None,
        Some(&web_cache_dir),
    )
    .map_err(|error| CliError::OperationFailed(error.to_string()))?;
    Ok((backend, provider_name, runtime))
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;
    use globset::GlobSet;
    use koteli_protocol::DaemonStatusResult;

    use super::*;

    pub(super) enum FailureKind {
        Unavailable,
        Internal,
    }

    pub(super) struct FailingChatGateway(pub(super) FailureKind);

    #[async_trait]
    impl ChatGateway for FailingChatGateway {
        async fn chat_backend(&self) -> CliResult<Arc<dyn ChatBackend>> {
            match self.0 {
                FailureKind::Unavailable => Err(CliError::Unavailable("provider offline".into())),
                FailureKind::Internal => {
                    Err(CliError::internal(anyhow::anyhow!("backend invariant")))
                }
            }
        }

        fn chat_tools(&self, _root_dir: &str, _ignore_set: Option<GlobSet>) -> Vec<Arc<dyn Tool>> {
            Vec::new()
        }
    }

    #[async_trait]
    impl StatusGateway for FailingChatGateway {
        async fn status(&mut self) -> CliResult<DaemonStatusResult> {
            unreachable!("backend failure stops preparation before status")
        }
    }

    #[tokio::test]
    async fn missing_root_is_invalid_input_before_runtime_bootstrap() {
        let directory = tempfile::tempdir().unwrap();
        let command = ChatCommand {
            provider: None,
            model: None,
            api_key: None,
            base_url: None,
            temperature: None,
            allow_destructive: false,
            system: None,
            root: Some(directory.path().join("missing").display().to_string()),
            workers: None,
            repo_path: None,
        };

        let error = handle_chat(command).await.unwrap_err();

        assert!(matches!(error, CliError::InvalidInput(_)));
    }

    #[tokio::test]
    async fn chat_gateway_preserves_unavailable_and_internal_failures() {
        for (kind, expected_status) in [(FailureKind::Unavailable, 3), (FailureKind::Internal, 1)] {
            let mut gateway = FailingChatGateway(kind);
            let error = prepare_chat(&mut gateway, ".")
                .await
                .err()
                .expect("failing gateway must fail chat preparation");
            assert_eq!(error.exit_status(), expected_status);
        }
    }
}
