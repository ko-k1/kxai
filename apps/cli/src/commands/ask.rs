//! `koteli-cli ask`: one chat turn in the running daemon, for scripts.
//!
//! The turn runs in a new chat session, so whatever its agent delegates
//! belongs to that session (ADR-0012) and shows up in every client's task
//! lists and graphs. The command exits when the turn ends; a turn that
//! delegates ends after the delegated work does, and the command reports
//! those tasks and fails when one of them failed. Stopping the command
//! (timeout, Ctrl+C) cancels the turn, and the daemon cancels the task the
//! turn was waiting on.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::time::Duration;

use clap::Args;
use koteli_protocol::{
    ChatAgentConfirmParams, ChatAgentEvent, ChatAgentStartParams, ChatConfirmationAction,
    ChatMessage, TaskStateCategory, TaskSummary, UnattendedMode, task_tree,
};
use serde::Serialize;
use tokio::sync::mpsc;

use super::chat::render::AnswerInput;
use crate::error::{CliError, CliResult};
use crate::gateway::{ChatAgentGateway, DaemonGateway, SessionTaskGateway};
use crate::output::format::{self, OutputFormat};

/// Deltas buffered between the daemon's turn and the terminal.
const DELTA_CHANNEL_CAPACITY: usize = 64;

#[derive(Args)]
pub struct AskCommand {
    /// What to ask for; `-` reads it from stdin.
    pub prompt: String,

    /// Agent profile the turn runs with (`--profile` is the older name), or
    /// `auto`; absent, the daemon's `default_agent` (`auto` unless set). In
    /// auto mode the turn answers, edits files, and runs commands itself,
    /// and delegates a large change as a task; a named profile must grant
    /// write and bash to delegate.
    #[arg(long = "agent", alias = "profile", value_name = "NAME")]
    pub profile: Option<String>,

    /// The model that answers, as provider/model (see `koteli-cli models`);
    /// absent, the last model chosen in auto mode, else the daemon's.
    #[arg(long, value_name = "PROVIDER/MODEL")]
    pub model: Option<String>,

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

    /// Answer each prompt on the terminal instead of denying it: a tool or a
    /// merge with y/N, a worker's question in text
    #[arg(long, conflicts_with = "yes")]
    pub interactive: bool,

    /// The conversation's unattended mode from this turn on: `wait` leaves a
    /// prompt this command would deny for another client to answer (a TUI
    /// opening the conversation), `automate` has the daemon answer every
    /// prompt by policy. Absent, the daemon's `[sessions] unattended`.
    #[arg(long, value_enum)]
    pub unattended: Option<UnattendedArg>,
}

/// `--unattended`'s values, as [`UnattendedMode`] spells them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum UnattendedArg {
    Wait,
    Automate,
}

impl From<UnattendedArg> for UnattendedMode {
    fn from(arg: UnattendedArg) -> Self {
        match arg {
            UnattendedArg::Wait => Self::Wait,
            UnattendedArg::Automate => Self::Automate,
        }
    }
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
    /// The tasks the turn delegated, split children included.
    pub tasks: Vec<TaskSummary>,
}

impl AskReport {
    /// Delegated tasks that ended Failed, leaving out split children: their
    /// coordinator folds a child's outcome into its parent. A failure a later
    /// task of the turn redid without failing is left out too.
    ///
    /// WHY by description: a retry copies its task's description exactly
    /// (the delegation resumes a provider-failed task that way), and the
    /// summary names no retry link. The same work done again and finished
    /// is the turn's outcome, whoever asked for it.
    fn failed_tasks(&self) -> Vec<&TaskSummary> {
        let top: Vec<&TaskSummary> = task_tree(&self.tasks)
            .into_iter()
            .filter(|(depth, _)| *depth == 0)
            .map(|(_, task)| task)
            .collect();
        top.iter()
            .copied()
            .filter(|task| task.state_category() == TaskStateCategory::Failed)
            .filter(|failed| {
                !top.iter().any(|later| {
                    later.created_at > failed.created_at
                        && later.description == failed.description
                        && later.state_category() != TaskStateCategory::Failed
                })
            })
            .collect()
    }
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
    /// Answer each prompt from the terminal (`--interactive`).
    pub interactive: bool,
    /// The conversation's unattended mode from this turn on.
    pub unattended: Option<UnattendedMode>,
    /// `provider/model` that answers, when chosen.
    pub model: Option<String>,
}

