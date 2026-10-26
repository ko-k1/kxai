//! `koteli-cli ask`: one chat turn in the running daemon, for scripts.
//!
//! The turn runs in a new chat session, so whatever its agent delegates
//! belongs to that session (ADR-0012) and shows up in every client's task
//! lists and graphs. The command exits when the turn ends; a turn that
//! delegates ends after the delegated work does.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::time::Duration;

use clap::Args;
use koteli_protocol::{
    ChatAgentConfirmParams, ChatAgentEvent, ChatAgentStartParams, ChatConfirmationAction,
    ChatMessage,
};
use serde::Serialize;
use tokio::sync::mpsc;

use crate::error::{CliError, CliResult};
use crate::gateway::{ChatAgentGateway, DaemonGateway};
use crate::output::format::{self, OutputFormat};

/// Deltas buffered between the daemon's turn and the terminal.
const DELTA_CHANNEL_CAPACITY: usize = 64;

#[derive(Args)]
pub struct AskCommand {
    /// What to ask for; `-` reads it from stdin.
    pub prompt: String,

    /// Agent profile the turn runs with. It must grant write and bash for the
    /// turn to delegate work as tasks.
    #[arg(long, default_value = "build")]
    pub profile: String,

    /// Run destructive tools and delegation without asking; without it each
    /// is denied.
    #[arg(long, short = 'y')]
    pub yes: bool,

    /// Project directory the turn works in (default: the current directory).
    #[arg(long)]
    pub root: Option<PathBuf>,

    /// Cancel the turn after this many seconds.
    #[arg(long)]
    pub timeout: Option<u64>,
}

/// What one asked turn left behind; the `--output json` document.
#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub(crate) struct AskReport {
    /// The chat session the turn ran in, which its tasks record.
    pub session: String,
    /// The assistant's text.
    pub reply: String,
    /// `completed` or `failed`.
    pub status: &'static str,
    /// Tools the turn asked to run and was refused (no `--yes`).
    pub denied: Vec<String>,
    /// Why the turn failed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

pub(crate) struct AskRequest {
    pub conversation_id: String,
    pub prompt: String,
    pub root: String,
    pub profile: String,
    pub allow_destructive: bool,
    pub timeout: Option<Duration>,
    /// Stream text as it arrives; JSON output prints only the report.
    pub stream: bool,
}

pub async fn handle_ask(command: AskCommand, output: OutputFormat) -> CliResult<()> {
    let prompt = if command.prompt == "-" {
        let mut text = String::new();
        std::io::stdin()
            .read_to_string(&mut text)
            .map_err(|error| CliError::InvalidInput(format!("cannot read the prompt: {error}")))?;
        text
    } else {
        command.prompt
    };
    let prompt = prompt.trim().to_owned();
    if prompt.is_empty() {
        return Err(CliError::InvalidInput("the prompt is empty".into()));
    }
    let root = command.root.unwrap_or_else(|| PathBuf::from("."));
    let root = std::fs::canonicalize(&root).map_err(|error| {
        CliError::InvalidInput(format!("invalid root {}: {error}", root.display()))
    })?;

    let gateway = DaemonGateway::connect(&root).await?.into_chat();
    let request = AskRequest {
        conversation_id: new_conversation_id(),
        prompt,
        root: root.to_string_lossy().into_owned(),
        profile: command.profile,
        allow_destructive: command.yes,
        timeout: command.timeout.map(Duration::from_secs),
        stream: output == OutputFormat::Text,
    };
    let conversation_id = request.conversation_id.clone();
    let mut stdout = std::io::stdout();
    let mut stderr = std::io::stderr();
    let report = tokio::select! {
        report = run_ask(&gateway, request, &mut stdout, &mut stderr) => report?,
        _ = tokio::signal::ctrl_c() => {
            // The daemon would run the turn on after this process exits.
            let _ = gateway.cancel_turn(&conversation_id).await;
            return Err(CliError::OperationFailed(
                "interrupted; the turn was cancelled".into(),
            ));
        }
    };
    if output == OutputFormat::Json {
        print!("{}", format::render_json(&report)?);
    }
    match report.error {
        Some(error) => Err(CliError::OperationFailed(format!(
            "the turn failed: {error}"
        ))),
        None => Ok(()),
    }
}

