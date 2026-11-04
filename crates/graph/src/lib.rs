//! The agent graph the Rust clients draw (ADR-0012): agent nodes
//! accumulated from the daemon's event stream, the chat sessions they belong
//! to, and which cards each view shows and where they hang. Pure, so the TUI
//! and the GUI share one set of rules; bounds and rules match the web
//! dashboard's model (`apps/kotelid/web/graph.js`), which is JavaScript.

pub mod layout;
mod snapshot;

use std::collections::{HashMap, HashSet};

use koteli_protocol::{TaskStateCategory, TaskSummary};
use koteli_shared::context::{LlmUsage, LlmUsageStatus};
use koteli_shared::event::{
    AgentControlMode, AgentMessageRole, ApprovalState, ChatTurnOutcome, Event,
};
use koteli_shared::id::{AgentId, TaskId};
use koteli_shared::lifecycle::LifecycleState;
use uuid::Uuid;

pub use layout::{TreeSlots, tree_slots};
pub use snapshot::MAX_STORED_TIMELINE_BYTES;

pub const MAX_GRAPH_NODES: usize = 256;
pub const MAX_NODE_THINKING_STEPS: usize = 100;
pub const MAX_NODE_TOOL_CALLS: usize = 100;
pub const MAX_NODE_TIMELINE: usize = 300;
/// The text a node's timeline holds, about 256 KiB: a message can be 16 KiB,
/// and the daemon keeps every node for its whole life.
pub const MAX_NODE_TIMELINE_BYTES: usize = 256 * 1024;
/// Sessions whose turns the graph remembers; the oldest is forgotten first.
pub const MAX_SESSION_TURNS: usize = 256;

/// What a graph view shows (ADR-0012): every agent, grouped under one root
/// card per chat session; one task's agents; or one session's graph, rooted
/// at its chat agent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GraphScope {
    All,
    Task(TaskId),
    Session(Uuid),
}

impl GraphScope {
    pub fn task(self) -> Option<TaskId> {
        match self {
            Self::Task(task_id) => Some(task_id),
            Self::All | Self::Session(_) => None,
        }
    }
}

const SESSION_ROOT_PREFIX: &str = "session:";

/// The card id of a session's root.
pub fn session_root_id(session: &str) -> String {
    format!("{SESSION_ROOT_PREFIX}{session}")
}

/// A chat session as the root card of its graph: the session's chat agent.
/// Its turns come from the daemon's `ChatTurn*` events and its work from the
/// task list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionRoot {
    pub id: String,
    pub session: String,
    /// The description of its first delegated task, or empty.
    pub title: String,
    pub tasks: usize,
    /// Its tasks that are not settled yet.
    pub open_tasks: usize,
    /// Whether one of its chat turns is running.
    pub turn_running: bool,
    /// How its latest finished turn ended.
    pub last_turn: Option<ChatTurnOutcome>,
    /// The tool whose call its running turn waits for a human to approve.
    pub awaiting_approval: Option<String>,
    first_created_at: Option<String>,
}

/// What a session's chat agent is doing, as its root card says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RootState {
    /// Its running turn waits for a human to approve a tool call.
    AwaitingApproval,
    TurnRunning,
    /// No turn runs, but work it delegated is still open.
    Working,
    TurnFailed,
    Interrupted,
    Idle,
}

impl RootState {
    pub fn label(self) -> &'static str {
        match self {
            Self::AwaitingApproval => "waiting for approval",
            Self::TurnRunning => "turn running",
            Self::Working => "working",
            Self::TurnFailed => "turn failed",
            Self::Interrupted => "interrupted",
            Self::Idle => "idle",
        }
    }

    /// Whether the session is doing something right now.
    pub fn is_busy(self) -> bool {
        matches!(
            self,
            Self::AwaitingApproval | Self::TurnRunning | Self::Working
        )
    }
}

impl SessionRoot {
    /// Its title, or a generic name before its first task is known.
    pub fn display_title(&self) -> String {
        if self.title.is_empty() {
            "Chat session".to_string()
        } else {
            self.title.clone()
        }
    }

    /// A wait for an approval first, then a running turn, then open work,
    /// then how the last turn ended. Mirrored by `rootState` in the web
    /// dashboard's `graph.js`.
    pub fn state(&self) -> RootState {
        if self.awaiting_approval.is_some() {
            RootState::AwaitingApproval
        } else if self.turn_running {
            RootState::TurnRunning
        } else if self.open_tasks > 0 {
            RootState::Working
        } else {
            match self.last_turn {
                Some(ChatTurnOutcome::Failed) => RootState::TurnFailed,
                Some(ChatTurnOutcome::Interrupted) => RootState::Interrupted,
                Some(ChatTurnOutcome::Completed) | None => RootState::Idle,
            }
        }
    }
}

/// What the event stream said about one session's turns.
#[derive(Clone, Debug, Default)]
struct SessionTurns {
    /// The turn that started and has not ended.
    running: Option<String>,
    last: Option<ChatTurnOutcome>,
    /// The tool the running turn waits to have approved.
    awaiting: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GraphNodeState {
    Thinking,
    ToolCalling,
    Completed,
    Failed,
}

impl GraphNodeState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Thinking => "thinking",
            Self::ToolCalling => "calling tools",
            Self::Completed => "done",
            Self::Failed => "failed",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolCallEntry {
    pub tool: String,
    pub args: String,
    pub result: String,
}

/// One thing an agent did, in order, for the agent pane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TimelineEntry {
    Thinking(String),
    Tool(ToolCallEntry),
    Output(String),
    Message {
        role: AgentMessageRole,
        text: String,
    },
    Control(AgentControlMode),
    Approval {
        call_id: String,
        tool: String,
        args: String,
        state: ApprovalState,
    },
    /// The agent's task ended.
    Settled {
        failed: bool,
    },
}

/// What a human can do with an agent now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SteerActions {
    pub ask: bool,
    pub interrupt: bool,
    pub take_control: bool,
    pub release: bool,
}

/// What an agent's model calls cost: the worker reports each call
/// (`LLMCallCompleted`) and its finished run (`AIThinkCompleted`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AgentMetrics {
    pub model_calls: u32,
    pub tokens: u64,
    /// Whether a provider estimated a call's usage instead of reporting it.
    pub estimated: bool,
    /// The model, once the run finished.
    pub model: Option<String>,
    /// The run's wall time, once it finished.
    pub run_ms: Option<u64>,
}

impl AgentMetrics {
    fn has_usage(&self) -> bool {
        self.model_calls > 0 || self.tokens > 0
    }

    fn tokens_text(&self) -> String {
        let approx = if self.estimated { "~" } else { "" };
        format!("{approx}{}", format_tokens(self.tokens))
    }

    /// The card's line, `1.2k tok · 4.1s`; none for an agent that called
    /// no model, as a coordinator does.
    pub fn summary(&self) -> Option<String> {
        if !self.has_usage() {
            return None;
        }
        let mut text = format!("{} tok", self.tokens_text());
        if let Some(ms) = self.run_ms {
            text.push_str(&format!(" · {}", format_duration_ms(ms)));
        }
        Some(text)
    }

