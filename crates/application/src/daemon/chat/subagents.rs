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

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use koteli_agents::SeenFiles;
use koteli_core::chat::{
    ChatBackend, ChatFailure, ChatResponse, ConfirmationAction, Conversation, NOT_ALLOWED,
};
use koteli_core::task_policy::{JoinKind, TargetJoin, target_joins};
use koteli_core::tool::{ChatMessage, Tool, ToolCall, ToolConcurrency, ToolDef, ToolResult};
use koteli_core::tool_loop::{
    ToolDecision, ToolLoopConfig, ToolLoopObserver, ToolSpend, run_tool_loop,
};
use koteli_infrastructure::tools::KeptOutside;
use koteli_shared::id::TaskId;
use serde_json::{Value, json};
use tokio::sync::Semaphore;
use tracing::info;

use super::coding_task::ProgressSink;
use super::usage::ChatUsageTotals;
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

/// Tokens one agent may spend before it is told to answer from what it has
/// (I-091 S6).
///
/// WHY this many: live, an explorer read for 23 minutes and 1.45M tokens,
/// where the change agents of P28 and P29 spent at most 26,000 each and an
/// explorer that answered P28's question 17,000.
pub(super) const AGENT_TOKEN_BUDGET: u64 = 300_000;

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
    /// The turn's context window, each agent's too; `None` when unknown.
    pub(super) context_window: Option<u64>,
    /// Where each agent's model calls are counted in the turn's tokens.
    pub(super) spend: Arc<ToolSpend>,
    /// Where each agent's model calls are counted in the daemon's chat
    /// usage, under the turn's model.
    pub(super) usage: ChatUsageTotals,
    pub(super) model: String,
    /// The change calls running, for a stop to tell what their agents
    /// wrote.
    pub(super) running: RunningChanges,
}

/// A part's files, and each file's bytes as its call started (`None`:
/// missing).
type PartBefore = (Vec<String>, Vec<Option<Vec<u8>>>);

/// Each running change call's parts as the call started, by the call's id.
#[derive(Default)]
pub(super) struct RunningChanges(
    std::sync::Mutex<std::collections::HashMap<String, Vec<PartBefore>>>,
);

