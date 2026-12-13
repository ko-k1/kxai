//! The `agent` tool: explorers and change agents (ADR-0024, I-091 S2 and
//! S3).
//!
//! Each agent is a tool loop on the turn's model, started from a brief this
//! module writes rather than from the conversation. An explorer reads with
//! the turn's reading tools and answers. A change agent writes only its
//! part's files into the root turn's staged writes, its destructive calls
//! confirmed through the turn as the root's are, with the agent named; when
//! every change agent is done the project's checks run once. Each agent's
//! steps reach clients as progress lines under the call that started it,
//! and only the call's result enters the conversation (Decision 7).

use std::sync::Arc;

use async_trait::async_trait;
use koteli_core::chat::{ChatBackend, ChatResponse, ConfirmationAction, Conversation, NOT_ALLOWED};
use koteli_core::task_policy::{JoinKind, TargetJoin, target_joins};
use koteli_core::tool::{ChatMessage, Tool, ToolCall, ToolConcurrency, ToolDef, ToolResult};
use koteli_core::tool_loop::{ToolDecision, ToolLoopConfig, ToolLoopObserver, run_tool_loop};
use koteli_shared::id::TaskId;
use serde_json::{Value, json};
use tokio::sync::Semaphore;
use tracing::info;

use super::coding_task::ProgressSink;
use crate::agent::TargetCoupling;
use crate::chat_tools::PartTools;
use crate::chat_tools::agent::{self as agent_tool, AgentCall, AgentKinds, ChangeArgs, Part};
use crate::chat_tools::paths::{to_inner, to_outer};
use crate::chat_tools::run_checks::RUN_CHECKS_TOOL;
use crate::code_graph::CodeGraphService;

/// Most agents that run at once on a provider that does not run on this
/// machine (ADR-0024 Decision 5).
pub(super) const REMOTE_AT_ONCE: usize = 3;

/// The resolved `[subagents]` settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SubagentSettings {
    /// Agents, explorers and change agents together, that run at once on a
    /// provider running on this machine.
    pub local_at_once: usize,
    /// Whether chat turns are offered `run_coding_task` beside `agent`.
    pub run_coding_task: bool,
}

impl Default for SubagentSettings {
    fn default() -> Self {
        Self {
            local_at_once: 1,
            run_coding_task: false,
        }
    }
}

/// The turn's model with `guidance` ahead of each request, in order, as the
/// root turn has the same guidance.
pub(super) fn guided_backend(
    backend: Arc<dyn koteli_core::model::SamplingBackend>,
    guidance: Vec<ChatMessage>,
) -> Arc<dyn ChatBackend> {
    let mut backend: Arc<dyn ChatBackend> =
        Arc::new(koteli_infrastructure::model::SamplingChatBackend(backend));
    for message in guidance {
        backend = Arc::new(super::instructions::GuidedChatBackend::new(
            backend, message,
        ));
    }
    backend
}

/// Longest answer of one change agent the call's result keeps.
const MAX_ANSWER_BYTES: usize = 4 * 1024;

/// Longest answer of an explorer the call's result keeps.
///
/// WHY larger than a change agent's: the answer is all an explorer gives,
/// where a change agent's work is in the files it changed.
const MAX_EXPLORE_ANSWER_BYTES: usize = 8 * 1024;

/// Longest file a brief shows whole; a longer one is named, to be read.
const MAX_BRIEF_FILE_BYTES: usize = 24 * 1024;

/// What a change agent is told before its brief.
const CHANGE_AGENT_PROMPT: &str = "You are a change agent of koteli. You make one part of a \
change; other agents make the other parts at the same time. You may create or change only the \
files your brief names as this part's, and you may read any file. Make the part's change with \
your tools, check it where you can, and end with a short answer: what you changed, and anything \
the other parts must know. Nobody answers questions while you work, so decide for yourself.";

/// What an explorer is told before its brief.
const EXPLORER_PROMPT: &str = "You are an explorer of koteli. You find out what your brief \
asks by reading the project with your tools: read_file, search_files, grep_code, and the \
code-graph tools where they are offered. You cannot change files or run commands. Read what the \
question needs, then end with a short, exact answer: what you found, naming the files and the \
names it rests on. Nobody answers questions while you work, so decide for yourself.";