    /// The pane's line, `2 model calls · 1.2k tokens · gpt-x · 4.1s`.
    pub fn detail(&self) -> Option<String> {
        if !self.has_usage() {
            return None;
        }
        let calls = if self.model_calls == 1 {
            "call"
        } else {
            "calls"
        };
        let mut parts = vec![
            format!("{} model {calls}", self.model_calls),
            format!("{} tokens", self.tokens_text()),
        ];
        parts.extend(self.model.clone());
        parts.extend(self.run_ms.map(format_duration_ms));
        Some(parts.join(" · "))
    }
}

/// A token count in at most four characters: `830`, `1.2k`, `45k`, `1.2M`.
pub fn format_tokens(tokens: u64) -> String {
    let scaled = |unit: u64, suffix: &str| {
        if tokens < unit * 10 {
            let tenths = tokens * 10 / unit;
            match tenths % 10 {
                0 => format!("{}{suffix}", tenths / 10),
                rest => format!("{}.{rest}{suffix}", tenths / 10),
            }
        } else {
            format!("{}{suffix}", tokens / unit)
        }
    };
    match tokens {
        0..1_000 => tokens.to_string(),
        1_000..1_000_000 => scaled(1_000, "k"),
        _ => scaled(1_000_000, "M"),
    }
}

/// A run's wall time: `850ms`, `4.1s`, `2m 05s`.
pub fn format_duration_ms(ms: u64) -> String {
    match ms {
        0..1_000 => format!("{ms}ms"),
        1_000..60_000 => format!("{}.{}s", ms / 1_000, ms % 1_000 / 100),
        _ => format!("{}m {:02}s", ms / 60_000, ms % 60_000 / 1_000),
    }
}

#[derive(Clone, Debug)]
pub struct GraphNode {
    pub id: String,
    pub label: String,
    pub parent_id: Option<String>,
    pub task_id: String,
    pub state: GraphNodeState,
    /// Its execution lifecycle, from `AgentLifecycleChanged` after it
    /// spawned.
    pub lifecycle: Option<LifecycleState>,
    pub thinking_steps: Vec<String>,
    pub tool_calls: Vec<ToolCallEntry>,
    pub output: Option<String>,
    pub timeline: Vec<TimelineEntry>,
    /// Workers publish their task prompt; only they read steering.
    pub steerable: bool,
    pub control: AgentControlMode,
    pub metrics: AgentMetrics,
    /// The text bytes of [`Self::timeline`].
    timeline_bytes: usize,
    /// Its title, latest line, and waiting approval as a daemon snapshot
    /// gave them, standing in until its timeline or output says otherwise.
    seed_title: Option<String>,
    seed_line: Option<String>,
    seed_approval: Option<String>,
    /// Its thinking steps and tool calls before the snapshot.
    seed_steps: usize,
    seed_tools: usize,
    /// Whether its timeline lacks what happened before a daemon snapshot.
    partial_history: bool,
    /// Events before this cursor are already in it ([`AgentGraph::apply_at`]).
    fresh_from: u64,
}

impl TimelineEntry {
    /// The text it holds, counted against [`MAX_NODE_TIMELINE_BYTES`].
    fn text_bytes(&self) -> usize {
        match self {
            Self::Thinking(text) | Self::Output(text) | Self::Message { text, .. } => text.len(),
            Self::Tool(call) => call.tool.len() + call.args.len() + call.result.len(),
            Self::Approval {
                call_id,
                tool,
                args,
                ..
            } => call_id.len() + tool.len() + args.len(),
            Self::Control(_) | Self::Settled { .. } => 0,
        }
    }

    fn is_task_prompt(&self) -> bool {
        matches!(
            self,
            Self::Message {
                role: AgentMessageRole::Task,
                ..
            }
        )
    }
}

impl GraphNode {
    pub fn is_settled(&self) -> bool {
        matches!(
            self.state,
            GraphNodeState::Completed | GraphNodeState::Failed
        )
    }

    /// Move to the state an agent event reports, unless the node settled.
    ///
    /// WHY: a worker can report a step after its task ended (a sibling's
    /// failure ends the task while it is mid-turn); that step is history, not
    /// a sign it runs again, and only a task's end may settle a node anew.
    fn advance(&mut self, state: GraphNodeState) {
        if !self.is_settled() {
            self.state = state;
        }
    }

    /// Whether the agent is stopped until a human answers it.
    pub fn waits_for_human(&self) -> bool {
        !self.is_settled() && self.control.is_waiting()
    }

    /// Whether the agent is paused until its sub-agents end.
    pub fn waits_for_sub_agents(&self) -> bool {
        !self.is_settled() && self.lifecycle == Some(LifecycleState::Waiting)
    }

    /// Its state for a card: `needs you`, `waiting for sub-agents`, else
    /// what it is doing.
    pub fn state_text(&self) -> &'static str {
        if self.waits_for_human() {
            "needs you"
        } else if self.waits_for_sub_agents() {
            "waiting for sub-agents"
        } else {
            self.state.label()
        }
    }

    /// The oldest tool call waiting for a decision; none once the node has
    /// settled, since nothing is left to run it.
    pub fn pending_approval(&self) -> Option<&str> {
        if self.is_settled() {
            return None;
        }
        self.timeline
            .iter()
            .find_map(|entry| match entry {
                TimelineEntry::Approval {
                    call_id,
                    state: ApprovalState::Pending,
                    ..
                } => Some(call_id.as_str()),
                _ => None,
            })
            .or(self.seed_approval.as_deref())
    }

    pub fn steer_actions(&self) -> SteerActions {
        if !self.steerable || self.is_settled() {
            return SteerActions::default();
        }
        match self.control {
            AgentControlMode::Running => SteerActions {
                ask: true,
                interrupt: true,
                take_control: true,
                release: false,
            },
            AgentControlMode::Interrupting | AgentControlMode::Paused => SteerActions {
                ask: true,
                interrupt: false,
                take_control: true,
                release: true,
            },
            AgentControlMode::Controlled | AgentControlMode::Awaiting => SteerActions {
                ask: true,
                interrupt: false,
                take_control: false,
                release: true,
            },
        }
    }

    /// A worker's title: its task's description is not in the graph, so the
    /// first line of its task prompt stands in, then the title a daemon
    /// snapshot gave, then the node label.
    pub fn title(&self) -> String {
        self.timeline
            .iter()
            .find_map(|entry| match entry {
                TimelineEntry::Message {
                    role: AgentMessageRole::Task,
                    text,
                } => text
                    .lines()
                    .next()
                    .map(|line| line.trim_start_matches("task:").trim().to_string()),
                _ => None,
            })
            .filter(|title| !title.is_empty())
            .or_else(|| self.seed_title.clone())
            .unwrap_or_else(|| self.label.clone())
    }

    /// The newest step or the output, for the card body.
    pub fn latest_line(&self) -> Option<&str> {
        self.output
            .as_deref()
            .or_else(|| self.thinking_steps.last().map(String::as_str))
            .or(self.seed_line.as_deref())
    }

    /// Its thinking steps, counted up to [`MAX_NODE_THINKING_STEPS`],
    /// including those before a daemon snapshot.
    pub fn step_count(&self) -> usize {
        (self.seed_steps + self.thinking_steps.len()).min(MAX_NODE_THINKING_STEPS)
    }

    /// Its tool calls, counted up to [`MAX_NODE_TOOL_CALLS`], including
    /// those before a daemon snapshot.
    pub fn tool_count(&self) -> usize {
        (self.seed_tools + self.tool_calls.len()).min(MAX_NODE_TOOL_CALLS)
    }

    /// Whether its pane lacks what it did before this client took the
    /// daemon's snapshot; [`AgentGraph::load_detail`] fills it in.
    pub fn history_partial(&self) -> bool {
        self.partial_history
    }

    /// Appends an entry, dropping the oldest ones to stay within
    /// [`MAX_NODE_TIMELINE`] entries and [`MAX_NODE_TIMELINE_BYTES`] of text.
    /// The newest entry always stays.
    ///
    /// WHY the task prompt stays: it names the worker ([`Self::title`]).
    fn push_timeline(&mut self, entry: TimelineEntry) {
        self.timeline_bytes += entry.text_bytes();
        self.timeline.push(entry);
        while self.timeline.len() > MAX_NODE_TIMELINE
            || self.timeline_bytes > MAX_NODE_TIMELINE_BYTES
        {
            let newest = self.timeline.len() - 1;
            let Some(oldest) = self.timeline[..newest]
                .iter()
                .position(|entry| !entry.is_task_prompt())
            else {
                break;
            };
            let dropped = self.timeline.remove(oldest);
            self.timeline_bytes -= dropped.text_bytes();
        }
    }
}