/// A new conversation id in the TUI's form, a UUID v7, so the turn's tasks
/// group under one session everywhere. koteli-shared's ids are UUID v7, so
/// one is minted there rather than through a dependency of this crate.
fn new_conversation_id() -> String {
    koteli_shared::id::EventId::new().0.to_string()
}

/// Run one turn: start it, stream it, answer its confirmations, and report.
pub(crate) async fn run_ask(
    gateway: &impl ChatAgentGateway,
    request: AskRequest,
    out: &mut (impl Write + Send),
    err: &mut (impl Write + Send),
) -> CliResult<AskReport> {
    if request.stream {
        writeln!(err, "session {}", request.conversation_id).map_err(CliError::internal)?;
    }
    let started = gateway
        .start_agent_turn(ChatAgentStartParams {
            conversation_id: request.conversation_id.clone(),
            root: request.root.clone(),
            history: Vec::new(),
            messages: vec![ChatMessage::user(request.prompt.clone())],
            retry: None,
            previous_manifest: None,
            profile: Some(request.profile.clone()),
            system_prompt: None,
            allow_destructive: request.allow_destructive,
        })
        .await?;

    let mut report = AskReport {
        session: request.conversation_id.clone(),
        status: "completed",
        ..AskReport::default()
    };
    let (tx, mut rx) = mpsc::channel(DELTA_CHANNEL_CAPACITY);
    let attach = gateway.attach_session(&started.session_id, started.next_cursor, tx);
    let render = render_turn(
        gateway,
        &started.session_id,
        &request,
        &mut rx,
        &mut report,
        out,
        err,
    );
    let turn = async { tokio::join!(attach, render) };
    let (attached, rendered) = match request.timeout {
        Some(limit) => match tokio::time::timeout(limit, turn).await {
            Ok(done) => done,
            Err(_) => {
                let _ = gateway.cancel_turn(&request.conversation_id).await;
                return Err(CliError::Unavailable(format!(
                    "the turn did not finish within {}s and was cancelled",
                    limit.as_secs()
                )));
            }
        },
        None => turn.await,
    };
    rendered?;
    // The turn's own failure arrived as an event and is the better message;
    // otherwise a broken stream is the failure.
    if report.error.is_none() {
        attached?;
    }
    if request.stream && !report.reply.is_empty() && !report.reply.ends_with('\n') {
        writeln!(out).map_err(CliError::internal)?;
    }
    Ok(report)
}