/// The `agent` tool of one turn.
pub(super) struct AgentTool {
    /// The turn's model, with the project's instructions and the user's
    /// memory ahead of each request.
    pub(super) backend: Arc<dyn ChatBackend>,
    /// An explorer's tools, the turn's reading tools; `None` when the turn
    /// may not read.
    pub(super) explore: Option<Vec<Arc<dyn Tool>>>,
    /// What change agents are made of; `None` when the turn may not write
    /// and run commands.
    pub(super) change: Option<ChangeTools>,
    /// One permit per agent running, shared by every `agent` call of the
    /// turn (ADR-0024 Decision 5).
    ///
    /// WHY the turn's, not the call's: explore calls of one response run
    /// together, and on a local model their agents share its one context.
    pub(super) at_once: Arc<Semaphore>,
    pub(super) progress: ProgressSink,
    /// Each agent's model turns, the root turn's limit.
    pub(super) max_turns: u32,
}

/// What a turn's change agents are made of.
pub(super) struct ChangeTools {
    pub(super) parts: PartTools,
    /// The turn's `run_checks`, run once when every agent is done.
    pub(super) checks: Option<Arc<dyn Tool>>,
    pub(super) coupling: Arc<dyn TargetCoupling>,
    /// The turn root below the task repository root, which the coupling
    /// names files from; `None` when the turn lies outside it.
    pub(super) coupling_prefix: Option<String>,
    pub(super) code_graph: CodeGraphService,
    /// The turn root below the code graph's root; `None` when outside it.
    pub(super) graph_prefix: Option<String>,
}

/// One part's agent, as it ended.
struct Finished {
    answer: Result<String, String>,
    hit_turn_limit: bool,
    changed: Vec<String>,
}

#[async_trait]
impl Tool for AgentTool {
    fn def(&self) -> ToolDef {
        agent_tool::definition(self.kinds())
    }

    /// WHY per call (ADR-0024 Decision 1): explorers only read, so several
    /// explore calls of one response run at the same time; a change call
    /// writes, and runs alone.
    fn call_concurrency(&self, args: &Value) -> ToolConcurrency {
        if agent_tool::requested_kind(args) == Some(agent_tool::EXPLORE_KIND) {
            ToolConcurrency::Shared
        } else {
            ToolConcurrency::Exclusive
        }
    }

    /// WHY only a change call: an explorer reads as the turn does unasked;
    /// a change call's agents write.
    fn requires_confirmation(&self, args: &Value) -> bool {
        self.change.is_some() && agent_tool::requested_kind(args) == Some(agent_tool::CHANGE_KIND)
    }

    async fn call(&self, args: Value) -> ToolResult {
        let call = ToolCall {
            id: "agent".into(),
            name: agent_tool::AGENT_TOOL.into(),
            args,
        };
        self.invoke(&call).await
    }

    async fn invoke(&self, call: &ToolCall) -> ToolResult {
        let progress = self.progress.for_call(&call.id);
        match AgentCall::parse(&call.args, self.kinds()) {
            Ok(AgentCall::Explore { prompt }) => self.explore(&prompt, progress).await,
            Ok(AgentCall::Change(args)) => self.change(call, args, progress).await,
            Err(reason) => ToolResult::Error(reason),
        }
    }
}

impl AgentTool {
    fn kinds(&self) -> AgentKinds {
        AgentKinds {
            explore: self.explore.is_some(),
            change: self.change.is_some(),
        }
    }

    fn loop_config(&self) -> ToolLoopConfig {
        ToolLoopConfig::new(self.max_turns)
            .with_max_failed_rounds(koteli_core::chat::MAX_FAILED_TOOL_ROUNDS)
            .with_max_identical_calls(koteli_core::chat::MAX_IDENTICAL_TOOL_CALLS)
    }