/// Agent nodes and the sessions the task list names.
#[derive(Clone, Debug, Default)]
pub struct AgentGraph {
    pub nodes: Vec<GraphNode>,
    /// The chat sessions the task list or a turn names: those with tasks
    /// oldest first, then those known only from their turns, as first seen.
    pub sessions: Vec<SessionRoot>,
    /// Each listed task's session, by bare task id.
    task_sessions: HashMap<String, String>,
    /// The sessions the task list names, before turns are merged in.
    task_roots: Vec<SessionRoot>,
    /// Each session's turns, by session, in the order first seen.
    turns: Vec<(String, SessionTurns)>,
}

/// Event task ids are displayed with a `task-` prefix; both forms compare.
fn same_task(a: &str, b: &str) -> bool {
    a.trim_start_matches("task-") == b.trim_start_matches("task-")
}

/// The agent an event is about, for the events that update one node.
fn event_agent(event: &Event) -> Option<AgentId> {
    match event {
        Event::AgentNodeSpawned { id, .. }
        | Event::AgentNodeThinking { id, .. }
        | Event::AgentNodeToolCall { id, .. }
        | Event::AgentNodeOutput { id, .. }
        | Event::AgentNodeMessage { id, .. }
        | Event::AgentNodeControl { id, .. }
        | Event::AgentNodeApproval { id, .. }
        | Event::AgentLifecycleChanged { id, .. } => Some(*id),
        Event::LLMCallCompleted { agent_id, .. } | Event::AIThinkCompleted { agent_id, .. } => {
            Some(*agent_id)
        }
        _ => None,
    }
}

impl AgentGraph {
    pub fn new() -> Self {
        Self::default()
    }

    /// [`Self::apply`] for an event delivered at `cursor`, except to a node
    /// that already holds it: one loaded with [`Self::load_detail`] reflects
    /// every event before the detail's cursor.
    pub fn apply_at(&mut self, event: &Event, cursor: u64) -> Option<String> {
        if let Some(agent_id) = event_agent(event)
            && self
                .node(&agent_id.to_string())
                .is_some_and(|node| node.fresh_from > cursor)
        {
            return None;
        }
        match event {
            Event::TaskCompleted(task_id, result) => {
                self.settle_task_at(*task_id, result.is_err(), cursor);
                None
            }
            Event::TaskFailed(task_id, _) => {
                self.settle_task_at(*task_id, true, cursor);
                None
            }
            _ => self.apply(event),
        }
    }

    /// Applies one daemon event: the `AgentNode*` events, and a task's end,
    /// which settles the task's nodes. Returns the id of a node dropped to
    /// stay within bounds, as [`Self::add_node`] does.
    pub fn apply(&mut self, event: &Event) -> Option<String> {
        match event {
            Event::AgentNodeSpawned {
                id,
                parent_id,
                label,
                task_id,
            } => return self.add_node(*id, *parent_id, label, &task_id.to_string()),
            Event::AgentNodeThinking { id, step, .. } => self.add_thinking_step(*id, step),
            Event::AgentNodeToolCall {
                id,
                tool,
                args,
                result,
                ..
            } => self.add_tool_call(*id, tool, args, result),
            Event::AgentNodeOutput { id, summary, .. } => self.set_output(*id, summary),
            Event::AgentNodeMessage {
                id, role, content, ..
            } => self.add_message(*id, *role, content),
            Event::AgentNodeControl { id, mode, .. } => self.set_control(*id, *mode),
            Event::AgentLifecycleChanged { id, to, .. } => {
                if let Some(node) = self.node_mut(*id) {
                    node.lifecycle = Some(*to);
                }
            }
            Event::AgentNodeApproval {
                id,
                call_id,
                tool,
                args,
                state,
                ..
            } => self.set_approval(*id, call_id, tool, args, *state),
            Event::LLMCallCompleted {
                agent_id,
                telemetry,
                ..
            } => self.add_model_call(*agent_id, &telemetry.usage),
            Event::AIThinkCompleted {
                agent_id,
                token_usage,
                latency_ms,
                model,
                ..
            } => self.finish_run(*agent_id, *token_usage, *latency_ms, model),
            Event::TaskCompleted(task_id, result) => self.settle_task(*task_id, result.is_err()),
            Event::TaskFailed(task_id, _) => self.settle_task(*task_id, true),
            Event::ChatTurnStarted { session, turn_id } => {
                let turns = self.session_turns(session);
                turns.running = Some(turn_id.clone());
                turns.awaiting = None;
                self.merge_sessions();
            }
            Event::ChatTurnAwaiting {
                session,
                turn_id,
                tool,
            } => {
                let turns = self.session_turns(session);
                // WHY: a wait of an older turn must not mark a newer one; a
                // replay that starts mid-turn has no running turn yet.
                if turns
                    .running
                    .as_deref()
                    .is_none_or(|running| running == turn_id)
                {
                    turns.awaiting = tool.clone();
                    self.merge_sessions();
                }
            }
            Event::ChatTurnEnded {
                session,
                turn_id,
                outcome,
            } => {
                let turns = self.session_turns(session);
                // WHY: an end for an older turn must not clear a newer one;
                // a replay that starts after a turn began still records how
                // it ended.
                if turns.running.as_deref() == Some(turn_id.as_str()) {
                    turns.running = None;
                }
                turns.awaiting = None;
                turns.last = Some(*outcome);
                self.merge_sessions();
            }
            _ => {}
        }
        None
    }

    /// The turn record of `session`, created on first sight. Only the
    /// newest [`MAX_SESSION_TURNS`] sessions are remembered.
    fn session_turns(&mut self, session: &str) -> &mut SessionTurns {
        let at = match self.turns.iter().position(|(known, _)| known == session) {
            Some(at) => at,
            None => {
                if self.turns.len() == MAX_SESSION_TURNS {
                    self.turns.remove(0);
                }
                self.turns
                    .push((session.to_string(), SessionTurns::default()));
                self.turns.len() - 1
            }
        };
        &mut self.turns[at].1
    }

