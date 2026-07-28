use std::sync::Arc;

use clap::Parser;
use kxai_core::chat::{ChatBackend, ChatConfig, ChatEvent, ConversationalAgent};
use kxai_core::tool::AgentToolRuntime;
#[cfg(test)]
use kxai_core::tool::Tool;

use crate::error::{CliError, CliResult};
use crate::gateway::{ChatGateway, LocalGateway, StatusGateway};

use super::init::{self, CliConfig};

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
    let run_result = run_chat_session(
        &mut gateway,
        &root_canonical,
        cmd.allow_destructive,
        cmd.system,
    )
    .await;
    let shutdown = gateway.shutdown().await;
    match (run_result, shutdown) {
        (Err(error), _) => Err(error),
        (Ok(()), Err(error)) => Err(error),
        (Ok(()), Ok(())) => Ok(()),
    }
}

async fn run_chat_session(
    gateway: &mut (impl ChatGateway + StatusGateway),
    root: &str,
    allow_destructive: bool,
    system_prompt: Option<String>,
) -> CliResult<()> {
    let (backend, provider_name, tools) = prepare_chat(gateway, root).await?;

    let config = ChatConfig {
        allow_destructive,
        system_prompt: system_prompt.unwrap_or_else(|| ChatConfig::default().system_prompt),
        ..ChatConfig::default()
    };

    let mut agent = ConversationalAgent::with_runtime(backend, tools, config);

    println!("╭─ kxai chat ─────────────────────────────────╮");
    println!("│  /exit to quit   Ctrl+C to interrupt         │");
    println!(
        "│  provider: {}                                ",
        provider_name
    );
    println!("╰──────────────────────────────────────────────╯");

    let stdin = tokio::io::stdin();
    let mut reader = tokio::io::BufReader::new(stdin);

    loop {
        print!("\n> ");
        use tokio::io::AsyncWriteExt;
        tokio::io::stdout().flush().await?;

        let mut line = String::new();
        use tokio::io::AsyncBufReadExt;
        let n = reader.read_line(&mut line).await?;
        if n == 0 {
            break;
        }
        let input = line.trim().to_string();
        if input.is_empty() {
            continue;
        }

        match input.as_str() {
            "/exit" | "/quit" => break,
            "/help" => {
                println!("/exit    Exit chat");
                println!("/help   Show this message");
                continue;
            }
            _ => {}
        }

        let (tx, mut rx) = tokio::sync::mpsc::channel(kxai_core::chat::CHAT_EVENT_CHANNEL_CAPACITY);

        let process = agent.process_turn(input, tx);
        tokio::pin!(process);
        let mut streamed_reasoning = String::new();

        loop {
            tokio::select! {
                biased;
                result = &mut process => {
                    result.map_err(|error| {
                        CliError::OperationFailed(format!("chat turn failed: {error}"))
                    })?;
                    break;
                }
                event = rx.recv() => {
                    let Some(event) = event else { break };
                    match event {
                        ChatEvent::Retry(status) => {
                            if status.reset_partial {
                                eprintln!("\n[discarded partial output]");
                                streamed_reasoning.clear();
                            }
                            let delay = if status.delay_ms % 1000 == 0 {
                                format!("{}s", status.delay_ms / 1000)
                            } else {
                                format!("{}ms", status.delay_ms)
                            };
                            eprintln!(
                                "retrying {}/{} in {delay} · {}",
                                status.attempt, status.max_attempts, status.message
                            );
                        }
                        ChatEvent::Token(text) => {
                            print!("{text}");
                            tokio::io::stdout().flush().await?;
                        }
                        ChatEvent::ThoughtDelta(text) => {
                            streamed_reasoning.push_str(&text);
                            print!("{text}");
                            tokio::io::stdout().flush().await?;
                        }
                        ChatEvent::ThoughtCompleted { text, .. } => {
                            print!("{}", text.strip_prefix(&streamed_reasoning).unwrap_or(&text));
                            streamed_reasoning.clear();
                            tokio::io::stdout().flush().await?;
                        }
                        ChatEvent::ToolCallMade { name, args, .. } => {
                            println!("\n\x1b[33m[tool: {name}]\x1b[0m");
                            if let Ok(args_str) = serde_json::to_string_pretty(&args) {
                                if args_str.len() > 200 {
                                    println!("{}...", &args_str[..200]);
                                } else {
                                    println!("{args_str}");
                                }
                            }
                        }
                        ChatEvent::ToolSuccess { output, .. } => {
                            println!("\x1b[32m✓ {output}\x1b[0m");
                        }
                        ChatEvent::ToolError { error, .. } => {
                            println!("\x1b[31m✗ {error}\x1b[0m");
                        }
                        ChatEvent::ConfirmRequest { details, response, .. } => {
                            print!("\x1b[33m{details} [Y/n] \x1b[0m");
                            tokio::io::stdout().flush().await?;
                            let mut answer = String::new();
                            tokio::io::BufReader::new(tokio::io::stdin())
                                .read_line(&mut answer)
                                .await?;
                            let action = match answer.trim().to_lowercase().as_str() {
                                "y" | "yes" => kxai_core::chat::ConfirmationAction::AllowOnce,
                                _ => kxai_core::chat::ConfirmationAction::Deny,
                            };
                            response.send(action).map_err(|_| {
                                CliError::OperationFailed(
                                    "chat confirmation request expired".into(),
                                )
                            })?;
                        }
                        ChatEvent::TokenUsage(_) => {}
                        ChatEvent::LlmCallCompleted(_) => {}
                        ChatEvent::ContextWarning {
                            estimated_tokens,
                            percent,
                        } => eprintln!(
                            "warning: context at {percent}% ({estimated_tokens} estimated tokens)"
                        ),
                        ChatEvent::Done => {}
                        ChatEvent::Error(error) => {
                            return Err(CliError::OperationFailed(format!(
                                "chat turn failed: {error}"
                            )));
                        }
                    }
                }
            }
        }
        println!();
    }

    Ok(())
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
    let runtime = kxai_application::chat_tools::per_agent_runtime(
        root,
        kxai_shared::task::ToolPermissions {
            read: true,
            write: true,
            bash: false,
        },
        None,
    )
    .map_err(|error| CliError::OperationFailed(error.to_string()))?;
    Ok((backend, provider_name, runtime))
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;
    use globset::GlobSet;
    use kxai_protocol::DaemonStatusResult;

    use super::*;

    enum FailureKind {
        Unavailable,
        Internal,
    }

    struct FailingChatGateway(FailureKind);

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