    /// Run one explorer on `prompt` and return its answer.
    async fn explore(&self, prompt: &str, progress: ProgressSink) -> ToolResult {
        let Some(tools) = &self.explore else {
            return ToolResult::Error("this turn may not read".into());
        };
        // INVARIANT: never closed, so a permit always comes.
        let _permit = self.at_once.acquire().await.ok();
        info!("an explorer starts");
        let mut conversation = Conversation::new(Some(EXPLORER_PROMPT.to_owned()));
        conversation
            .messages
            .push(ChatMessage::user(prompt.to_owned()));
        let mut observer = AgentObserver {
            agent: Agent::Explorer,
            lines: Lines::new(progress),
        };
        let outcome = run_tool_loop(
            self.backend.as_ref(),
            tools,
            &mut conversation,
            self.loop_config(),
            &mut observer,
        )
        .await;
        match outcome {
            Ok(outcome) => {
                let answer = outcome.final_content.trim();
                let mut text = if answer.is_empty() {
                    "The explorer ended without an answer.".to_owned()
                } else {
                    cut(answer, MAX_EXPLORE_ANSWER_BYTES)
                };
                if outcome.hit_turn_limit {
                    text.push_str("\n\n(The explorer stopped at its turn limit.)");
                }
                ToolResult::Text(text)
            }
            Err(failure) => ToolResult::Error(format!("the explorer failed: {failure}")),
        }
    }

    /// Run one change agent per part, then the checks once.
    async fn change(
        &self,
        call: &ToolCall,
        args: ChangeArgs,
        progress: ProgressSink,
    ) -> ToolResult {
        let Some(change) = &self.change else {
            return ToolResult::Error("this turn may not write and run commands".into());
        };
        let call_lines = Lines::new(progress.clone());
        let joins = change.joins(&args.parts).await;
        let total = args.parts.len();
        info!(parts = total, "change agents start");
        let runs = args.parts.iter().enumerate().map(|(index, part)| {
            let joins = &joins;
            let parts = &args.parts;
            let lines = Lines::new(progress.clone());
            async move {
                // INVARIANT: never closed, so a permit always comes.
                let _permit = self.at_once.acquire().await.ok();
                lines
                    .line(format!(
                        "agent {} started: {}",
                        index + 1,
                        part.files.join(", ")
                    ))
                    .await;
                let finished = self
                    .run_part(change, &call.id, index, parts, joins, lines.clone())
                    .await;
                lines
                    .line(format!(
                        "agent {} {}",
                        index + 1,
                        match (&finished.answer, finished.changed.is_empty()) {
                            (Err(_), _) => "failed".to_owned(),
                            (Ok(_), true) => "finished: changed nothing".to_owned(),
                            (Ok(_), false) =>
                                format!("finished: changed {}", finished.changed.join(", ")),
                        }
                    ))
                    .await;
                finished
            }
        });
        let finished = join_all(runs).await;
        let checks = match &change.checks {
            Some(checks) => {
                call_lines.line("checks running".into()).await;
                let check = ToolCall {
                    id: format!("{}:checks", call.id),
                    name: RUN_CHECKS_TOOL.into(),
                    args: json!({}),
                };
                Some(checks.invoke(&check).await)
            }
            None => None,
        };
        ToolResult::Text(report(&args.parts, &finished, checks.as_ref()))
    }

    async fn run_part(
        &self,
        change: &ChangeTools,
        call_id: &str,
        index: usize,
        parts: &[Part],
        joins: &[TargetJoin],
        lines: Lines,
    ) -> Finished {
        let part = &parts[index];
        let before = change.contents(&part.files).await;
        let mut conversation = Conversation::new(Some(CHANGE_AGENT_PROMPT.to_owned()));
        conversation.messages = change.brief(index, parts, joins, &before).await;
        let tools = change.parts.for_files(&part.files);
        let mut observer = AgentObserver {
            agent: Agent::Change {
                number: index + 1,
                files: part.files.join(", "),
                call_id: call_id.to_owned(),
                progress: self.progress.clone(),
            },
            lines,
        };
        let outcome = run_tool_loop(
            self.backend.as_ref(),
            &tools,
            &mut conversation,
            self.loop_config(),
            &mut observer,
        )
        .await;
        let after = change.contents(&part.files).await;
        let changed = part
            .files
            .iter()
            .zip(before.iter().zip(after.iter()))
            .filter(|(_, (before, after))| before != after)
            .map(|(file, _)| file.clone())
            .collect();
        match outcome {
            Ok(outcome) => Finished {
                answer: Ok(outcome.final_content),
                hit_turn_limit: outcome.hit_turn_limit,
                changed,
            },
            Err(failure) => Finished {
                answer: Err(failure.to_string()),
                hit_turn_limit: false,
                changed,
            },
        }
    }
}