    /// Rebuilds [`Self::sessions`] from the task list's sessions and the
    /// turns seen: each root gets its turn state, and a session known only
    /// from its turns is listed after those with tasks.
    fn merge_sessions(&mut self) {
        let mut sessions = self.task_roots.clone();
        for (session, turns) in &self.turns {
            let at = match sessions.iter().position(|root| &root.session == session) {
                Some(at) => at,
                None => {
                    sessions.push(SessionRoot {
                        id: session_root_id(session),
                        session: session.clone(),
                        ..SessionRoot::default()
                    });
                    sessions.len() - 1
                }
            };
            sessions[at].turn_running = turns.running.is_some();
            sessions[at].last_turn = turns.last;
            sessions[at].awaiting_approval = turns.awaiting.clone();
        }
        self.sessions = sessions;
    }

    fn node_mut(&mut self, id: AgentId) -> Option<&mut GraphNode> {
        let id = id.to_string();
        self.nodes.iter_mut().find(|node| node.id == id)
    }

    pub fn node(&self, id: &str) -> Option<&GraphNode> {
        self.nodes.iter().find(|node| node.id == id)
    }

    /// Adds an agent; returns the id of the node dropped to stay within
    /// bounds, so a client can let go of what it held for it. The oldest
    /// settled node goes first, so a running agent or one that waits for a
    /// human stays; only a graph of live agents drops the oldest.
    pub fn add_node(
        &mut self,
        id: AgentId,
        parent_id: Option<AgentId>,
        label: &str,
        task_id: &str,
    ) -> Option<String> {
        let id_str = id.to_string();
        if self.nodes.iter().any(|n| n.id == id_str) {
            return None;
        }
        let evicted = if self.nodes.len() == MAX_GRAPH_NODES {
            let index = self
                .nodes
                .iter()
                .position(GraphNode::is_settled)
                .unwrap_or(0);
            Some(self.nodes.remove(index).id)
        } else {
            None
        };
        self.nodes.push(GraphNode {
            id: id_str,
            label: label.to_string(),
            parent_id: parent_id.map(|p| p.to_string()),
            task_id: task_id.to_string(),
            state: GraphNodeState::Thinking,
            lifecycle: None,
            thinking_steps: Vec::new(),
            tool_calls: Vec::new(),
            output: None,
            timeline: Vec::new(),
            steerable: false,
            control: AgentControlMode::Running,
            metrics: AgentMetrics::default(),
            timeline_bytes: 0,
            seed_title: None,
            seed_line: None,
            seed_approval: None,
            seed_steps: 0,
            seed_tools: 0,
            partial_history: false,
            fresh_from: 0,
        });
        evicted
    }

    pub fn add_thinking_step(&mut self, id: AgentId, step: &str) {
        if let Some(node) = self.node_mut(id) {
            node.advance(GraphNodeState::Thinking);
            if node.thinking_steps.len() == MAX_NODE_THINKING_STEPS {
                node.thinking_steps.remove(0);
            }
            node.thinking_steps.push(step.to_string());
            // A turn without reasoning repeats its content as the step.
            let repeat = matches!(
                node.timeline.last(),
                Some(TimelineEntry::Message { role: AgentMessageRole::Assistant, text }) if text == step
            );
            if !repeat {
                node.push_timeline(TimelineEntry::Thinking(step.to_string()));
            }
        }
    }

    pub fn add_tool_call(&mut self, id: AgentId, tool: &str, args: &str, result: &str) {
        if let Some(node) = self.node_mut(id) {
            node.advance(GraphNodeState::ToolCalling);
            if node.tool_calls.len() == MAX_NODE_TOOL_CALLS {
                node.tool_calls.remove(0);
            }
            let entry = ToolCallEntry {
                tool: tool.to_string(),
                args: args.to_string(),
                result: result.to_string(),
            };
            node.tool_calls.push(entry.clone());
            node.push_timeline(TimelineEntry::Tool(entry));
        }
    }

    pub fn set_output(&mut self, id: AgentId, summary: &str) {
        if let Some(node) = self.node_mut(id) {
            node.advance(GraphNodeState::Completed);
            node.output = Some(summary.to_string());
            node.push_timeline(TimelineEntry::Output(summary.to_string()));
        }
    }

    pub fn add_message(&mut self, id: AgentId, role: AgentMessageRole, text: &str) {
        if let Some(node) = self.node_mut(id) {
            if role == AgentMessageRole::Task {
                node.steerable = true;
            }
            node.push_timeline(TimelineEntry::Message {
                role,
                text: text.to_string(),
            });
        }
    }

    pub fn set_control(&mut self, id: AgentId, mode: AgentControlMode) {
        if let Some(node) = self.node_mut(id) {
            node.control = mode;
            node.push_timeline(TimelineEntry::Control(mode));
        }
    }

    pub fn set_approval(
        &mut self,
        id: AgentId,
        call_id: &str,
        tool: &str,
        args: &str,
        state: ApprovalState,
    ) {
        let Some(node) = self.node_mut(id) else {
            return;
        };
        if node.seed_approval.as_deref() == Some(call_id) {
            node.seed_approval = None;
        }
        let existing = node.timeline.iter_mut().find_map(|entry| match entry {
            TimelineEntry::Approval {
                call_id: known,
                state,
                ..
            } if known == call_id => Some(state),
            _ => None,
        });
        match existing {
            Some(known) => *known = state,
            None => node.push_timeline(TimelineEntry::Approval {
                call_id: call_id.to_string(),
                tool: tool.to_string(),
                args: args.to_string(),
                state,
            }),
        }
    }

    pub fn add_model_call(&mut self, id: AgentId, usage: &LlmUsage) {
        if let Some(node) = self.node_mut(id) {
            let metrics = &mut node.metrics;
            metrics.model_calls = metrics.model_calls.saturating_add(1);
            metrics.tokens = metrics.tokens.saturating_add(usage.legacy_total());
            metrics.estimated |= usage.status == LlmUsageStatus::Estimated;
        }
    }

    /// A finished run's model, wall time, and token total. WHY set, not
    /// added: the total covers the calls already added, and older daemons
    /// report each run twice.
    pub fn finish_run(&mut self, id: AgentId, tokens: u64, latency_ms: u64, model: &str) {
        if let Some(node) = self.node_mut(id) {
            let metrics = &mut node.metrics;
            metrics.tokens = metrics.tokens.max(tokens);
            metrics.run_ms = Some(latency_ms);
            metrics.model = Some(model.to_string()).filter(|model| !model.is_empty());
        }
    }

    /// A task's end settles its nodes: a coordinator never gets an output
    /// event, and a worker's output does not say whether its task failed.
    pub fn settle_task(&mut self, task_id: TaskId, failed: bool) {
        self.settle_task_at(task_id, failed, 0);
    }

    /// [`Self::settle_task`] for an end delivered at `cursor`, leaving the
    /// nodes that already hold it.
    fn settle_task_at(&mut self, task_id: TaskId, failed: bool, cursor: u64) {
        let task_id = task_id.to_string();
        for node in &mut self.nodes {
            if !same_task(&node.task_id, &task_id)
                || node.state == GraphNodeState::Failed
                || node.fresh_from > cursor
            {
                continue;
            }
            node.state = if failed {
                GraphNodeState::Failed
            } else {
                GraphNodeState::Completed
            };
            node.push_timeline(TimelineEntry::Settled { failed });
        }
    }