pub async fn handle_ask(command: AskCommand, output: OutputFormat) -> CliResult<()> {
    if command.interactive && command.prompt == "-" {
        return Err(CliError::InvalidInput(
            "--interactive reads its answers from stdin; give the prompt as an argument".into(),
        ));
    }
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
    let root = crate::gateway::turn_root(command.root.as_deref())?;

    let mut gateway = DaemonGateway::connect(std::path::Path::new(&root)).await?;
    // WHY the daemon's choice: every client starts on its `default_agent`
    // (I-049 G2), `auto` unless set; a daemon from before I-049 names none,
    // and `build` is kept then.
    let profile = match command.profile {
        Some(profile) => profile,
        None => {
            use crate::gateway::StatusGateway;
            ask_profile(
                None,
                gateway
                    .status()
                    .await
                    .ok()
                    .and_then(|status| status.default_agent),
            )
        }
    };
    let gateway = gateway.into_chat();
    let request = AskRequest {
        conversation_id: new_conversation_id(),
        prompt,
        root,
        profile,
        allow_destructive: command.yes,
        timeout: command.timeout.map(Duration::from_secs),
        stream: output == OutputFormat::Text,
        interactive: command.interactive,
        unattended: command.unattended.map(UnattendedMode::from),
        model: command.model,
    };
    if let Some(model) = &request.model
        && koteli_protocol::split_model_id(model).is_none()
    {
        return Err(CliError::InvalidInput(format!(
            "--model {model:?} is not provider/model (see `koteli-cli models`)"
        )));
    }
    let conversation_id = request.conversation_id.clone();
    let mut stdout = std::io::stdout();
    let mut stderr = std::io::stderr();
    // WHY the detached reader: a Ctrl+C while a prompt waits must exit at
    // once, which a blocked tokio stdin read would hold up.
    let mut answers = super::chat::render::ForwardedLines(super::chat::forward_stdin());
    let report = tokio::select! {
        report = run_ask_answering(
            &gateway,
            request,
            &mut answers,
            &mut stdout,
            &mut stderr,
        ) => report?,
        _ = tokio::signal::ctrl_c() => {
            // The daemon would run the turn on after this process exits.
            // WHY awaited: the daemon stops the turn and keeps what it
            // changed before it answers (I-092, D33).
            let _ = gateway.cancel_turn(&conversation_id).await;
            return Err(CliError::OperationFailed(format!(
                "interrupted; the turn stopped, keeping what it changed. Continue it with \
                 `koteli-cli chat --resume {conversation_id}` and \"go on\""
            )));
        }
    };
    if output == OutputFormat::Json {
        print!("{}", format::render_json(&report)?);
    }
    outcome(&report)
}

/// What the stream shows of a tool's error: a routed turn's delegation,
/// whose reply is the same report, its first line only.
///
/// WHY only routed: printed in full here the report showed twice (I-082
/// F22); a model-made delegation's reply may not restate it, so its error
/// is shown whole, as any other tool's.
fn tool_error_line<'a>(call_id: &str, error: &'a str) -> &'a str {
    if call_id.starts_with(koteli_protocol::ROUTED_CALL_ID_PREFIX) {
        error.lines().next().unwrap_or(error)
    } else {
        error
    }
}

/// The tools a turn changes the project with: handing it to change agents,
/// delegating it, or writing a file itself.
///
/// WHY not `bash`: a refused command may have been a check the turn did
/// without, and the shell's risk check asks for many commands that change
/// nothing.
const CHANGE_TOOLS: [&str; 4] = ["agent", "run_coding_task", "write_file", "edit_file"];

/// The command's result: the turn's failure first, then a change it was
/// not allowed to make, then its tasks'.
///
/// WHY a refused change fails: the change asked for was not made, and a
/// script must not read success (I-082 F20). Since I-087 S1 an auto turn
/// writes files itself, so a refused write fails as a refused delegation
/// does.
fn outcome(report: &AskReport) -> CliResult<()> {
    if let Some(error) = &report.error {
        return Err(CliError::OperationFailed(format!(
            "the turn failed: {error}"
        )));
    }
    let refused: Vec<&str> = report
        .denied
        .iter()
        .map(String::as_str)
        .filter(|name| CHANGE_TOOLS.contains(name))
        .collect();
    if !refused.is_empty() {
        return Err(CliError::OperationFailed(format!(
            "the turn's change was not allowed ({}); rerun with --yes to allow it",
            refused.join(", ")
        )));
    }
    let failed = report.failed_tasks();
    if failed.is_empty() {
        return Ok(());
    }
    let ids: Vec<&str> = failed.iter().map(|task| task.id.as_str()).collect();
    Err(CliError::OperationFailed(format!(
        "the turn's work failed: {}",
        ids.join(", ")
    )))
}