impl ChangeTools {
    /// Every join between the parts' files the plan's coupling shows, named
    /// as the turn names files.
    async fn joins(&self, parts: &[Part]) -> Vec<TargetJoin> {
        let Some(prefix) = &self.coupling_prefix else {
            return Vec::new();
        };
        let targets: Vec<String> = parts
            .iter()
            .flat_map(|part| part.files.iter().map(|file| to_outer(prefix, file)))
            .collect();
        let coupling = self.coupling.coupling(&targets).await;
        target_joins(&targets, &coupling)
            .into_iter()
            .filter_map(|join| {
                Some(TargetJoin {
                    from: to_inner(prefix, &join.from)?.to_owned(),
                    to: to_inner(prefix, &join.to)?.to_owned(),
                    kind: join.kind,
                })
            })
            .collect()
    }

    /// Each of `files` as the turn sees it now; an unreadable file reads as
    /// missing.
    async fn contents(&self, files: &[String]) -> Vec<Option<Vec<u8>>> {
        let mut contents = Vec::with_capacity(files.len());
        for file in files {
            contents.push(self.parts.content(file).await.ok().flatten());
        }
        contents
    }

    /// The messages a part's agent starts from: its prompt and grant, what
    /// it shares with the other parts, each of its files, and the code map
    /// of its files.
    ///
    /// WHY one message per file, each opening `file: <path>`: the same
    /// shape a delegated worker's targets take, which a model and the test
    /// fixture both read.
    async fn brief(
        &self,
        index: usize,
        parts: &[Part],
        joins: &[TargetJoin],
        contents: &[Option<Vec<u8>>],
    ) -> Vec<ChatMessage> {
        let part = &parts[index];
        let mut messages = vec![ChatMessage::user(format!(
            "{}\n\nYou are agent {} of {}. This part's files, the only ones you may create or \
             change: {}.",
            part.prompt,
            index + 1,
            parts.len(),
            part.files.join(", ")
        ))];
        let shared = shared_lines(index, parts, joins);
        if !shared.is_empty() {
            messages.push(ChatMessage::user(format!(
                "What this part shares with the other parts, which change at the same time; \
                 keep to what their prompts say of it:\n{}",
                shared.join("\n")
            )));
        }
        for (file, content) in part.files.iter().zip(contents) {
            messages.push(ChatMessage::user(match content {
                None => format!("file: {file} (does not exist yet; create it)"),
                Some(bytes) if bytes.len() > MAX_BRIEF_FILE_BYTES => format!(
                    "file: {file} ({} bytes, too long to show; read it with read_file)",
                    bytes.len()
                ),
                Some(bytes) => format!("file: {file}\n{}", String::from_utf8_lossy(bytes)),
            }));
        }
        if let Some(prefix) = &self.graph_prefix {
            let targets: Vec<String> = part
                .files
                .iter()
                .map(|file| to_outer(prefix, file))
                .collect();
            if let Some(map) = self.code_graph.code_map(&targets).await {
                messages.push(ChatMessage::user(format!(
                    "What uses this part's files and what they use, from the code graph:\n{map}"
                )));
            }
        }
        messages
    }
}