    /// Learns each task's session from the task list, and the sessions
    /// themselves: titled by their first delegated task, oldest first.
    pub fn set_tasks(&mut self, tasks: &[TaskSummary]) {
        self.task_sessions.clear();
        let mut sessions: Vec<SessionRoot> = Vec::new();
        for task in tasks {
            let Some(session) = task
                .session
                .as_deref()
                .filter(|session| !session.is_empty())
            else {
                continue;
            };
            self.task_sessions.insert(
                task.id.trim_start_matches("task-").to_string(),
                session.to_string(),
            );
            let at = match sessions.iter().position(|root| root.session == session) {
                Some(at) => at,
                None => {
                    sessions.push(SessionRoot {
                        id: session_root_id(session),
                        session: session.to_string(),
                        ..SessionRoot::default()
                    });
                    sessions.len() - 1
                }
            };
            let root = &mut sessions[at];
            root.tasks += 1;
            if matches!(
                task.state_category(),
                TaskStateCategory::Waiting | TaskStateCategory::Active
            ) {
                root.open_tasks += 1;
            }
            let delegated = task.parent_id.is_none();
            if delegated
                && root
                    .first_created_at
                    .as_ref()
                    .is_none_or(|first| task.created_at < *first)
            {
                root.first_created_at = Some(task.created_at.clone());
                root.title = task.description.clone();
            }
        }
        sessions.sort_by(|a, b| a.first_created_at.cmp(&b.first_created_at));
        self.task_roots = sessions;
        self.merge_sessions();
    }

    fn session_of(&self, task_id: &str) -> Option<&str> {
        self.task_sessions
            .get(task_id.trim_start_matches("task-"))
            .map(String::as_str)
    }

    /// The root card with this id, known from the task list or not yet.
    pub fn root(&self, id: &str) -> Option<SessionRoot> {
        let session = id.strip_prefix(SESSION_ROOT_PREFIX)?;
        Some(
            self.sessions
                .iter()
                .find(|root| root.session == session)
                .cloned()
                .unwrap_or_else(|| SessionRoot {
                    id: id.to_string(),
                    session: session.to_string(),
                    ..SessionRoot::default()
                }),
        )
    }

    /// The ids shown for a view, root cards first. A task view shows its
    /// nodes and their descendants, which a coordinator's children are (each
    /// runs as a task of its own); a session view shows its root and the
    /// agents of its tasks; the overview shows every agent and the root of
    /// each session that has one.
    pub fn visible_ids(&self, scope: GraphScope) -> Vec<String> {
        match scope {
            GraphScope::All => {
                let mut ids: Vec<String> = self
                    .sessions
                    .iter()
                    .filter(|root| {
                        self.nodes.iter().any(|node| {
                            self.session_of(&node.task_id) == Some(root.session.as_str())
                        })
                    })
                    .map(|root| root.id.clone())
                    .collect();
                ids.extend(self.nodes.iter().map(|node| node.id.clone()));
                ids
            }
            GraphScope::Task(task_id) => {
                let task_id = task_id.to_string();
                self.with_descendants(|node| same_task(&node.task_id, &task_id))
            }
            GraphScope::Session(session) => {
                let session = session.to_string();
                let mut ids = vec![session_root_id(&session)];
                ids.extend(self.with_descendants(|node| {
                    self.session_of(&node.task_id) == Some(session.as_str())
                }));
                ids
            }
        }
    }

    /// The nodes that match, and every node they spawned, in spawn order.
    fn with_descendants(&self, matches: impl Fn(&GraphNode) -> bool) -> Vec<String> {
        let mut shown: HashSet<&str> = self
            .nodes
            .iter()
            .filter(|node| matches(node))
            .map(|node| node.id.as_str())
            .collect();
        loop {
            let before = shown.len();
            for node in &self.nodes {
                if node
                    .parent_id
                    .as_deref()
                    .is_some_and(|parent| shown.contains(parent))
                {
                    shown.insert(node.id.as_str());
                }
            }
            if shown.len() == before {
                break;
            }
        }
        self.nodes
            .iter()
            .filter(|node| shown.contains(node.id.as_str()))
            .map(|node| node.id.clone())
            .collect()
    }

    /// The card a card hangs from among those shown: the agent that spawned
    /// it, else its task's session root. Root cards hang from nothing.
    pub fn card_parent(&self, id: &str, shown: &HashSet<&str>) -> Option<String> {
        let node = self.node(id)?;
        if let Some(parent) = node
            .parent_id
            .as_deref()
            .filter(|parent| *parent != id && shown.contains(parent))
        {
            return Some(parent.to_string());
        }
        self.session_of(&node.task_id)
            .map(session_root_id)
            .filter(|root| shown.contains(root.as_str()))
    }