/// A new conversation id in the TUI's form, a UUID v7, so the turn's tasks
/// group under one session everywhere. koteli-shared's ids are UUID v7, so
/// one is minted there rather than through a dependency of this crate.
fn new_conversation_id() -> String {
    koteli_shared::id::EventId::new().0.to_string()
}

/// Run one turn: start it, stream it, answer its confirmations, and report.
#[cfg(test)]
pub(crate) async fn run_ask(
    gateway: &(impl ChatAgentGateway + SessionTaskGateway),
    request: AskRequest,
    out: &mut (impl Write + Send),
    err: &mut (impl Write + Send),
) -> CliResult<AskReport> {
    run_ask_answering(gateway, request, &mut &b""[..], out, err).await
}

/// [`run_ask`], reading each prompt's answer from `answers` when the request
/// is interactive.
pub(crate) async fn run_ask_answering(
    gateway: &(impl ChatAgentGateway + SessionTaskGateway),
    request: AskRequest,
    answers: &mut (dyn AnswerInput + Send),
    out: &mut (impl Write + Send),
    err: &mut (impl Write + Send),
) -> CliResult<AskReport> {
    if request.stream {
        // WHY both lines: scripts read the first stderr line as
        // `conversation <id>` (documented); it stays first for one migration
        // release, and `session <id>` follows it under the name that stays.
        writeln!(err, "conversation {}", request.conversation_id).map_err(CliError::internal)?;
        writeln!(err, "session {}", request.conversation_id).map_err(CliError::internal)?;
    }
    let started = gateway
        .start_agent_turn(ChatAgentStartParams {
            skill: None,
            conversation_id: request.conversation_id.clone(),
            root: request.root.clone(),
            history: Vec::new(),
            messages: vec![ChatMessage::user(request.prompt.clone())],
            retry: None,
            previous_manifest: None,
            profile: Some(request.profile.clone()),
            model_profile: None,
            model: request.model.clone(),
            reasoning_effort: None,
            system_prompt: None,
            allow_destructive: request.allow_destructive,
            interactive_input: false,
            unattended: request.unattended,
        })
        .await?;

    let mut report = AskReport {
        session: request.conversation_id.clone(),
        status: "completed",
        ..AskReport::default()
    };
    let (tx, mut rx) = mpsc::channel(DELTA_CHANNEL_CAPACITY);
    // WHY typed prompts only when answering: a denial needs no kind.
    let events: &[&str] = if request.interactive {
        &[koteli_protocol::EVENT_PROMPT]
    } else {
        &[]
    };
    let attach = gateway.attach(&started.session_id, started.next_cursor, events, tx);
    let render = render_turn(
        gateway,
        &started.session_id,
        &request,
        answers,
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
                    "the turn did not finish within {}s and was stopped, keeping what it \
                     changed. Continue it with `koteli-cli chat --resume {}` and \"go on\"",
                    limit.as_secs(),
                    request.conversation_id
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
    match session_tasks(gateway, &request.conversation_id).await {
        Ok(tasks) => report.tasks = tasks,
        // A failed turn's own reason is the better message.
        Err(_) if report.error.is_some() => {}
        Err(error) => return Err(error),
    }
    if request.stream {
        for (depth, task) in task_tree(&report.tasks) {
            writeln!(
                err,
                "{}task {} {}: {}",
                "  ".repeat(depth),
                task.id,
                task.state,
                task.description.lines().next().unwrap_or_default()
            )
            .map_err(CliError::internal)?;
        }
    }
    Ok(report)
}

/// The daemon's tasks that the turn of `conversation_id` delegated.
async fn session_tasks(
    gateway: &impl SessionTaskGateway,
    conversation_id: &str,
) -> CliResult<Vec<TaskSummary>> {
    let mut tasks = gateway.list_tasks().await?;
    tasks.retain(|task| task.session.as_deref() == Some(conversation_id));
    Ok(tasks)
}

/// Write the turn's text to `out` and its steps to `err`, and answer each
/// confirmation: asked on the terminal with `--interactive`, allowed with
/// `--yes`, otherwise denied and noted.
#[allow(clippy::too_many_arguments)]
async fn render_turn(
    gateway: &impl ChatAgentGateway,
    session_id: &str,
    request: &AskRequest,
    answers: &mut (dyn AnswerInput + Send),
    deltas: &mut mpsc::Receiver<koteli_protocol::ChatSessionDelta>,
    report: &mut AskReport,
    out: &mut (impl Write + Send),
    err: &mut (impl Write + Send),
) -> CliResult<()> {
    let mut failure = None;
    // Text after a tool step comes from the next provider call: start it on
    // a line of its own rather than fuse it onto the previous text.
    let mut after_step = false;
    let mut agent_calls = std::collections::HashSet::new();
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
        let rendered = match *event {
            ChatAgentEvent::Token { text } => {
                let new_line = std::mem::take(&mut after_step);
                write_reply(report, request.stream, new_line, &text, out)
            }
            // Asked on the terminal (`--interactive`): a typed prompt, or the
            // `ConfirmRequest` an older daemon sends instead.
            ChatAgentEvent::Prompt {
                id,
                kind,
                title,
                details,
                ..
            } if request.interactive => {
                let question = format!("{title}\n{details}");
                let asked = Asked {
                    id,
                    kind,
                    question,
                    label: title,
                };
                answer_on_terminal(gateway, session_id, asked, answers, report, err).await
            }
            ChatAgentEvent::ConfirmRequest { id, name, details } if request.interactive => {
                let kind = koteli_protocol::PromptKind::ToolPermission { tool: name.clone() };
                let asked = Asked {
                    id,
                    kind,
                    question: details,
                    label: name,
                };
                answer_on_terminal(gateway, session_id, asked, answers, report, err).await
            }
            ChatAgentEvent::ConfirmRequest { id, name, .. } => {
                answer_unasked(gateway, session_id, request, id, name, report, err).await
            }
            ChatAgentEvent::Error(error) => {
                report.status = "failed";
                report.error = Some(error.to_string());
                Ok(())
            }
            event if request.stream => write_step(&event, &mut agent_calls, report, out, err),
            _ => Ok(()),
        };
        if let Err(error) = rendered {
            failure = Some(error);
        }
    }
    match failure {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

/// Add `text` to the reply, on a line of its own after a tool step, and
/// stream it to `out` when the command streams.
fn write_reply(
    report: &mut AskReport,
    stream: bool,
    after_step: bool,
    text: &str,
    out: &mut impl Write,
) -> CliResult<()> {
    if after_step && !report.reply.is_empty() && !report.reply.ends_with('\n') {
        report.reply.push('\n');
        if stream {
            writeln!(out)?;
        }
    }
    report.reply.push_str(text);
    if stream {
        write!(out, "{text}")?;
        out.flush()?;
    }
    Ok(())
}

/// The line a streamed step of the turn writes to `err`; `agent_calls`
/// keeps the ids of the turn's `agent` calls, whose progress lines are
/// their agents' steps.
fn write_step(
    event: &ChatAgentEvent,
    agent_calls: &mut std::collections::HashSet<String>,
    report: &mut AskReport,
    out: &mut impl Write,
    err: &mut impl Write,
) -> CliResult<()> {
    match event {
        // WHY end the reply's line first: stdout and stderr share a
        // terminal, and a marker written after unterminated text was
        // glued to it (I-082 F16).
        ChatAgentEvent::ToolCallMade { id, name, .. } => {
            if !report.reply.is_empty() && !report.reply.ends_with('\n') {
                report.reply.push('\n');
                writeln!(out)?;
                out.flush()?;
            }
            if name == "agent" {
                agent_calls.insert(id.clone());
            }
            writeln!(err, "⚙ {name}")?;
        }
        // WHY skipped for a refusal: the `denied` line said it already.
        ChatAgentEvent::ToolError { error, .. }
            if error.to_string().ends_with(koteli_core::chat::NOT_ALLOWED) => {}
        ChatAgentEvent::ToolError { id, name, error } => {
            writeln!(err, "✗ {name}: {}", tool_error_line(id, &error.to_string()))?;
        }
        ChatAgentEvent::Retry(status) => {
            writeln!(err, "{}", super::chat::render::retry_line(status))?;
        }
        // WHY no task label for an agent's step: an agent is no task, and
        // its lines already name it (`agent 2: …`) where several run.
        ChatAgentEvent::ToolProgress {
            call_id: Some(call),
            text,
            ..
        } if agent_calls.contains(call) => {
            writeln!(err, "  {text}")?;
        }
        ChatAgentEvent::ToolProgress { task_id, text, .. } => {
            writeln!(err, "  {}", format::progress_line(task_id, text))?;
        }
        _ => {}
    }
    Ok(())
}

/// A prompt asked on the terminal: what is shown, and what a denial is
/// noted as.
struct Asked {
    id: String,
    kind: koteli_protocol::PromptKind,
    question: String,
    label: String,
}

/// Ask on `err`, answer the turn with the line typed, and note a denial.
async fn answer_on_terminal(
    gateway: &impl ChatAgentGateway,
    session_id: &str,
    asked: Asked,
    answers: &mut (dyn AnswerInput + Send),
    report: &mut AskReport,
    err: &mut impl Write,
) -> CliResult<()> {
    let hint = super::chat::render::prompt_hint(&asked.kind);
    let _ = write!(err, "{} {hint} ", asked.question).and_then(|()| err.flush());
    let line = answers.read_answer().await.map_err(CliError::internal)?;
    let action = super::chat::render::prompt_answer(&asked.kind, &line);
    if action == ChatConfirmationAction::Deny {
        report.denied.push(asked.label);
    }
    gateway
        .confirm_agent_tool(ChatAgentConfirmParams {
            session_id: session_id.to_owned(),
            confirmation_id: asked.id,
            action,
        })
        .await?;
    Ok(())
}

/// Answer a confirmation without asking: allowed with `--yes`, left for
/// another client in `wait`, otherwise denied and noted.
async fn answer_unasked(
    gateway: &impl ChatAgentGateway,
    session_id: &str,
    request: &AskRequest,
    id: String,
    name: String,
    report: &mut AskReport,
    err: &mut impl Write,
) -> CliResult<()> {
    // WHY left unanswered: in `wait` a prompt this command would deny waits
    // for another client instead (ADR-0015 Decision 4); the turn goes on
    // once one answers.
    if !request.allow_destructive && request.unattended == Some(UnattendedMode::Wait) {
        if request.stream {
            writeln!(
                err,
                "{name} waits for an answer from another client (session {})",
                request.conversation_id
            )?;
        }
        return Ok(());
    }
    let action = if request.allow_destructive {
        ChatConfirmationAction::AllowOnce
    } else {
        report.denied.push(name.clone());
        ChatConfirmationAction::Deny
    };
    gateway
        .confirm_agent_tool(ChatAgentConfirmParams {
            session_id: session_id.to_owned(),
            confirmation_id: id,
            action,
        })
        .await?;
    if !request.allow_destructive && request.stream {
        writeln!(err, "denied {name}: rerun with --yes to allow it")?;
    }
    Ok(())
}

/// The agent profile `ask` runs: `--agent` when given, else the daemon's
/// `default_agent` (`auto` unless set), else `build` (a daemon from before
/// I-049 names none, and knows no auto mode).
fn ask_profile(given: Option<String>, daemon_default: Option<String>) -> String {
    given
        .or(daemon_default)
        .unwrap_or_else(|| "build".to_owned())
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

    #[test]
    fn ask_runs_the_given_agent_else_the_daemons_default_else_build() {
        assert_eq!(ask_profile(Some("plan".into()), Some("ask".into())), "plan");
        assert_eq!(ask_profile(None, Some("planner".into())), "planner");
        assert_eq!(ask_profile(None, Some("auto".into())), "auto");
        assert_eq!(ask_profile(None, None), "build");
    }

    /// Plays a scripted turn and records what the command sent.
    struct ScriptedDaemon {
        events: Vec<ChatAgentEvent>,
        started: Mutex<Vec<ChatAgentStartParams>>,
        confirmations: Mutex<Vec<ChatAgentConfirmParams>>,
        cancelled: Mutex<Vec<String>>,
        /// The daemon's tasks, of every session.
        tasks: Vec<TaskSummary>,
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
                tasks: Vec::new(),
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
                joined_task: None,
            })
        }

        async fn attach(
            &self,
            session_id: &str,
            _cursor: u64,
            _events: &[&str],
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

        async fn undo_agent_turn(
            &self,
            _params: koteli_protocol::ChatAgentUndoParams,
        ) -> CliResult<koteli_protocol::ChatAgentUndoResult> {
            unreachable!("ask never undoes")
        }
    }

    #[async_trait]
    impl SessionTaskGateway for ScriptedDaemon {
        async fn list_tasks(&self) -> CliResult<Vec<TaskSummary>> {
            Ok(self.tasks.clone())
        }
    }

    /// A task of `session` in `state`; `id` is a UUID's last digit.
    fn task(id: u8, state: &str, session: &str, parent: Option<u8>) -> TaskSummary {
        let id_of = |n: u8| format!("task-00000000-0000-7000-8000-00000000000{n}");
        TaskSummary {
            id: id_of(id),
            description: format!("step {id}\nmore detail"),
            kind: "code".into(),
            state: state.into(),
            created_at: "2026-10-26T00:00:00Z".into(),
            session: Some(session.into()),
            parent_id: parent.map(id_of),
            ..Default::default()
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
            interactive: false,
            unattended: None,
            model: None,
        }
    }

    /// `--interactive` answers each prompt from the terminal: a worker's
    /// question in text, a tool with y/N, and the `ConfirmRequest` an older
    /// daemon sends as a tool's.
    #[tokio::test]
    async fn interactive_answers_each_prompt_from_the_terminal() {
        let daemon = ScriptedDaemon::new(vec![
            ChatAgentEvent::Prompt {
                id: "ask_human-task-1-1".into(),
                kind: koteli_protocol::PromptKind::WorkerQuestion {
                    task_id: "task-1".into(),
                },
                title: "A worker asks a question".into(),
                details: "seconds or milliseconds?".into(),
                answers: vec![
                    koteli_protocol::PromptAnswer::AllowOnce,
                    koteli_protocol::PromptAnswer::Deny,
                ],
                accepts_text: true,
            },
            ChatAgentEvent::Prompt {
                id: "call-2".into(),
                kind: koteli_protocol::PromptKind::ToolPermission {
                    tool: "write_file".into(),
                },
                title: "Allow write_file?".into(),
                details: "notes.txt".into(),
                answers: vec![koteli_protocol::PromptAnswer::AllowOnce],
                accepts_text: true,
            },
            ChatAgentEvent::ConfirmRequest {
                id: "call-3".into(),
                name: "bash".into(),
                details: "rm -rf build".into(),
            },
            ChatAgentEvent::Done,
        ]);
        let mut interactive = request(false, true);
        interactive.interactive = true;
        let (mut out, mut err) = (Vec::new(), Vec::new());

        let report = run_ask_answering(
            &daemon,
            interactive,
            &mut &b"seconds\ny\n\n"[..],
            &mut out,
            &mut err,
        )
        .await
        .unwrap();

        let answered: Vec<_> = daemon
            .confirmations
            .lock()
            .unwrap()
            .iter()
            .map(|params| (params.confirmation_id.clone(), params.action.clone()))
            .collect();
        assert_eq!(
            answered,
            [
                (
                    "ask_human-task-1-1".to_string(),
                    ChatConfirmationAction::AskAgent {
                        message: "seconds".into()
                    }
                ),
                ("call-2".to_string(), ChatConfirmationAction::AllowOnce),
                ("call-3".to_string(), ChatConfirmationAction::Deny),
            ]
        );
        assert_eq!(report.denied, ["bash"]);
        let shown = String::from_utf8(err).unwrap();
        assert!(
            shown.contains("seconds or milliseconds? [type an answer"),
            "{shown}"
        );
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
        // The first line is what scripts read; `session <id>` follows it.
        assert!(
            err.starts_with("conversation 0193-session\nsession 0193-session\n"),
            "{err}"
        );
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

    /// stdout and stderr on one terminal, in the order written.
    #[derive(Clone, Default)]
    struct Terminal(std::sync::Arc<Mutex<Vec<u8>>>);

    impl Write for Terminal {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// F16: a tool marker starts its own line on a shared terminal, and the
    /// reply on stdout is unchanged.
    #[tokio::test]
    async fn a_tool_marker_starts_its_own_line_after_the_reply_text() {
        let daemon = ScriptedDaemon::new(delegation());
        let terminal = Terminal::default();
        let (mut out, mut err) = (terminal.clone(), terminal.clone());

        let report = run_ask(&daemon, request(true, true), &mut out, &mut err)
            .await
            .unwrap();

        let screen = String::from_utf8(terminal.0.lock().unwrap().clone()).unwrap();
        assert!(
            screen.contains("I will delegate this.\n⚙ run_coding_task\n"),
            "{screen}"
        );
        assert_eq!(report.reply, "I will delegate this.\n Done.");
    }

    #[tokio::test]
    async fn a_provider_wait_is_shown_on_stderr() {
        let daemon = ScriptedDaemon::new(vec![
            ChatAgentEvent::Retry(koteli_protocol::ChatRetryStatus {
                attempt: 2,
                max_attempts: 4,
                delay_ms: 30_000,
                kind: koteli_shared::error::ProviderErrorKind::RateLimit,
                message: "model provider unavailable; resuming the turn".into(),
                reset_partial: true,
            }),
            ChatAgentEvent::Token {
                text: "Done.".into(),
            },
            ChatAgentEvent::Done,
        ]);
        let (mut out, mut err) = (Vec::new(), Vec::new());

        run_ask(&daemon, request(true, true), &mut out, &mut err)
            .await
            .unwrap();

        let err = String::from_utf8(err).unwrap();
        assert!(
            err.contains("retrying 2/4 in 30s · model provider unavailable; resuming the turn"),
            "{err}"
        );
        assert_eq!(String::from_utf8(out).unwrap(), "Done.\n");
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

    /// `--unattended` names the mode on the turn it starts; in `wait` a
    /// prompt this command would deny is left for another client.
    #[tokio::test]
    async fn unattended_wait_leaves_a_prompt_for_another_client() {
        let daemon = ScriptedDaemon::new(delegation());
        let mut waiting = request(false, true);
        waiting.unattended = Some(UnattendedMode::Wait);
        let (mut out, mut err) = (Vec::new(), Vec::new());

        let report = run_ask(&daemon, waiting, &mut out, &mut err).await.unwrap();

        assert_eq!(
            daemon.started.lock().unwrap()[0].unattended,
            Some(UnattendedMode::Wait)
        );
        assert!(daemon.confirmations.lock().unwrap().is_empty());
        assert!(report.denied.is_empty());
        let err = String::from_utf8(err).unwrap();
        assert!(
            err.contains("run_coding_task waits for an answer from another client (session "),
            "{err}"
        );

        let automated = ScriptedDaemon::new(delegation());
        let mut automate = request(true, false);
        automate.unattended = Some(UnattendedMode::Automate);
        run_ask(&automated, automate, &mut Vec::new(), &mut Vec::new())
            .await
            .unwrap();
        assert_eq!(
            automated.started.lock().unwrap()[0].unattended,
            Some(UnattendedMode::Automate)
        );
        // Not waiting: `--yes` still answers.
        assert_eq!(automated.confirmations.lock().unwrap().len(), 1);
    }

    #[test]
    fn unattended_is_parsed_from_the_command_line() {
        use clap::Parser;
        #[derive(Parser)]
        struct Cli {
            #[command(flatten)]
            ask: AskCommand,
        }
        let parsed = Cli::try_parse_from(["ask", "--unattended", "automate", "hi"]).unwrap();
        assert_eq!(parsed.ask.unattended, Some(UnattendedArg::Automate));
        assert!(Cli::try_parse_from(["ask", "--unattended", "never", "hi"]).is_err());
        assert_eq!(
            Cli::try_parse_from(["ask", "hi"]).unwrap().ask.unattended,
            None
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
        assert_eq!(json["tasks"], serde_json::json!([]));
        assert!(json.get("error").is_none());
    }

    /// F20: a refused delegation fails the command, naming `--yes`; a
    /// refused tool the turn did without does not.
    #[test]
    fn a_refused_delegation_fails_the_command() {
        let refused = AskReport {
            denied: vec!["run_coding_task".into()],
            ..AskReport::default()
        };
        let error = outcome(&refused).unwrap_err();
        assert_eq!(error.exit_status(), 5);
        assert!(error.to_string().contains("--yes"), "{error}");

        for name in ["bash", "run_command", "run_checks"] {
            let other = AskReport {
                denied: vec![name.into()],
                ..AskReport::default()
            };
            assert!(outcome(&other).is_ok(), "{name}");
        }
    }

    /// I-087 S1: an auto turn writes files itself, so a refused write fails
    /// the command as a refused delegation does, naming what was refused.
    #[test]
    fn a_refused_file_write_fails_the_command() {
        for name in ["write_file", "edit_file"] {
            let refused = AskReport {
                denied: vec!["bash".into(), name.into()],
                ..AskReport::default()
            };
            let error = outcome(&refused).unwrap_err();
            assert_eq!(error.exit_status(), 5, "{name}");
            let message = error.to_string();
            assert!(message.contains("--yes"), "{message}");
            assert!(message.contains(name), "{message}");
            assert!(!message.contains("bash"), "{message}");
        }
    }

    /// F22: a routed delegation's failed report, which its reply is, shows
    /// one line in the stream; a model-made one's shows whole.
    #[test]
    fn a_delegation_error_streams_its_first_line_only() {
        let report = "Coding task task-1 failed after its retries\nTargets: src/util.rs\nNothing was applied.";
        assert_eq!(
            tool_error_line("routed-0193", report),
            "Coding task task-1 failed after its retries"
        );
        assert_eq!(
            tool_error_line("call_1", report),
            report,
            "a model-made delegation's reply may not restate its report"
        );
    }

    #[tokio::test]
    async fn the_turns_tasks_are_reported_and_a_failed_one_fails_the_command() {
        let mut daemon = ScriptedDaemon::new(delegation());
        daemon.tasks = vec![
            task(1, "Failed", "0193-session", None),
            task(2, "Running", "another-session", None),
            task(3, "Passed", "0193-session", Some(1)),
        ];
        let (mut out, mut err) = (Vec::new(), Vec::new());

        let report = run_ask(&daemon, request(true, true), &mut out, &mut err)
            .await
            .unwrap();

        let ids: Vec<&str> = report.tasks.iter().map(|task| task.id.as_str()).collect();
        assert_eq!(ids, [task(1, "", "", None).id, task(3, "", "", None).id]);
        let err = String::from_utf8(err).unwrap();
        assert!(
            err.contains(&format!("task {} Failed: step 1\n", ids[0])),
            "{err}"
        );
        assert!(
            err.contains(&format!("  task {} Passed: step 3\n", ids[1])),
            "{err}"
        );
        let error = outcome(&report).unwrap_err();
        assert_eq!(error.exit_status(), 5);
        assert!(error.to_string().contains(ids[0]), "{error}");
    }

    #[tokio::test]
    async fn a_failed_child_under_a_passed_task_does_not_fail_the_command() {
        let mut daemon = ScriptedDaemon::new(delegation());
        daemon.tasks = vec![
            task(1, "Passed", "0193-session", None),
            task(2, "Failed", "0193-session", Some(1)),
        ];
        let (mut out, mut err) = (Vec::new(), Vec::new());

        let report = run_ask(&daemon, request(true, false), &mut out, &mut err)
            .await
            .unwrap();

        assert_eq!(report.tasks.len(), 2);
        assert!(outcome(&report).is_ok());
    }

    #[tokio::test]
    async fn a_failure_redone_later_without_failing_does_not_fail_the_command() {
        let attempt = |id, state, at: &str| TaskSummary {
            description: "fix the divide".into(),
            created_at: at.into(),
            ..task(id, state, "0193-session", None)
        };
        let mut daemon = ScriptedDaemon::new(delegation());
        daemon.tasks = vec![
            attempt(1, "Failed", "2026-10-26T00:00:01Z"),
            attempt(2, "Merged", "2026-10-26T00:00:02Z"),
        ];
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let report = run_ask(&daemon, request(true, false), &mut out, &mut err)
            .await
            .unwrap();
        assert!(outcome(&report).is_ok());

        // A failure after the work finished, or of other work, still counts.
        daemon.tasks = vec![
            attempt(1, "Merged", "2026-10-26T00:00:01Z"),
            attempt(2, "Failed", "2026-10-26T00:00:02Z"),
            task(3, "Failed", "0193-session", None),
        ];
        let report = run_ask(&daemon, request(true, false), &mut out, &mut err)
            .await
            .unwrap();
        let failed: Vec<&str> = report
            .failed_tasks()
            .iter()
            .map(|task| task.id.as_str())
            .collect();
        assert_eq!(failed.len(), 2, "{failed:?}");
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
        let text = error.to_string();
        assert!(
            text.contains("keeping what it changed")
                && text.contains("koteli-cli chat --resume 0193-session"),
            "{text}"
        );
    }

    #[test]
    fn conversation_ids_are_uuids() {
        let id = new_conversation_id();
        assert_eq!(id.len(), 36, "{id}");
        assert_ne!(id, new_conversation_id());
    }
}