impl RunningChanges {
    fn start(&self, call_id: &str, parts: Vec<PartBefore>) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(call_id.to_owned(), parts);
    }

    fn end(&self, call_id: &str) -> Option<Vec<PartBefore>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(call_id)
    }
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
    /// What the agent stopped at, when it was told to answer or ran out of
    /// turns.
    stopped: Option<WrapUp>,
    changed: Vec<String>,
    /// The files its commands changed outside its part, kept as they are
    /// (I-098 S7).
    outside: Vec<String>,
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

    /// WHY: a stopped turn keeps only the calls that returned, and this
    /// call's agents finish their writes long before it does (ADR-0024
    /// Decision 4); `None` when none of them changed a file, so the stop
    /// rolls back as before.
    async fn stopped_result(&self, call: &ToolCall) -> Option<ToolResult> {
        let change = self.change.as_ref()?;
        let parts = self.running.end(&call.id)?;
        let mut lines = Vec::new();
        for (index, (files, before)) in parts.iter().enumerate() {
            let after = change.contents(files).await;
            let changed: Vec<&str> = files
                .iter()
                .zip(before.iter().zip(&after))
                .filter(|(_, (before, after))| before != after)
                .map(|(file, _)| file.as_str())
                .collect();
            if !changed.is_empty() {
                lines.push(format!(
                    "agent {} ({}): changed {}",
                    index + 1,
                    files.join(", "),
                    changed.join(", ")
                ));
            }
        }
        if lines.is_empty() {
            return None;
        }
        Some(ToolResult::Text(format!(
            "The turn stopped before its change agents finished; what they wrote is kept.\n\n{}",
            lines.join("\n")
        )))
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

    /// An agent's observer, counting its spend in the turn's.
    fn observer(&self, agent: Agent, lines: Lines) -> AgentObserver {
        AgentObserver {
            agent,
            lines,
            spend: self.spend.clone(),
            usage: self.usage.clone(),
            model: self.model.clone(),
            spent: 0,
            max_turns: self.max_turns,
            wrap_up: None,
            told: false,
        }
    }

    /// WHY no limit message: the agent's report adds its own stop line
    /// after its answer, which its last call asks for, at its limit
    /// (I-100 S1) or after refused repeats (S2).
    fn loop_config(&self, agent: &Agent) -> ToolLoopConfig {
        let refused = koteli_core::chat::MAX_REFUSED_REPEATS;
        let mut config = ToolLoopConfig::new(self.max_turns)
            // WHY only at the limit: at the warning before it the agent is
            // told to answer with what it has.
            .with_context_fit(koteli_core::tool_loop::CONTEXT_OVERFLOW_PERCENT)
            .with_max_identical_calls(koteli_core::chat::MAX_IDENTICAL_TOOL_CALLS)
            .with_final_answer(format!(
                "This is your last reply: you have reached your turn limit, and no tool \
                 will run. Answer now with {}.",
                what_to_answer(agent)
            ))
            .with_repeat_stop(
                refused,
                format!(
                    "This is your last reply: your calls were refused {refused} times in a row \
                     as repeats, and no tool will run. Answer now with {}.",
                    what_to_answer(agent)
                ),
                "",
            );
        config.max_turn_message = String::new();
        config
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
        conversation.request_context.context_window = self.context_window;
        conversation
            .messages
            .push(ChatMessage::user(prompt.to_owned()));
        let config = self.loop_config(&Agent::Explorer);
        let mut observer = self.observer(Agent::Explorer, Lines::new(progress));
        let outcome = run_tool_loop(
            self.backend.as_ref(),
            tools,
            &mut conversation,
            config,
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
                if let Some(stopped) = observer.ended(&outcome) {
                    text.push_str(&format!(
                        "\n\n(The explorer stopped at {}.)",
                        stopped.reason()
                    ));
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
        let mut before = Vec::with_capacity(args.parts.len());
        for part in &args.parts {
            before.push((part.files.clone(), change.contents(&part.files).await));
        }
        self.running.start(&call.id, before);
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
        self.running.end(&call.id);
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
        conversation.request_context.context_window = self.context_window;
        let seen = SeenFiles::default();
        conversation.messages = change.brief(index, parts, joins, &before, &seen).await;
        let kept = KeptOutside::default();
        let tools = change.parts.for_files(&part.files, &kept, seen);
        let mut observer = self.observer(
            Agent::Change {
                number: index + 1,
                files: part.files.join(", "),
                call_id: call_id.to_owned(),
                progress: self.progress.clone(),
            },
            lines,
        );
        let config = self.loop_config(&observer.agent);
        let outcome = run_tool_loop(
            self.backend.as_ref(),
            &tools,
            &mut conversation,
            config,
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
                stopped: observer.ended(&outcome),
                answer: Ok(outcome.final_content),
                changed,
                outside: kept.paths(),
            },
            Err(failure) => Finished {
                answer: Err(failure.to_string()),
                stopped: None,
                changed,
                outside: kept.paths(),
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
    /// of its files. A file it shows whole is noted in `seen`, so the agent
    /// may replace it without reading it again (I-103 S12e).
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
        seen: &SeenFiles,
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
                Some(bytes) => {
                    seen.read(Path::new(file), bytes);
                    format!("file: {file}\n{}", String::from_utf8_lossy(bytes))
                }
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
        // WHY named here: the root decides what to do with them, and only
        // this result reaches it (I-098 S7).
        if !finished.outside.is_empty() {
            text.push_str(&format!(
                "; its commands also changed {}, outside its files: kept as they are, and \
                 /undo takes them back",
                finished.outside.join(", ")
            ));
        }
        if let Some(stopped) = finished.stopped {
            text.push_str(&format!("; it stopped at {}", stopped.reason()));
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

/// What `agent` answers with when it must answer now.
fn what_to_answer(agent: &Agent) -> &'static str {
    match agent {
        Agent::Explorer => "what you found, and what you could not check",
        Agent::Change { .. } => "what you changed, and what of your part is left undone",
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

/// What an agent stopped at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WrapUp {
    /// It spent [`AGENT_TOKEN_BUDGET`].
    Budget,
    /// Its request neared the context window.
    Context,
    /// It neared, or reached, its turn limit.
    Turns,
    /// It kept repeating calls that were refused (I-100 S2).
    Repeats,
}

impl WrapUp {
    fn reason(self) -> String {
        match self {
            WrapUp::Budget => "its token budget".into(),
            WrapUp::Context => "its context window".into(),
            WrapUp::Turns => "its turn limit".into(),
            WrapUp::Repeats => format!(
                "repeated calls refused {} times in a row",
                koteli_core::chat::MAX_REFUSED_REPEATS
            ),
        }
    }
}

/// What one agent shows and asks through the root turn.
struct AgentObserver {
    agent: Agent,
    lines: Lines,
    spend: Arc<ToolSpend>,
    usage: ChatUsageTotals,
    model: String,
    /// Tokens the agent's model calls spent.
    spent: u64,
    max_turns: u32,
    /// What the agent must stop at, once it must.
    wrap_up: Option<WrapUp>,
    /// Whether it was told to answer now.
    told: bool,
}

impl AgentObserver {
    /// What the agent stopped at: what it was told to answer at, else its
    /// turn limit when it ran out of turns.
    fn stopped(&self, hit_turn_limit: bool) -> Option<WrapUp> {
        match self.wrap_up {
            Some(wrap_up) if self.told => Some(wrap_up),
            _ => hit_turn_limit.then_some(WrapUp::Turns),
        }
    }

    /// What the agent's run ended at: what it was told to answer at, else
    /// a run of refused repeats, else its turn limit.
    fn ended(&self, outcome: &koteli_core::tool_loop::ToolLoopOutcome) -> Option<WrapUp> {
        self.stopped(outcome.hit_turn_limit)
            .or(outcome.stopped_repeating.then_some(WrapUp::Repeats))
    }

    /// Mark that the agent must answer now, keeping the first reason.
    fn wrap_up(&mut self, reason: WrapUp) {
        self.wrap_up.get_or_insert(reason);
    }

    /// What the agent is told when it must answer now.
    fn answer_now(&self, reason: WrapUp) -> String {
        let what = what_to_answer(&self.agent);
        format!(
            "Stop: you have reached {}. Answer now with {what}. Tool calls from here on are \
             not run.",
            reason.reason()
        )
    }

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
            reasoning_tokens = usage.and_then(|usage| usage.reasoning_tokens),
            "agent model call done"
        );
        // WHY the turn's: live, a turn's usage held the root's calls alone
        // where its agents spent as much again (I-091 S4).
        self.spend.add(response.token_usage);
        if let Some(usage) = usage {
            self.usage.record(&self.model, usage);
        }
        self.spent = self.spent.saturating_add(response.token_usage);
        if self.spent >= AGENT_TOKEN_BUDGET {
            self.wrap_up(WrapUp::Budget);
        }
    }

    /// WHY two turns before the limit: the agent's next answer is its
    /// last, and the limit's own message holds nothing it found.
    async fn before_model_turn(&mut self, turn: u32) -> Result<(), ChatFailure> {
        if turn.saturating_add(2) >= self.max_turns {
            self.wrap_up(WrapUp::Turns);
        }
        Ok(())
    }

    async fn on_context_pressure(&mut self, _estimated_tokens: u64, _percent: u8) {
        self.wrap_up(WrapUp::Context);
    }

    async fn take_user_messages(&mut self) -> Vec<String> {
        match self.wrap_up {
            Some(reason) if !self.told => {
                self.told = true;
                info!(agent = %self.name(), reason = reason.reason(), spent = self.spent, "an agent is told to answer now");
                vec![self.answer_now(reason)]
            }
            _ => Vec::new(),
        }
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
        // WHY from the response that reached the limit, before the agent is
        // told: the loop checks the context after it takes the agent's
        // messages, so the word to answer goes in the next request, and
        // the reads of this round could take that request past the window
        // (I-091 S5).
        if let Some(reason) = self.wrap_up {
            return ToolDecision::Skip(ToolResult::Error(format!(
                "{} was not run: {} reached {}; answer now",
                call.name,
                self.name(),
                reason.reason()
            )));
        }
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
            "agent {number} ({files}) asks to run {}.\n{}",
            call.name,
            koteli_core::tool::call_to_allow(def, &call.args)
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

#[cfg(test)]
mod tests {
    use koteli_shared::context::{LlmCallTelemetry, LlmUsage};

    use super::*;

    /// Files that share nothing, so a brief shows a part's own files only.
    struct Unrelated;

    #[async_trait]
    impl TargetCoupling for Unrelated {
        async fn coupling(&self, _targets: &[String]) -> koteli_core::task_policy::Coupling {
            koteli_core::task_policy::Coupling::default()
        }
    }

    /// I-103 S12e: an agent has seen each file its brief shows whole, so it
    /// replaces one without reading it again, unless the file changed since;
    /// one too long to show it reads first.
    #[tokio::test]
    async fn an_agent_has_seen_the_files_its_brief_shows_whole() {
        let root = tempfile::tempdir().unwrap();
        let put = |name: &str, text: &str| std::fs::write(root.path().join(name), text).unwrap();
        put("shown.rs", "one\n");
        put("moved.rs", "one\n");
        put("long.rs", &"// one\n".repeat(MAX_BRIEF_FILE_BYTES / 7 + 1));
        let workspace = crate::chat_tools::turn_workspace(
            &root.path().to_string_lossy(),
            koteli_shared::task::ToolPermissions::default(),
            koteli_infrastructure::process::AgentShellMode::Disabled,
            None,
            crate::chat_tools::ChatWorkspaceStore::WorkingTreeOnly.into(),
            None,
            None,
        )
        .unwrap();
        let change = ChangeTools {
            parts: workspace.part_tools(),
            checks: None,
            coupling: Arc::new(Unrelated),
            coupling_prefix: None,
            code_graph: CodeGraphService::new(root.path().to_path_buf()),
            graph_prefix: None,
        };
        let files = ["shown.rs", "moved.rs", "long.rs", "new.rs"].map(str::to_owned);
        let part = Part {
            prompt: "rewrite them".into(),
            files: files.to_vec(),
        };
        let seen = SeenFiles::default();
        let before = change.contents(&part.files).await;
        let brief = change
            .brief(0, std::slice::from_ref(&part), &[], &before, &seen)
            .await;
        assert!(brief.iter().any(|m| m.content == "file: shown.rs\none\n"));
        put("moved.rs", "another's\n");

        let tools = (change.parts).for_files(&part.files, &KeptOutside::default(), seen);
        let write = tools.iter().find(|tool| tool.def().name == "write_file");
        let write = write.expect("a write_file tool");
        for (file, refused) in [
            ("shown.rs", None),
            (
                "moved.rs",
                Some("changed since this conversation last read"),
            ),
            ("long.rs", Some("this conversation has not read it")),
            ("new.rs", None),
        ] {
            let result = write
                .call(json!({ "path": file, "content": "two\n" }))
                .await;
            match (refused, &result) {
                (None, ToolResult::Text(_)) => {}
                (Some(why), ToolResult::Error(message)) if message.contains(why) => {}
                _ => panic!("{file}: {result:?}"),
            }
        }
    }

    fn observer(max_turns: u32) -> AgentObserver {
        AgentObserver {
            agent: Agent::Explorer,
            lines: Lines::new(ProgressSink::default()),
            spend: Arc::new(ToolSpend::default()),
            usage: ChatUsageTotals::default(),
            model: "stub-model".into(),
            spent: 0,
            max_turns,
            wrap_up: None,
            told: false,
        }
    }

    fn read() -> (ToolCall, ToolDef) {
        let call = ToolCall {
            id: "call_1".into(),
            name: "read_file".into(),
            args: json!({"path": "src/a.rs"}),
        };
        let def = ToolDef {
            name: "read_file".into(),
            description: String::new(),
            input_schema: json!({"type": "object"}),
            is_destructive: false,
        };
        (call, def)
    }

    async fn runs(agent: &mut AgentObserver) -> Result<(), String> {
        let (call, def) = read();
        match agent.before_tool_call(&call, &def).await {
            ToolDecision::Execute => Ok(()),
            ToolDecision::Skip(ToolResult::Error(error)) => Err(error),
            _ => Err("decided otherwise".into()),
        }
    }

    /// A model that reads one more file each request until it is told to
    /// answer, then answers.
    struct ReadsUntilTold;

    #[async_trait]
    impl ChatBackend for ReadsUntilTold {
        async fn chat(
            &self,
            messages: &[ChatMessage],
            _system_prompt: Option<&str>,
            _tools: &[ToolDef],
        ) -> Result<ChatResponse, ChatFailure> {
            let told = messages
                .iter()
                .any(|message| message.content.starts_with("Stop: you have reached"));
            let read = messages
                .iter()
                .filter(|message| message.role == koteli_core::tool::ChatRole::Tool)
                .count();
            Ok(ChatResponse {
                content: if told {
                    "found it".into()
                } else {
                    String::new()
                },
                reasoning: String::new(),
                reasoning_signature: None,
                provider_state: None,
                tool_calls: if told {
                    Vec::new()
                } else {
                    vec![ToolCall {
                        id: format!("call_{read}"),
                        name: "read_file".into(),
                        args: json!({"path": format!("src/{read}.rs")}),
                    }]
                },
                token_usage: 1,
                telemetry: None,
            })
        }
    }

    /// A model that reads one more file each request, whatever it is told,
    /// until a request asks for text, as an agent's last allowed call does
    /// (I-100 S1); it then answers with how many reads it saw.
    struct ReadsUntilAskedForText;

    #[async_trait]
    impl ChatBackend for ReadsUntilAskedForText {
        async fn chat(
            &self,
            _messages: &[ChatMessage],
            _system_prompt: Option<&str>,
            _tools: &[ToolDef],
        ) -> Result<ChatResponse, ChatFailure> {
            Err(ChatFailure::invalid("asked without context"))
        }

        async fn chat_with_context(
            &self,
            messages: &[ChatMessage],
            _system_prompt: Option<&str>,
            tools: &[ToolDef],
            request_context: &koteli_core::chat::LlmRequestContext,
        ) -> Result<ChatResponse, ChatFailure> {
            let read = messages
                .iter()
                .filter(|message| message.role == koteli_core::tool::ChatRole::Tool)
                .count();
            let text_only = request_context.text_only && !tools.is_empty();
            Ok(ChatResponse {
                content: if text_only {
                    format!("read {read} files; the count is in src/1.rs")
                } else {
                    String::new()
                },
                reasoning: String::new(),
                reasoning_signature: None,
                provider_state: None,
                tool_calls: if text_only {
                    Vec::new()
                } else {
                    vec![ToolCall {
                        id: format!("call_{read}"),
                        name: "read_file".into(),
                        args: json!({"path": format!("src/{read}.rs")}),
                    }]
                },
                token_usage: 1,
                telemetry: None,
            })
        }
    }

    /// I-100 S1: an explorer that read on after it was told to answer
    /// reached its limit with no answer; its last allowed call asks for
    /// text, and its report is that answer and its own stop line.
    #[tokio::test]
    async fn an_explorer_at_its_turn_limit_answers_from_its_last_call() {
        let tool = AgentTool {
            backend: Arc::new(ReadsUntilAskedForText),
            explore: Some(vec![Arc::new(LongFiles) as Arc<dyn Tool>]),
            change: None,
            at_once: Arc::new(Semaphore::new(1)),
            progress: ProgressSink::default(),
            max_turns: 4,
            context_window: None,
            spend: Arc::new(ToolSpend::default()),
            usage: ChatUsageTotals::default(),
            model: "stub-model".into(),
            running: RunningChanges::default(),
        };

        let result = tool
            .call(json!({"kind": "explore", "prompt": "find the count"}))
            .await;

        let ToolResult::Text(answer) = result else {
            panic!("the explorer failed: {result:?}");
        };
        // WHY 3 results: two reads ran; told to answer two calls before its
        // limit, the agent read on and was refused; its fourth call, the
        // last, asked for text.
        assert_eq!(
            answer,
            "read 3 files; the count is in src/1.rs\n\n(The explorer stopped at its turn limit.)"
        );
    }

    /// A model that reads `files` in turn, one on every request, until one
    /// asks for text, then answers with how many results it saw; it keeps
    /// what that request told it last.
    struct RereadsFiles {
        files: &'static [&'static str],
        told: std::sync::Mutex<String>,
    }

    #[async_trait]
    impl ChatBackend for RereadsFiles {
        async fn chat(
            &self,
            _messages: &[ChatMessage],
            _system_prompt: Option<&str>,
            _tools: &[ToolDef],
        ) -> Result<ChatResponse, ChatFailure> {
            Err(ChatFailure::invalid("asked without context"))
        }

        async fn chat_with_context(
            &self,
            messages: &[ChatMessage],
            _system_prompt: Option<&str>,
            _tools: &[ToolDef],
            request_context: &koteli_core::chat::LlmRequestContext,
        ) -> Result<ChatResponse, ChatFailure> {
            let results = messages
                .iter()
                .filter(|message| message.role == koteli_core::tool::ChatRole::Tool)
                .count();
            let text_only = request_context.text_only;
            if text_only {
                *self.told.lock().unwrap() = messages
                    .last()
                    .map(|message| message.content.clone())
                    .unwrap_or_default();
            }
            Ok(ChatResponse {
                content: if text_only {
                    format!("src/a.rs holds the count; {results} results")
                } else {
                    String::new()
                },
                reasoning: String::new(),
                reasoning_signature: None,
                provider_state: None,
                tool_calls: if text_only {
                    Vec::new()
                } else {
                    vec![ToolCall {
                        id: format!("call_{results}"),
                        name: "read_file".into(),
                        args: json!({"path": self.files[results % self.files.len()]}),
                    }]
                },
                token_usage: 1,
                telemetry: None,
            })
        }
    }

    /// I-100 S2: an agent that asks for one refused read again and again
    /// answers after three refusals, not at its turn limit, and its report
    /// says why it stopped; so does one whose reads take turns (I-103 S12d).
    #[tokio::test]
    async fn an_explorer_that_rereads_its_files_answers_after_three_refusals() {
        // WHY each count: three reads are refused, after two of the one
        // file, or five of the two: the first came once before the second,
        // which was new, and twice after it.
        for (files, results) in [
            (&["src/a.rs"] as &'static [&'static str], 5),
            (&["src/a.rs", "src/b.rs"], 8),
        ] {
            let backend = Arc::new(RereadsFiles {
                files,
                told: std::sync::Mutex::default(),
            });
            let tool = AgentTool {
                backend: backend.clone(),
                explore: Some(vec![Arc::new(LongFiles) as Arc<dyn Tool>]),
                change: None,
                at_once: Arc::new(Semaphore::new(1)),
                progress: ProgressSink::default(),
                max_turns: 50,
                context_window: None,
                spend: Arc::new(ToolSpend::default()),
                usage: ChatUsageTotals::default(),
                model: "stub-model".into(),
                running: RunningChanges::default(),
            };

            let result = tool
                .call(json!({"kind": "explore", "prompt": "find the count"}))
                .await;

            let ToolResult::Text(answer) = result else {
                panic!("the explorer failed: {result:?}");
            };
            assert_eq!(
                answer,
                format!(
                    "src/a.rs holds the count; {results} results\n\n(The explorer stopped at \
                     repeated calls refused 3 times in a row.)"
                )
            );
            let told = backend.told.lock().unwrap().clone();
            assert!(
                told.starts_with(
                    "This is your last reply: your calls were refused 3 times in a row as \
                     repeats, and no tool will run."
                ),
                "{told}"
            );
        }
    }

    /// A `read_file` whose every file is about 2,000 tokens long.
    struct LongFiles;

    #[async_trait]
    impl Tool for LongFiles {
        fn def(&self) -> ToolDef {
            read().1
        }

        async fn call(&self, _args: Value) -> ToolResult {
            ToolResult::Text("x".repeat(8_000))
        }
    }

    /// Live, a request past the warning was sent with no word to answer,
    /// and the round's reads it asked for ran: on a 65,536-token model the
    /// next request would have passed the window and failed the explorer.
    #[tokio::test]
    async fn an_explorer_near_its_context_window_answers_before_it_overflows() {
        let tool = AgentTool {
            backend: Arc::new(ReadsUntilTold),
            explore: Some(vec![Arc::new(LongFiles) as Arc<dyn Tool>]),
            change: None,
            at_once: Arc::new(Semaphore::new(1)),
            progress: ProgressSink::default(),
            max_turns: 50,
            context_window: Some(10_000),
            spend: Arc::new(ToolSpend::default()),
            usage: ChatUsageTotals::default(),
            model: "stub-model".into(),
            running: RunningChanges::default(),
        };

        let result = tool
            .call(json!({"kind": "explore", "prompt": "find the count"}))
            .await;

        let ToolResult::Text(answer) = result else {
            panic!("the explorer failed: {result:?}");
        };
        assert!(answer.starts_with("found it"), "{answer}");
        assert!(
            answer.ends_with("(The explorer stopped at its context window.)"),
            "{answer}"
        );
    }

    #[tokio::test]
    async fn an_agent_near_its_context_window_is_told_once_to_answer_and_its_calls_then_refused() {
        let mut agent = observer(50);
        assert_eq!(runs(&mut agent).await, Ok(()));

        agent.on_context_pressure(52_000, 80).await;

        let told = agent.take_user_messages().await;
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(
            told[0].contains("reached its context window") && told[0].contains("Answer now"),
            "{told:?}"
        );
        assert!(agent.take_user_messages().await.is_empty(), "told once");
        assert_eq!(
            runs(&mut agent).await,
            Err("read_file was not run: explorer reached its context window; answer now".into())
        );
        assert_eq!(agent.stopped(false), Some(WrapUp::Context));
    }

    #[tokio::test]
    async fn an_agent_two_turns_from_its_limit_is_told_to_answer() {
        let mut agent = observer(10);

        agent.before_model_turn(7).await.unwrap();
        assert!(agent.take_user_messages().await.is_empty());
        assert_eq!(
            agent.stopped(true),
            Some(WrapUp::Turns),
            "out of turns untold"
        );

        agent.before_model_turn(8).await.unwrap();
        let told = agent.take_user_messages().await;
        assert!(told[0].contains("reached its turn limit"), "{told:?}");
    }

    #[tokio::test]
    async fn an_agents_model_call_counts_in_the_turns_tokens_and_the_daemons_usage() {
        let mut agent = observer(50);
        let response = ChatResponse {
            content: String::new(),
            reasoning: String::new(),
            reasoning_signature: None,
            provider_state: None,
            tool_calls: Vec::new(),
            token_usage: 120,
            telemetry: Some(LlmCallTelemetry {
                usage: LlmUsage::estimated(100, 20),
                ..LlmCallTelemetry::default()
            }),
        };

        agent.on_model_response(&response).await;

        assert_eq!(agent.spend.take(), 120);
        assert_eq!(agent.usage.snapshot()["stub-model"].model_calls, 1);
        assert!(
            agent.take_user_messages().await.is_empty(),
            "under its budget"
        );
    }
}