/// Lines naming each join between part `index`'s files and another part's,
/// with the part that changes the other file.
fn shared_lines(index: usize, parts: &[Part], joins: &[TargetJoin]) -> Vec<String> {
    let owner = |file: &str| {
        parts
            .iter()
            .position(|part| part.files.iter().any(|f| f == file))
    };
    joins
        .iter()
        .filter_map(|join| {
            let (from, to) = (owner(&join.from)?, owner(&join.to)?);
            let (ours, theirs, other) = match (from == index, to == index) {
                (true, false) => (&join.from, &join.to, to),
                (false, true) => (&join.to, &join.from, from),
                _ => return None,
            };
            let how = match (join.kind, from == index) {
                (JoinKind::Uses, true) => format!("`{ours}` uses `{theirs}`"),
                (JoinKind::Uses, false) => format!("`{theirs}` uses `{ours}`"),
                (JoinKind::Builds, true) => format!("`{ours}` builds `{theirs}`"),
                (JoinKind::Builds, false) => format!("`{theirs}` builds `{ours}`"),
                (JoinKind::Declares, true) => format!("`{ours}` may declare `{theirs}`"),
                (JoinKind::Declares, false) => format!("`{theirs}` may declare `{ours}`"),
            };
            Some(format!("- {how}; part {} changes `{theirs}`", other + 1))
        })
        .collect()
}

/// The call's result: each agent's answer and changed files, then the
/// check.
fn report(parts: &[Part], finished: &[Finished], checks: Option<&ToolResult>) -> String {
    let mut text = format!("{} change agents finished.", parts.len());
    for (index, (part, finished)) in parts.iter().zip(finished).enumerate() {
        let changed = if finished.changed.is_empty() {
            "changed nothing".to_owned()
        } else {
            format!("changed {}", finished.changed.join(", "))
        };
        text.push_str(&format!(
            "\n\nagent {} ({}): {changed}",
            index + 1,
            part.files.join(", ")
        ));
        if finished.hit_turn_limit {
            text.push_str("; it stopped at its turn limit");
        }
        match &finished.answer {
            Ok(answer) => {
                text.push('\n');
                text.push_str(&cut(answer.trim(), MAX_ANSWER_BYTES));
            }
            Err(reason) => {
                text.push_str(&format!("\nit failed: {}", cut(reason, MAX_ANSWER_BYTES)))
            }
        }
    }
    text.push_str("\n\n");
    match checks {
        Some(ToolResult::Text(checks)) => text.push_str(checks),
        Some(ToolResult::Error(reason)) => {
            text.push_str(&format!("The checks did not run: {reason}"))
        }
        None => text.push_str("No checks ran: this turn cannot run the project's checks."),
    }
    text
}

/// `text`, cut at a character boundary to at most `limit` bytes, saying so.
fn cut(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_owned();
    }
    let mut end = limit;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}… (cut at {limit} bytes)", &text[..end])
}

/// Each future of `runs`, run together and answered in their order.
///
/// WHY not spawned: a stopped turn drops the `agent` call, and with it each
/// agent, where spawned tasks would run on.
async fn join_all<F: std::future::Future>(runs: impl IntoIterator<Item = F>) -> Vec<F::Output> {
    let runs: Vec<_> = runs.into_iter().map(Box::pin).collect();
    let mut outputs: Vec<Option<F::Output>> = runs.iter().map(|_| None).collect();
    let mut runs: Vec<Option<_>> = runs.into_iter().map(Some).collect();
    std::future::poll_fn(|context| {
        let mut pending = false;
        for (run, output) in runs.iter_mut().zip(outputs.iter_mut()) {
            let Some(future) = run else {
                continue;
            };
            match future.as_mut().poll(context) {
                std::task::Poll::Ready(value) => {
                    *output = Some(value);
                    *run = None;
                }
                std::task::Poll::Pending => pending = true,
            }
        }
        if pending {
            std::task::Poll::Pending
        } else {
            std::task::Poll::Ready(())
        }
    })
    .await;
    outputs.into_iter().flatten().collect()
}

/// One agent's progress lines, each under the `agent` call that started
/// it and marked as this agent's own (ADR-0024 Decision 7).
///
/// WHY progress, not the call's live output: a delegated task's steps reach
/// clients so, folded under its call; they never enter the conversation,
/// so the session record's format is unchanged.
#[derive(Clone)]
struct Lines {
    progress: ProgressSink,
    agent: TaskId,
}

impl Lines {
    fn new(progress: ProgressSink) -> Self {
        Self {
            progress,
            agent: TaskId::new(),
        }
    }

