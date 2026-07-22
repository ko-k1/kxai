use std::path::Path;
use std::sync::Arc;

use clap::Parser;
use kxai_core::chat::{ChatConfig, ChatEvent, ConversationalAgent};
use kxai_core::tool::Tool;
use kxai_infrastructure::chat::SamplingChatBackend;
use kxai_infrastructure::chat_tools;
use kxai_infrastructure::llm::provider;

use super::init::{self, CliConfig};

#[derive(Parser)]
pub struct ChatCommand {
    /// LLM provider (openai, anthropic, gemini, deepseek, groq, lm-studio, ollama, etc.)
    #[arg(long, default_value = "mock")]
    pub provider: String,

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

pub async fn handle_chat(cmd: ChatCommand) -> anyhow::Result<()> {
    let root_dir = cmd.root.clone().unwrap_or_else(|| ".".to_string());
    let root = std::path::PathBuf::from(&root_dir);
    let root_canonical = std::fs::canonicalize(&root)
        .unwrap_or(root)
        .to_string_lossy()
        .to_string();

    let api_key =
        kxai_infrastructure::llm::provider::resolve_api_key(&cmd.provider, cmd.api_key.clone())
            .or_else(|| {
                std::env::var("KXAI_LLM_API_KEY")
                    .ok()
                    .filter(|k| !k.is_empty())
            });

    let backend: Arc<dyn kxai_core::chat::ChatBackend> = {
        let (llm_backend, _) = provider::create_backend(
            &cmd.provider,
            api_key,
            cmd.model.as_deref(),
            cmd.base_url.as_deref(),
            cmd.temperature,
        )?;
        Arc::new(SamplingChatBackend(Arc::from(llm_backend)))
    };

    // Initialize background runtime for run_coding_task tool
    let rt_config = CliConfig {
        llm_provider: Some(cmd.provider.clone()),
        llm_api_key: cmd.api_key.clone(),
        llm_model: cmd.model.clone(),
        llm_base_url: cmd.base_url.clone(),
        llm_temperature: cmd.temperature,
        repo_path: cmd.repo_path.clone(),
        workers: cmd.workers,
        timeout: None,
        sandbox: None,
    };
    let runtime_ctx = init::initialize_runtime(rt_config).await?;

    let koteli_dir = Path::new(&root_canonical).join(".koteli");
    let ignore_set = kxai_infrastructure::chat_tools::load_agentignore(&koteli_dir);
    let tools: Vec<Arc<dyn Tool>> = chat_tools::tools_with_coding(
        &root_canonical,
        runtime_ctx.cmd_tx.clone(),
        runtime_ctx.event_bus.clone(),
        ignore_set,
    );

    let config = ChatConfig {
        allow_destructive: cmd.allow_destructive,
        system_prompt: cmd
            .system
            .unwrap_or_else(|| ChatConfig::default().system_prompt),
        ..ChatConfig::default()
    };

    let mut agent = ConversationalAgent::new(backend, tools, config);

    println!("╭─ kxai chat ─────────────────────────────────╮");
    println!("│  /exit to quit   Ctrl+C to interrupt         │");
    println!(
        "│  provider: {}                                ",
        cmd.provider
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

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();

        let process = agent.process_turn(input, tx);
        tokio::pin!(process);
        let mut streamed_reasoning = String::new();

        loop {
            tokio::select! {
                biased;
                result = &mut process => {
                    if let Err(e) = result {
                        eprintln!("Error: {e}");
                    }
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
                                .await
                                .ok();
                            let action = match answer.trim().to_lowercase().as_str() {
                                "y" | "yes" => kxai_core::chat::ConfirmationAction::AllowOnce,
                                _ => kxai_core::chat::ConfirmationAction::Deny,
                            };
                            let _ = response.send(action);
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
                        ChatEvent::Error(e) => {
                            eprintln!("\n\x1b[31mError: {e}\x1b[0m");
                        }
                    }
                }
            }
        }
        println!();
    }

    Ok(())
}