/// Write the turn's text to `out` and its steps to `err`, and answer each
/// confirmation: allowed with `--yes`, otherwise denied and noted.
async fn render_turn(
    gateway: &impl ChatAgentGateway,
    session_id: &str,
    request: &AskRequest,
    deltas: &mut mpsc::Receiver<koteli_protocol::ChatSessionDelta>,
    report: &mut AskReport,
    out: &mut (impl Write + Send),
    err: &mut (impl Write + Send),
) -> CliResult<()> {
    let mut failure = None;
    // Text after a tool step comes from the next provider call: start it on
    // a line of its own rather than fuse it onto the previous text.
    let mut after_step = false;
    while let Some(delta) = deltas.recv().await {
        let Some(event) = delta.event else { continue };
        // Keep draining after a failure: the stream blocks on a full channel.
        if failure.is_some() {
            continue;
        }
        if matches!(
            *event,
            ChatAgentEvent::ToolCallMade { .. }
                | ChatAgentEvent::ToolSuccess { .. }
                | ChatAgentEvent::ToolError { .. }
        ) {
            after_step = true;
        }
        let written = match *event {
            ChatAgentEvent::Token { text } => {
                let text =
                    if after_step && !report.reply.is_empty() && !report.reply.ends_with('\n') {
                        format!("\n{text}")
                    } else {
                        text
                    };
                after_step = false;
                report.reply.push_str(&text);
                if request.stream {
                    write!(out, "{text}").and_then(|()| out.flush())
                } else {
                    Ok(())
                }
            }
            ChatAgentEvent::ToolCallMade { name, .. } if request.stream => {
                writeln!(err, "⚙ {name}")
            }
            ChatAgentEvent::ToolError { name, error, .. } if request.stream => {
                writeln!(err, "✗ {name}: {error}")
            }
            ChatAgentEvent::ToolProgress { text, .. } if request.stream => {
                writeln!(err, "  {text}")
            }
            ChatAgentEvent::ConfirmRequest { id, name, .. } => {
                let action = if request.allow_destructive {
                    ChatConfirmationAction::AllowOnce
                } else {
                    report.denied.push(name.clone());
                    ChatConfirmationAction::Deny
                };
                if let Err(error) = gateway
                    .confirm_agent_tool(ChatAgentConfirmParams {
                        session_id: session_id.to_owned(),
                        confirmation_id: id,
                        action,
                    })
                    .await
                {
                    failure = Some(error);
                    continue;
                }
                if request.allow_destructive || !request.stream {
                    Ok(())
                } else {
                    writeln!(err, "denied {name}: rerun with --yes to allow it")
                }
            }
            ChatAgentEvent::Error(error) => {
                report.status = "failed";
                report.error = Some(error.to_string());
                Ok(())
            }
            _ => Ok(()),
        };
        if let Err(error) = written {
            failure = Some(CliError::internal(error));
        }
    }
    match failure {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use async_trait::async_trait;
    use koteli_protocol::{
        ChatAgentConfirmResult, ChatFailure, ChatSessionDelta, ChatSessionStartResult,
        ChatSessionStatus,
    };

    use super::*;

    /// Plays a scripted turn and records what the command sent.
    struct ScriptedDaemon {
        events: Vec<ChatAgentEvent>,
        started: Mutex<Vec<ChatAgentStartParams>>,
        confirmations: Mutex<Vec<ChatAgentConfirmParams>>,
        cancelled: Mutex<Vec<String>>,
        /// Never finish the stream, as a turn that outlives the timeout.
        hang: bool,
    }

    impl ScriptedDaemon {
        fn new(events: Vec<ChatAgentEvent>) -> Self {
            Self {
                events,
                started: Mutex::default(),
                confirmations: Mutex::default(),
                cancelled: Mutex::default(),
                hang: false,
            }
        }
    }

    #[async_trait]
    impl ChatAgentGateway for ScriptedDaemon {
        async fn start_agent_turn(
            &self,
            params: ChatAgentStartParams,
        ) -> CliResult<ChatSessionStartResult> {
            self.started.lock().unwrap().push(params);
            Ok(ChatSessionStartResult {
                session_id: "turn-1".into(),
                next_cursor: 0,
                status: ChatSessionStatus::Running,
            })
        }

        async fn attach_session(
            &self,
            session_id: &str,
            _cursor: u64,
            deltas: mpsc::Sender<ChatSessionDelta>,
        ) -> CliResult<()> {
            for (cursor, event) in self.events.iter().cloned().enumerate() {
                let delta = ChatSessionDelta {
                    session_id: session_id.into(),
                    cursor: cursor as u64,
                    reasoning: String::new(),
                    content: String::new(),
                    retry: None,
                    event: Some(Box::new(event)),
                };
                deltas.send(delta).await.unwrap();
            }
            if self.hang {
                std::future::pending::<()>().await;
            }
            Ok(())
        }

        async fn confirm_agent_tool(
            &self,
            params: ChatAgentConfirmParams,
        ) -> CliResult<ChatAgentConfirmResult> {
            self.confirmations.lock().unwrap().push(params);
            Ok(ChatAgentConfirmResult { delivered: true })
        }

        async fn cancel_turn(&self, conversation_id: &str) -> CliResult<()> {
            self.cancelled.lock().unwrap().push(conversation_id.into());
            Ok(())
        }
    }

    fn request(allow_destructive: bool, stream: bool) -> AskRequest {
        AskRequest {
            conversation_id: "0193-session".into(),
            prompt: "tidy both files".into(),
            root: "/project".into(),
            profile: "build".into(),
            allow_destructive,
            timeout: None,
            stream,
        }
    }

    fn delegation() -> Vec<ChatAgentEvent> {
        vec![
            ChatAgentEvent::Token {
                text: "I will delegate this.".into(),
            },
            ChatAgentEvent::ConfirmRequest {
                id: "confirm-1".into(),
                name: "run_coding_task".into(),
                details: "tidy".into(),
            },
            ChatAgentEvent::ToolCallMade {
                id: "call-1".into(),
                name: "run_coding_task".into(),
                args: serde_json::json!({}),
            },
            ChatAgentEvent::Token {
                text: " Done.".into(),
            },
            ChatAgentEvent::Done,
        ]
    }

    #[tokio::test]
    async fn the_reply_goes_to_stdout_and_the_steps_to_stderr() {
        let daemon = ScriptedDaemon::new(delegation());
        let (mut out, mut err) = (Vec::new(), Vec::new());

        let report = run_ask(&daemon, request(true, true), &mut out, &mut err)
            .await
            .unwrap();

        assert_eq!(
            String::from_utf8(out).unwrap(),
            "I will delegate this.\n Done.\n"
        );
        let err = String::from_utf8(err).unwrap();
        assert!(err.starts_with("session 0193-session\n"), "{err}");
        assert!(err.contains("⚙ run_coding_task"), "{err}");
        assert_eq!(report.status, "completed");
        assert!(report.denied.is_empty());

        let started = daemon.started.lock().unwrap();
        assert_eq!(started[0].conversation_id, "0193-session");
        assert_eq!(started[0].profile.as_deref(), Some("build"));
        assert!(started[0].allow_destructive);
        let confirmations = daemon.confirmations.lock().unwrap();
        assert!(matches!(
            confirmations[0].action,
            ChatConfirmationAction::AllowOnce
        ));
    }

    #[tokio::test]
    async fn without_yes_each_confirmation_is_denied_and_reported() {
        let daemon = ScriptedDaemon::new(delegation());
        let (mut out, mut err) = (Vec::new(), Vec::new());

        let report = run_ask(&daemon, request(false, true), &mut out, &mut err)
            .await
            .unwrap();

        assert_eq!(report.denied, ["run_coding_task"]);
        assert!(!daemon.started.lock().unwrap()[0].allow_destructive);
        assert!(matches!(
            daemon.confirmations.lock().unwrap()[0].action,
            ChatConfirmationAction::Deny
        ));
        let err = String::from_utf8(err).unwrap();
        assert!(
            err.contains("denied run_coding_task: rerun with --yes"),
            "{err}"
        );
    }

    #[tokio::test]
    async fn json_output_streams_nothing_and_reports_everything() {
        let daemon = ScriptedDaemon::new(delegation());
        let (mut out, mut err) = (Vec::new(), Vec::new());

        let report = run_ask(&daemon, request(false, false), &mut out, &mut err)
            .await
            .unwrap();

        assert!(out.is_empty() && err.is_empty());
        let json: serde_json::Value =
            serde_json::from_str(&format::render_json(&report).unwrap()).unwrap();
        assert_eq!(json["session"], "0193-session");
        assert_eq!(json["reply"], "I will delegate this.\n Done.");
        assert_eq!(json["status"], "completed");
        assert_eq!(json["denied"], serde_json::json!(["run_coding_task"]));
        assert!(json.get("error").is_none());
    }

    #[tokio::test]
    async fn a_failed_turn_is_reported_with_its_reason() {
        let daemon = ScriptedDaemon::new(vec![ChatAgentEvent::Error(ChatFailure::invalid(
            "unknown profile: build",
        ))]);
        let (mut out, mut err) = (Vec::new(), Vec::new());

        let report = run_ask(&daemon, request(true, true), &mut out, &mut err)
            .await
            .unwrap();

        assert_eq!(report.status, "failed");
        assert!(report.error.unwrap().contains("unknown profile"));
    }

    #[tokio::test]
    async fn a_turn_past_its_timeout_is_cancelled_in_the_daemon() {
        let mut daemon = ScriptedDaemon::new(vec![ChatAgentEvent::Token {
            text: "working".into(),
        }]);
        daemon.hang = true;
        let mut request = request(true, true);
        request.timeout = Some(Duration::from_millis(50));
        let (mut out, mut err) = (Vec::new(), Vec::new());

        let error = run_ask(&daemon, request, &mut out, &mut err)
            .await
            .unwrap_err();

        assert_eq!(error.exit_status(), 3);
        assert_eq!(*daemon.cancelled.lock().unwrap(), ["0193-session"]);
    }

    #[test]
    fn conversation_ids_are_uuids() {
        let id = new_conversation_id();
        assert_eq!(id.len(), 36, "{id}");
        assert_ne!(id, new_conversation_id());
    }
}