    async fn line(&self, text: String) {
        self.progress.publish(self.agent, text).await;
    }
}

/// Which agent a loop runs.
enum Agent {
    Explorer,
    Change {
        number: usize,
        files: String,
        /// The root's `agent` call, which names each confirmation.
        call_id: String,
        /// The turn's sink, which asks the turn's human.
        progress: ProgressSink,
    },
}

/// What one agent shows and asks through the root turn.
struct AgentObserver {
    agent: Agent,
    lines: Lines,
}

impl AgentObserver {
    /// The agent as the daemon's log names it.
    fn name(&self) -> String {
        match &self.agent {
            Agent::Explorer => "explorer".to_owned(),
            Agent::Change { number, .. } => format!("agent {number}"),
        }
    }
}

#[async_trait]
impl ToolLoopObserver for AgentObserver {
    /// WHY logged: the root's model calls are, and a run's tokens then hold
    /// its agents' work (I-091 S4 measures them).
    async fn on_model_response(&mut self, response: &ChatResponse) {
        let usage = response
            .telemetry
            .as_ref()
            .map(|telemetry| &telemetry.usage);
        info!(
            agent = %self.name(),
            input_tokens = usage.and_then(|usage| usage.input_tokens),
            output_tokens = usage.and_then(|usage| usage.output_tokens),
            "agent model call done"
        );
    }

    async fn on_tool_call(&mut self, call: &ToolCall) {
        let agent = self.name();
        let text = match &self.agent {
            Agent::Explorer => step(call),
            Agent::Change { number, .. } => format!("agent {number}: {}", step(call)),
        };
        // WHY logged: the root's calls are, and a run's record then tells
        // what each agent did (I-091 S4 counts them).
        info!(agent = %agent, tool = %call.name, "agent tool call");
        self.lines.line(text).await;
    }

    /// WHY each destructive call asked as the root's is, unless the
    /// session allowed them: a change agent acts with the root turn's
    /// authority (ADR-0024 Decision 4). An explorer has only reading
    /// tools; were one destructive, it is refused, never asked.
    async fn before_tool_call(&mut self, call: &ToolCall, def: &ToolDef) -> ToolDecision {
        if !def.is_destructive {
            return ToolDecision::Execute;
        }
        let Agent::Change {
            number,
            files,
            call_id,
            progress,
        } = &self.agent
        else {
            return ToolDecision::Skip(ToolResult::Error(format!(
                "{} was not run: an explorer only reads",
                call.name
            )));
        };
        if progress.session_allowed() {
            return ToolDecision::Execute;
        }
        let id = format!("{call_id}:agent-{number}:{}", call.id);
        let details = format!(
            "agent {number} ({files}) asks to run {}.\n\n{}\n\n{} with args: {}",
            call.name, def.description, call.name, call.args
        );
        match progress.ask_action(id, &call.name, details).await {
            Some(ConfirmationAction::AllowOnce | ConfirmationAction::AllowDir) => {
                ToolDecision::Execute
            }
            Some(ConfirmationAction::AllowSession) => {
                progress.allow_session();
                ToolDecision::Execute
            }
            Some(ConfirmationAction::AskAgent(message)) => ToolDecision::AddUserMessage {
                result: ToolResult::Error(format!(
                    "{} was not run; the user asked the agent: {message}",
                    call.name
                )),
                message,
            },
            Some(ConfirmationAction::Deny) | None => ToolDecision::Skip(ToolResult::Error(
                format!("{} was not run: {NOT_ALLOWED}", call.name),
            )),
        }
    }

    fn allows_concurrent_tools(&self) -> bool {
        true
    }
}

/// One line for an agent's step: the tool and the path or command it
/// names, cut short.
fn step(call: &ToolCall) -> String {
    let subject = ["path", "command", "pattern", "query"]
        .iter()
        .find_map(|key| call.args.get(*key).and_then(Value::as_str));
    match subject {
        Some(subject) => {
            let subject = subject.lines().next().unwrap_or_default();
            format!("{} {}", call.name, cut(subject, 120))
        }
        None => call.name.clone(),
    }
}