    pub fn has_nodes(&self, scope: GraphScope) -> bool {
        !self.visible_ids(scope).is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worker(graph: &mut AgentGraph, task: &str) -> AgentId {
        let id = AgentId::new();
        graph.add_node(id, None, "implement", task);
        graph.add_message(id, AgentMessageRole::Task, "edit src/lib.rs");
        id
    }

    fn summary(task: TaskId, session: Option<Uuid>, parent: Option<TaskId>) -> TaskSummary {
        TaskSummary {
            id: format!("task-{task}"),
            description: format!("work {task}"),
            kind: "implement".into(),
            state: "Running".into(),
            created_at: "2026-10-24T00:00:00Z".into(),
            session: session.map(|session| session.to_string()),
            parent_id: parent.map(|parent| format!("task-{parent}")),
            ..Default::default()
        }
    }

    #[test]
    fn a_task_view_includes_the_children_its_nodes_spawned() {
        let mut graph = AgentGraph::new();
        let coordinator = AgentId::new();
        let child = AgentId::new();
        let (task_a, task_b) = (TaskId::new(), TaskId::new());
        graph.add_node(coordinator, None, "implement", &task_a.to_string());
        graph.add_node(
            child,
            Some(coordinator),
            "implement",
            &format!("task-{task_b}"),
        );
        graph.add_node(AgentId::new(), None, "other", &TaskId::new().to_string());

        assert_eq!(
            graph.visible_ids(GraphScope::Task(task_a)),
            vec![coordinator.to_string(), child.to_string()]
        );
        assert_eq!(
            graph.visible_ids(GraphScope::Task(task_b)),
            vec![child.to_string()]
        );
        assert_eq!(graph.visible_ids(GraphScope::All).len(), 3);
    }

    #[test]
    fn a_session_view_roots_its_agents_at_the_chat() {
        let mut graph = AgentGraph::new();
        let (session, other) = (Uuid::now_v7(), Uuid::now_v7());
        let (delegated, child, foreign) = (TaskId::new(), TaskId::new(), TaskId::new());
        let coordinator = AgentId::new();
        let worker = AgentId::new();
        let stranger = AgentId::new();
        graph.add_node(coordinator, None, "implement", &delegated.to_string());
        graph.add_node(worker, Some(coordinator), "implement", &child.to_string());
        graph.add_node(stranger, None, "implement", &foreign.to_string());
        graph.set_tasks(&[
            summary(delegated, Some(session), None),
            summary(child, Some(session), Some(delegated)),
            summary(foreign, Some(other), None),
        ]);

        let root = session_root_id(&session.to_string());
        let ids = graph.visible_ids(GraphScope::Session(session));
        assert_eq!(
            ids,
            vec![root.clone(), coordinator.to_string(), worker.to_string()]
        );
        let shown: HashSet<&str> = ids.iter().map(String::as_str).collect();
        assert_eq!(
            graph.card_parent(&coordinator.to_string(), &shown),
            Some(root.clone())
        );
        assert_eq!(
            graph.card_parent(&worker.to_string(), &shown),
            Some(coordinator.to_string())
        );
        assert_eq!(graph.card_parent(&root, &shown), None);
        assert_eq!(
            graph.root(&root).unwrap(),
            SessionRoot {
                id: root.clone(),
                session: session.to_string(),
                title: format!("work {delegated}"),
                tasks: 2,
                open_tasks: 2,
                turn_running: false,
                last_turn: None,
                awaiting_approval: None,
                first_created_at: Some("2026-10-24T00:00:00Z".into()),
            }
        );
    }

    fn started(session: &str, turn: &str) -> Event {
        Event::ChatTurnStarted {
            session: session.into(),
            turn_id: turn.into(),
        }
    }

    fn ended(session: &str, turn: &str, outcome: ChatTurnOutcome) -> Event {
        Event::ChatTurnEnded {
            session: session.into(),
            turn_id: turn.into(),
            outcome,
        }
    }

    fn awaiting(session: &str, turn: &str, tool: Option<&str>) -> Event {
        Event::ChatTurnAwaiting {
            session: session.into(),
            turn_id: turn.into(),
            tool: tool.map(str::to_owned),
        }
    }

    #[test]
    fn a_root_waiting_for_an_approval_says_so_until_it_is_answered_or_ends() {
        let session = Uuid::now_v7().to_string();
        let root = session_root_id(&session);
        let mut graph = AgentGraph::new();
        graph.apply(&started(&session, "t1"));

        graph.apply(&awaiting(&session, "t1", Some("write_file")));
        assert_eq!(root_state(&graph, &session), RootState::AwaitingApproval);
        assert_eq!(
            graph.root(&root).unwrap().awaiting_approval.as_deref(),
            Some("write_file")
        );
        assert!(RootState::AwaitingApproval.is_busy());

        // Open work does not outrank a human being asked.
        let open = summary(TaskId::new(), Some(session.parse().unwrap()), None);
        graph.set_tasks(std::slice::from_ref(&open));
        assert_eq!(root_state(&graph, &session), RootState::AwaitingApproval);

        graph.apply(&awaiting(&session, "t1", None));
        assert_eq!(root_state(&graph, &session), RootState::TurnRunning);

        graph.apply(&awaiting(&session, "t1", Some("bash")));
        graph.apply(&ended(&session, "t1", ChatTurnOutcome::Interrupted));
        assert_eq!(graph.root(&root).unwrap().awaiting_approval, None);

        // A wait of an older turn does not mark a newer one.
        graph.apply(&started(&session, "t2"));
        graph.apply(&awaiting(&session, "t1", Some("bash")));
        assert_eq!(root_state(&graph, &session), RootState::TurnRunning);

        // A snapshot carries the wait to a client that connects during it.
        graph.apply(&awaiting(&session, "t2", Some("write_file")));
        let restored = AgentGraph::from_snapshot(&graph.snapshot(7, true));
        assert_eq!(
            restored.root(&root).unwrap().awaiting_approval.as_deref(),
            Some("write_file")
        );
    }

    fn root_state(graph: &AgentGraph, session: &str) -> RootState {
        graph.root(&session_root_id(session)).unwrap().state()
    }

    #[test]
    fn a_root_follows_its_turns_and_open_work() {
        let session = Uuid::now_v7().to_string();
        let mut graph = AgentGraph::new();
        assert_eq!(root_state(&graph, &session), RootState::Idle);

        graph.apply(&started(&session, "t1"));
        assert_eq!(root_state(&graph, &session), RootState::TurnRunning);

        graph.apply(&ended(&session, "t1", ChatTurnOutcome::Failed));
        assert_eq!(root_state(&graph, &session), RootState::TurnFailed);

        // Open delegated work outranks how the last turn ended.
        let mut open = summary(TaskId::new(), Some(session.parse().unwrap()), None);
        graph.set_tasks(std::slice::from_ref(&open));
        assert_eq!(root_state(&graph, &session), RootState::Working);
        open.state = "Passed".into();
        graph.set_tasks(&[open]);
        assert_eq!(root_state(&graph, &session), RootState::TurnFailed);

        graph.apply(&started(&session, "t2"));
        graph.apply(&ended(&session, "t2", ChatTurnOutcome::Interrupted));
        assert_eq!(root_state(&graph, &session), RootState::Interrupted);
        graph.apply(&started(&session, "t3"));
        graph.apply(&ended(&session, "t3", ChatTurnOutcome::Completed));
        assert_eq!(root_state(&graph, &session), RootState::Idle);
    }

    #[test]
    fn an_old_turns_end_leaves_a_newer_turn_running() {
        let mut graph = AgentGraph::new();
        graph.apply(&started("s", "new"));
        graph.apply(&ended("s", "old", ChatTurnOutcome::Completed));
        assert_eq!(root_state(&graph, "s"), RootState::TurnRunning);
    }

    #[test]
    fn a_session_is_listed_from_its_first_turn() {
        let (tasked, chatting) = (Uuid::now_v7(), Uuid::now_v7().to_string());
        let mut graph = AgentGraph::new();
        graph.apply(&started(&chatting, "turn"));
        graph.set_tasks(&[summary(TaskId::new(), Some(tasked), None)]);

        let listed: Vec<(String, String)> = graph
            .sessions
            .iter()
            .map(|root| (root.session.clone(), root.display_title()))
            .collect();
        assert_eq!(listed[0].0, tasked.to_string());
        assert_eq!(listed[1], (chatting.clone(), "Chat session".to_string()));
        assert!(graph.sessions[1].turn_running);

        // A refreshed task list keeps what the turns said.
        graph.set_tasks(&[]);
        assert_eq!(graph.sessions.len(), 1);
        assert_eq!(root_state(&graph, &chatting), RootState::TurnRunning);
    }

    #[test]
    fn replaying_turns_twice_gives_the_same_roots() {
        let events = [
            started("a", "1"),
            ended("a", "1", ChatTurnOutcome::Failed),
            started("b", "2"),
        ];
        let mut graph = AgentGraph::new();
        for event in events.iter().chain(events.iter()) {
            graph.apply(event);
        }
        let mut once = AgentGraph::new();
        for event in &events {
            once.apply(event);
        }
        assert_eq!(graph.sessions, once.sessions);
    }

    #[test]
    fn remembered_sessions_are_bounded() {
        let mut graph = AgentGraph::new();
        for index in 0..MAX_SESSION_TURNS + 3 {
            graph.apply(&started(&format!("s{index}"), "turn"));
        }
        assert_eq!(graph.sessions.len(), MAX_SESSION_TURNS);
        assert_eq!(graph.sessions[0].session, "s3");
    }

    #[test]
    fn the_overview_groups_agents_under_their_sessions() {
        let mut graph = AgentGraph::new();
        let (session, quiet) = (Uuid::now_v7(), Uuid::now_v7());
        let (owned, idle, loose) = (TaskId::new(), TaskId::new(), TaskId::new());
        let agent = AgentId::new();
        let alone = AgentId::new();
        graph.add_node(agent, None, "implement", &owned.to_string());
        graph.add_node(alone, None, "implement", &loose.to_string());
        let mut finished = summary(idle, Some(quiet), None);
        finished.state = "Passed".into();
        graph.set_tasks(&[summary(owned, Some(session), None), finished]);

        let root = session_root_id(&session.to_string());
        let ids = graph.visible_ids(GraphScope::All);
        assert_eq!(
            ids,
            vec![root.clone(), agent.to_string(), alone.to_string()]
        );
        let shown: HashSet<&str> = ids.iter().map(String::as_str).collect();
        assert_eq!(graph.card_parent(&agent.to_string(), &shown), Some(root));
        assert_eq!(graph.card_parent(&alone.to_string(), &shown), None);
        let quiet_root = graph.root(&session_root_id(&quiet.to_string())).unwrap();
        assert_eq!((quiet_root.tasks, quiet_root.open_tasks), (1, 0));
    }

    #[test]
    fn a_new_session_shows_its_root_alone() {
        let graph = AgentGraph::new();
        let session = Uuid::now_v7();
        let ids = graph.visible_ids(GraphScope::Session(session));
        assert_eq!(ids, vec![session_root_id(&session.to_string())]);
        assert_eq!(graph.root(&ids[0]).unwrap().title, "");
        assert!(graph.root("not-a-root").is_none());
    }

    #[test]
    fn graph_and_per_node_histories_are_bounded() {
        let mut graph = AgentGraph::new();
        for index in 0..MAX_GRAPH_NODES + 5 {
            graph.add_node(AgentId::new(), None, &format!("node-{index}"), "task");
        }
        assert_eq!(graph.nodes.len(), MAX_GRAPH_NODES);
        assert_eq!(graph.nodes.first().unwrap().label, "node-5");

        let node_id: AgentId = graph.nodes[0].id.parse().unwrap();
        for index in 0..MAX_NODE_THINKING_STEPS + 5 {
            graph.add_thinking_step(node_id, &format!("step-{index}"));
            graph.add_tool_call(node_id, "tool", &index.to_string(), "result");
        }
        assert_eq!(graph.nodes[0].thinking_steps.len(), MAX_NODE_THINKING_STEPS);
        assert_eq!(graph.nodes[0].thinking_steps[0], "step-5");
        assert_eq!(graph.nodes[0].tool_calls.len(), MAX_NODE_TOOL_CALLS);
        assert_eq!(graph.nodes[0].tool_calls[0].args, "5");
        for index in 0..MAX_NODE_TIMELINE {
            graph.set_output(node_id, &format!("output-{index}"));
        }
        assert_eq!(graph.nodes[0].timeline.len(), MAX_NODE_TIMELINE);
        assert_eq!(
            graph.nodes[0].timeline[0],
            TimelineEntry::Output("output-0".into())
        );
    }

    #[test]
    fn a_full_graph_drops_the_oldest_settled_node_before_a_live_one() {
        let mut graph = AgentGraph::new();
        let (live, succeeded, broke) = (TaskId::new(), TaskId::new(), TaskId::new());
        let waiting = AgentId::new();
        graph.add_node(waiting, None, "implement", &live.to_string());
        graph.set_control(waiting, AgentControlMode::Awaiting);
        let done = AgentId::new();
        graph.add_node(done, None, "implement", &succeeded.to_string());
        let failed = AgentId::new();
        graph.add_node(failed, None, "implement", &broke.to_string());
        graph.settle_task(succeeded, false);
        graph.settle_task(broke, true);
        while graph.nodes.len() < MAX_GRAPH_NODES {
            graph.add_node(AgentId::new(), None, "implement", &live.to_string());
        }

        let first = graph.add_node(AgentId::new(), None, "implement", &live.to_string());
        let second = graph.add_node(AgentId::new(), None, "implement", &live.to_string());

        assert_eq!(first, Some(done.to_string()));
        assert_eq!(second, Some(failed.to_string()));
        assert_eq!(graph.nodes.len(), MAX_GRAPH_NODES);
        assert_eq!(graph.nodes[0].id, waiting.to_string());

        // Every node is live now: the oldest goes.
        let third = graph.add_node(AgentId::new(), None, "implement", &live.to_string());
        assert_eq!(third, Some(waiting.to_string()));
    }

    #[test]
    fn a_task_end_settles_its_nodes_and_a_failure_sticks() {
        let mut graph = AgentGraph::new();
        let task = TaskId::new();
        let id = AgentId::new();
        graph.add_node(id, None, "implement", &task.to_string());
        graph.set_output(id, "wrote it");

        graph.settle_task(task, true);
        assert_eq!(graph.nodes[0].state, GraphNodeState::Failed);
        graph.settle_task(task, false);
        assert_eq!(graph.nodes[0].state, GraphNodeState::Failed);
        assert_eq!(
            graph.nodes[0].timeline.last(),
            Some(&TimelineEntry::Settled { failed: true })
        );
    }

    #[test]
    fn steps_after_a_task_ends_are_history_and_do_not_reopen_the_node() {
        let mut graph = AgentGraph::new();
        let task = TaskId::new();
        let id = AgentId::new();
        graph.add_node(id, None, "implement", &task.to_string());
        graph.add_message(id, AgentMessageRole::Task, "task: tidy");
        graph.set_control(id, AgentControlMode::Controlled);
        graph.set_approval(id, "call-1", "read_file", "{}", ApprovalState::Pending);
        assert_eq!(graph.nodes[0].pending_approval(), Some("call-1"));

        // A sibling's failure ends the task while this worker is mid-turn.
        graph.settle_task(task, true);
        graph.add_tool_call(id, "read_file", "{}", "error: cancelled");
        graph.add_thinking_step(id, "I read it. Done.");
        graph.set_control(id, AgentControlMode::Awaiting);
        graph.set_output(id, "done");

        let node = &graph.nodes[0];
        assert_eq!(node.state, GraphNodeState::Failed);
        assert!(!node.waits_for_human());
        assert_eq!(node.pending_approval(), None);
        assert_eq!(node.steer_actions(), SteerActions::default());
        // The late steps are still shown.
        assert_eq!(node.tool_calls.len(), 1);
        assert_eq!(node.output.as_deref(), Some("done"));
    }

    #[test]
    fn steering_actions_follow_the_mode_and_need_a_worker() {
        let mut graph = AgentGraph::new();
        let id = worker(&mut graph, "task-a");
        let coordinator = AgentId::new();
        graph.add_node(coordinator, None, "implement", "task-a");

        let node = graph.node(&id.to_string()).unwrap();
        assert!(node.steer_actions().interrupt && node.steer_actions().ask);
        assert_eq!(
            graph
                .node(&coordinator.to_string())
                .unwrap()
                .steer_actions(),
            SteerActions::default()
        );

        graph.set_control(id, AgentControlMode::Awaiting);
        let node = graph.node(&id.to_string()).unwrap();
        assert!(node.waits_for_human());
        assert!(node.steer_actions().release && !node.steer_actions().interrupt);
    }

    #[test]
    fn an_approval_is_updated_in_place() {
        let mut graph = AgentGraph::new();
        let id = worker(&mut graph, "task-a");
        graph.set_approval(id, "c1", "write_file", "{}", ApprovalState::Pending);
        assert_eq!(
            graph.node(&id.to_string()).unwrap().pending_approval(),
            Some("c1")
        );
        graph.set_approval(id, "c1", "write_file", "{}", ApprovalState::Denied);
        let node = graph.node(&id.to_string()).unwrap();
        assert_eq!(node.pending_approval(), None);
        let approvals = node
            .timeline
            .iter()
            .filter(|entry| matches!(entry, TimelineEntry::Approval { .. }))
            .count();
        assert_eq!(approvals, 1);
    }

    #[test]
    fn a_step_that_repeats_the_answer_is_not_shown_twice() {
        let mut graph = AgentGraph::new();
        let id = worker(&mut graph, "task-a");
        graph.add_message(id, AgentMessageRole::Assistant, "done it");
        graph.add_thinking_step(id, "done it");
        let node = graph.node(&id.to_string()).unwrap();
        assert_eq!(node.timeline.len(), 2);
        assert_eq!(node.thinking_steps, vec!["done it"]);
    }

    #[test]
    fn events_build_a_node_and_its_task_end_settles_it() {
        let mut graph = AgentGraph::new();
        let (id, task_id) = (AgentId::new(), TaskId::new());

        let evicted = graph.apply(&Event::AgentNodeSpawned {
            id,
            parent_id: None,
            label: "implement".into(),
            task_id,
        });
        graph.apply(&Event::AgentNodeThinking {
            id,
            task_id,
            step: "read src/lib.rs".into(),
        });
        graph.apply(&Event::TaskStarted(task_id));
        graph.apply(&Event::TaskCompleted(task_id, Ok(())));

        assert_eq!(evicted, None);
        let node = graph.node(&id.to_string()).unwrap();
        assert_eq!(node.task_id, task_id.to_string());
        assert_eq!(node.thinking_steps, vec!["read src/lib.rs"]);
        assert_eq!(node.state, GraphNodeState::Completed);
    }

    fn model_call(agent_id: AgentId, status: LlmUsageStatus, total: u64) -> Event {
        Event::LLMCallCompleted {
            agent_id,
            task_id: TaskId::new(),
            telemetry: koteli_shared::context::LlmCallTelemetry {
                usage: LlmUsage {
                    status,
                    total_tokens: Some(total),
                    ..LlmUsage::default()
                },
                ..Default::default()
            },
        }
    }

    fn run_finished(agent_id: AgentId, tokens: u64, latency_ms: u64) -> Event {
        Event::AIThinkCompleted {
            agent_id,
            task_id: TaskId::new(),
            token_usage: tokens,
            latency_ms,
            model: "gpt-x".into(),
        }
    }

    #[test]
    fn model_calls_add_up_and_a_run_reported_twice_counts_once() {
        let mut graph = AgentGraph::new();
        let id = worker(&mut graph, "t1");

        graph.apply(&model_call(id, LlmUsageStatus::Exact, 1_000));
        let node = graph.node(&id.to_string()).unwrap();
        assert_eq!(node.metrics.summary().as_deref(), Some("1k tok"));

        graph.apply(&model_call(id, LlmUsageStatus::Exact, 250));
        // An older daemon reports the finished run twice.
        graph.apply(&run_finished(id, 1_250, 4_120));
        graph.apply(&run_finished(id, 1_250, 4_120));

        let metrics = &graph.node(&id.to_string()).unwrap().metrics;
        assert_eq!(metrics.model_calls, 2);
        assert_eq!(metrics.tokens, 1_250);
        assert_eq!(metrics.summary().as_deref(), Some("1.2k tok · 4.1s"));
        assert_eq!(
            metrics.detail().as_deref(),
            Some("2 model calls · 1.2k tokens · gpt-x · 4.1s")
        );
    }

    #[test]
    fn estimated_usage_is_marked_and_a_run_total_fills_in_missing_calls() {
        let mut graph = AgentGraph::new();
        let (estimated, unreported) = (worker(&mut graph, "t1"), worker(&mut graph, "t2"));

        graph.apply(&model_call(estimated, LlmUsageStatus::Estimated, 830));
        graph.apply(&run_finished(unreported, 2_400, 850));

        let metrics = |id: AgentId| graph.node(&id.to_string()).unwrap().metrics.clone();
        assert_eq!(metrics(estimated).summary().as_deref(), Some("~830 tok"));
        assert_eq!(
            metrics(estimated).detail().as_deref(),
            Some("1 model call · ~830 tokens")
        );
        assert_eq!(
            metrics(unreported).summary().as_deref(),
            Some("2.4k tok · 850ms")
        );
    }

    #[test]
    fn an_agent_without_model_calls_has_no_metrics_line() {
        let mut graph = AgentGraph::new();
        let coordinator = worker(&mut graph, "t1");

        graph.apply(&run_finished(coordinator, 0, 3_000));
        // Calls of an agent the graph does not hold are dropped.
        graph.apply(&model_call(AgentId::new(), LlmUsageStatus::Exact, 40));

        let metrics = &graph.node(&coordinator.to_string()).unwrap().metrics;
        assert_eq!(metrics.summary(), None);
        assert_eq!(metrics.detail(), None);
        assert_eq!(graph.nodes.len(), 1);
    }

    #[test]
    fn token_counts_and_run_times_stay_short() {
        let tokens: Vec<String> = [0, 830, 1_000, 1_250, 9_990, 45_600, 1_250_000, 12_000_000]
            .into_iter()
            .map(format_tokens)
            .collect();
        assert_eq!(
            tokens,
            ["0", "830", "1k", "1.2k", "9.9k", "45k", "1.2M", "12M"]
        );
        let times: Vec<String> = [850, 4_120, 59_999, 125_000]
            .into_iter()
            .map(format_duration_ms)
            .collect();
        assert_eq!(times, ["850ms", "4.1s", "59.9s", "2m 05s"]);
    }

    #[test]
    fn a_timeline_keeps_its_text_within_the_byte_budget_and_its_task_prompt() {
        let mut graph = AgentGraph::new();
        let id = worker(&mut graph, "task-1");
        let result = "x".repeat(16 * 1024);
        for _ in 0..40 {
            graph.add_tool_call(id, "read_file", "{}", &result);
        }
        let node = &graph.nodes[0];
        let bytes: usize = node.timeline.iter().map(TimelineEntry::text_bytes).sum();
        assert!(bytes <= MAX_NODE_TIMELINE_BYTES, "{bytes}");
        assert_eq!(node.timeline_bytes, bytes);
        assert!(node.timeline.len() < 40);
        assert!(node.timeline[0].is_task_prompt(), "{:?}", node.timeline[0]);
        assert_eq!(node.title(), "edit src/lib.rs");
    }

    #[test]
    fn an_entry_larger_than_the_budget_still_stays_as_the_newest() {
        let mut graph = AgentGraph::new();
        let id = worker(&mut graph, "task-1");
        graph.set_output(id, &"y".repeat(MAX_NODE_TIMELINE_BYTES + 1));
        let node = &graph.nodes[0];
        assert!(matches!(
            node.timeline.last(),
            Some(TimelineEntry::Output(_))
        ));
        assert_eq!(node.timeline.len(), 2, "the task prompt stays beside it");
    }
}
