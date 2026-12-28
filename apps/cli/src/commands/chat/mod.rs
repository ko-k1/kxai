use std::io::IsTerminal;

use clap::Parser;

use crate::error::{CliError, CliResult};
use crate::gateway::{ChatGateway, DaemonGateway, LocalGateway, StatusGateway};

use super::init::{self, CliConfig};

pub(super) mod banner;
pub(super) mod btw;
pub(super) mod composer;
pub(super) mod fork;
pub(super) mod interrupt;
pub(super) mod memory;
pub(super) mod render;
pub(super) mod resume;
pub(super) mod session;
pub(super) mod transcript;
mod typed;

#[derive(Parser)]
pub struct ChatCommand {
    /// LLM provider (openai, anthropic, gemini, deepseek, groq, lm-studio, ollama, etc.)
    #[arg(long)]
    pub provider: Option<String>,

    /// Model name (default varies by provider)
    #[arg(long)]
    pub model: Option<String>,

    /// API key. Every process on this machine can read a command line, so
    /// `koteli-cli login <provider> --key -`, which reads it from stdin and
    /// keeps it, is the safer way
    #[arg(long)]
    pub api_key: Option<String>,

    /// Base URL for provider
    #[arg(long)]
    pub base_url: Option<String>,

    /// Temperature (0.0 - 2.0)
    #[arg(long)]
    pub temperature: Option<f64>,

    /// Run destructive tools without asking (`--allow-destructive` is the
    /// older name); without it each one is asked about
    #[arg(long = "yes", short = 'y', alias = "allow-destructive")]
    pub allow_destructive: bool,

    /// System prompt
    #[arg(long)]
    pub system: Option<String>,

    /// Project root directory (default: current dir)
    #[arg(long)]
    pub root: Option<String>,

    /// Number of worker threads for coding tasks.
    ///
    /// WHY hidden: coding tasks run only with `[subagents] run_coding_task =
    /// true`, so a default chat never uses it (I-101 N3).
    #[arg(long, hide = true)]
    pub workers: Option<usize>,

    /// Repository path for coding tasks; hidden as `--workers` is.
    #[arg(long, hide = true)]
    pub repo_path: Option<std::path::PathBuf>,

    /// Resume a session the running daemon keeps (`koteli-cli
    /// session list` shows them), instead of a new in-process chat;
    /// other clients on it are shown as they send and answer
    #[arg(
        long,
        value_name = "ID",
        conflicts_with_all = ["provider", "model", "api_key", "base_url", "temperature", "workers", "repo_path"]
    )]
    pub resume: Option<String>,
}

/// What `--api-key` prints, without the key (I-101 N3).
const API_KEY_WARNING: &str = "warning: every process on this machine can read --api-key; \
     `koteli-cli login <provider> --key -` reads a key from stdin and keeps it";

pub async fn handle_chat(cmd: ChatCommand) -> CliResult<()> {
    if let Some(conversation_id) = cmd.resume {
        let root = crate::gateway::turn_root(cmd.root.as_deref().map(std::path::Path::new))?;
        return resume_chat(
            &conversation_id,
            resume::ResumeOptions {
                root,
                allow_destructive: cmd.allow_destructive,
                system_prompt: cmd.system,
                watch_every: std::time::Duration::from_secs(1),
                interrupt: interrupt::Interrupt::CtrlC,
            },
        )
        .await;
    }
    // WHY refuse: this chat runs an in-process runtime, so it would ignore
    // the remote the user named and work on this machine instead.
    if let Some(name) = crate::gateway::selected_remote() {
        return Err(CliError::InvalidInput(format!(
            "`koteli-cli chat` runs on this machine; with --daemon {name} use `koteli-cli \
             --daemon {name} chat --resume <conversation-id>` or `ask`"
        )));
    }
    if cmd.api_key.is_some() {
        eprintln!("{API_KEY_WARNING}");
    }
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

/// `chat --resume`: the REPL runs against the daemon that keeps the
/// conversation, not an in-process runtime.
async fn resume_chat(conversation_id: &str, options: resume::ResumeOptions) -> CliResult<()> {
    let root = std::path::Path::new(&options.root);
    let mut daemon = DaemonGateway::connect(root).await?;
    let status = daemon.status().await?;
    banner::print_banner(&banner::BannerInfo::resumed(
        &status,
        conversation_id,
        &options.root,
    ))?;
    let gateway = daemon.into_chat();
    let mut view = transcript::ChatView::for_this_terminal();
    // WHY not on Windows: its console hands the box no line it edited itself,
    // which is how a line is typed while a turn runs.
    if !cfg!(windows) && std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
        let mut typed = typed::TerminalInput::start(render::commands(true))?;
        resume::run_resumed_chat(&gateway, conversation_id, &options, &mut typed, &mut view).await
    } else {
        let mut lines = render::ForwardedLines(forward_stdin());
        resume::run_resumed_chat(&gateway, conversation_id, &options, &mut lines, &mut view).await
    }
}

/// Lines typed on stdin, read by a thread of their own.
///
/// WHY a detached OS thread: the resumed REPL waits on stdin and the daemon
/// at once, so stdin is read apart from it; a tokio blocking read would hold
/// the runtime's shutdown until another line came, and an OS thread does not
/// keep the process alive. It ends at the end of input, or when the REPL
/// drops the receiver and the next line finds no one to send to.
pub(crate) fn forward_stdin() -> tokio::sync::mpsc::Receiver<String> {
    let (lines, received) = tokio::sync::mpsc::channel(16);
    std::thread::spawn(move || {
        use std::io::BufRead;
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if lines.blocking_send(line).is_err() {
                break;
            }
        }
    });
    received
}

/// Read the status the banner reports and `show` it, then fail before the
/// first prompt when the provider is unreachable or no model is set up.
///
/// WHY: the turn itself runs daemon-side and builds its own tools, so nothing
/// here is used to execute anything. Probing the backend up front turns a
/// missing provider into an exit before the user types, instead of a failed
/// turn after. WHY the banner before the probe: with no model set up it says
/// so, and the error after it says how to set one up (I-088 S2).
async fn prepare_chat(
    gateway: &mut (impl ChatGateway + StatusGateway),
    show: impl FnOnce(&koteli_protocol::DaemonStatusResult) -> std::io::Result<()>,
) -> CliResult<()> {
    let status = gateway.status().await?;
    show(&status)?;
    let _backend = gateway.chat_backend().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use async_trait::async_trait;
    use koteli_core::chat::ChatBackend;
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
    }

    #[async_trait]
    impl StatusGateway for FailingChatGateway {
        async fn status(&mut self) -> CliResult<DaemonStatusResult> {
            Ok(serde_json::from_value(serde_json::json!({
                "running_tasks": 0,
                "queued_tasks": 0,
                "total_events": 0,
                "uptime_secs": 0
            }))
            .unwrap())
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
            resume: None,
        };

        let error = handle_chat(command).await.unwrap_err();

        assert!(matches!(error, CliError::InvalidInput(_)));
    }

    #[tokio::test]
    async fn chat_gateway_preserves_unavailable_and_internal_failures() {
        for (kind, expected_status) in [(FailureKind::Unavailable, 3), (FailureKind::Internal, 1)] {
            let mut gateway = FailingChatGateway(kind);
            let mut shown = 0;
            let error = prepare_chat(&mut gateway, |_| {
                shown += 1;
                Ok(())
            })
            .await
            .expect_err("failing gateway must fail chat preparation");
            assert_eq!(error.exit_status(), expected_status);
            // I-088 S2: the banner is up before the failure that follows it.
            assert_eq!(shown, 1);
        }
    }
}
