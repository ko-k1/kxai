//! Pure GUI state and its reducer.
//!
//! WHY: every daemon interaction is an [`Effect`] the app executes, so the
//! whole interaction model — threads, agent turns, approvals, tasks — is
//! testable without GPUI, a runtime, or a daemon.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;

use koteli_graph::{AgentGraph, GraphScope};
use koteli_protocol::{
    AgentProfileEntry, ChatAgentEvent, ChatAgentStartParams, ChatConfirmationAction,
    ChatFailedTurn, ChatMessage, ChatRole, DaemonEndpoint, EventFrame, GraphNodeDetail,
    GraphSnapshotResult, PromptAnswer, TASK_NOTICE_SOURCE, TaskPlan, TaskSummary, UnattendedMode,
};
use koteli_shared::context::ContextManifest;
use koteli_shared::event::{AgentControlMode, Event};
use koteli_shared::id::{AgentId, TaskId};
use koteli_shared::message::AgentSteer;
use uuid::Uuid;

use crate::graph::{CanvasLayout, CanvasState, Click, Drag, Point, arrange};

pub const EVENT_HISTORY_CAPACITY: usize = 200;
const THINKING_BUFFER_CAPACITY: usize = 800;
/// Longest tool output a transcript keeps per call.
///
/// WHY: tool output (file reads, command logs) can be megabytes; the
/// transcript re-renders every frame, so it keeps a bounded preview.
pub const TOOL_OUTPUT_CAPACITY: usize = 20_000;
/// Progress lines kept under one running tool call.
pub const TOOL_PROGRESS_CAPACITY: usize = 50;
const THREAD_TITLE_CHARS: usize = 48;
const TOOL_SUMMARY_CHARS: usize = 120;

/// Identifier of one conversation thread; also its daemon conversation id.
pub type ThreadId = String;

/// One slash command the composer advertises.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SlashCommandSpec {
    /// The text that runs it, including the leading slash.
    pub name: &'static str,
    /// What it does, shown beside the name.
    pub description: &'static str,
}

/// The commands `/help` lists and the composer suggests.
pub const SLASH_COMMANDS: &[SlashCommandSpec] = &[
    SlashCommandSpec {
        name: "/help",
        description: koteli_protocol::wording::slash::HELP,
    },
    SlashCommandSpec {
        name: "/agent",
        description: koteli_protocol::wording::slash::AGENT,
    },
    SlashCommandSpec {
        name: "/model",
        description: "Choose this session's model (provider/model)",
    },
    SlashCommandSpec {
        name: "/new",
        description: koteli_protocol::wording::slash::NEW,
    },
    SlashCommandSpec {
        name: "/tasks",
        description: koteli_protocol::wording::slash::TASKS,
    },
    SlashCommandSpec {
        name: "/graph",
        description: koteli_protocol::wording::slash::GRAPH,
    },
    SlashCommandSpec {
        name: "/retry",
        description: koteli_protocol::wording::slash::RETRY,
    },
    SlashCommandSpec {
        name: "/stop",
        description: koteli_protocol::wording::slash::STOP,
    },
    SlashCommandSpec {
        name: "/unattended",
        description: koteli_protocol::wording::slash::UNATTENDED,
    },
];

/// How many models `/model` suggests at once.
const MODEL_SUGGESTIONS: usize = 30;

/// What a composer line asks for.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SlashCommand {
    Help,
    Agent(Option<String>),
    /// `/model [provider/model|default]` (I-082 S8c).
    Model(Option<String>),
    New,
    Tasks,
    Graph,
    Retry,
    Stop,
    /// `/unattended [wait|automate]`: the argument, when one was given.
    Unattended(Option<String>),
    Unknown,
}

/// One row of the composer's command suggestions.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommandSuggestion {
    /// The text the row completes to.
    pub input: String,
    /// What the command or profile does.
    pub description: String,
}

/// Whether the composer holds a single-line slash command.
pub fn is_slash_input(input: &str) -> bool {
    !input.contains('\n') && input.trim_start().starts_with('/')
}

/// Parse a single-line `/command`; `None` when the text is a prompt.
pub fn parse_slash_command(input: &str) -> Option<SlashCommand> {
    if !is_slash_input(input) {
        return None;
    }
    let trimmed = input.trim();
    let name = trimmed.split_whitespace().next()?;
    let rest = trimmed[name.len()..].trim();
    let command = match (name, rest.is_empty()) {
        ("/help", true) => SlashCommand::Help,
        ("/agent", _) => SlashCommand::Agent((!rest.is_empty()).then(|| rest.to_string())),
        ("/model" | "/models", _) => {
            SlashCommand::Model((!rest.is_empty()).then(|| rest.to_string()))
        }
        ("/new", true) => SlashCommand::New,
        ("/tasks", true) => SlashCommand::Tasks,
        ("/graph", true) => SlashCommand::Graph,
        ("/retry", true) => SlashCommand::Retry,
        ("/stop", true) => SlashCommand::Stop,
        ("/unattended", _) => {
            SlashCommand::Unattended((!rest.is_empty()).then(|| rest.to_string()))
        }
        _ => SlashCommand::Unknown,
    };
    Some(command)
}

/// The next selection in a wrapping command list.
pub fn step_command_selection(selection: usize, count: usize, forward: bool) -> usize {
    if count == 0 {
        return 0;
    }
    let selection = selection.min(count - 1);
    if forward {
        (selection + 1) % count
    } else {
        (selection + count - 1) % count
    }
}

/// The first row of a list window that keeps `selected` visible.
pub fn centered_window_start(total: usize, selected: usize, visible: usize) -> usize {
    if total <= visible || visible == 0 {
        return 0;
    }
    selected
        .min(total - 1)
        .saturating_sub(visible / 2)
        .min(total - visible)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Nav {
    /// A conversation thread, or the empty draft thread when `None`.
    Chat(Option<ThreadId>),
    TaskList,
    TaskDetail(TaskId),
    /// The agent graph: every session, one task, or one chat session.
    Graph(GraphScope),
}

/// The graph view of a chat session, when its id is one a graph can name.
pub fn session_scope(session: &str) -> Option<GraphScope> {
    Uuid::parse_str(session).ok().map(GraphScope::Session)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ConnectionStatus {
    Disconnected,
    Connecting,
    Connected,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ConnectionTarget {
    DiscoverFrom(PathBuf),
    /// A remote daemon stored with `koteli-cli remote add` (ADR-0016).
    Remote(String),
    Endpoint(DaemonEndpoint),
    EndpointFile(PathBuf),
}

/// Where a thread's current agent turn stands.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TurnPhase {
    Idle,
    /// Requested from the daemon; no session id yet.
    Starting,
    Running {
        session_id: String,
    },
    /// Cancellation requested; waiting for the turn to end.
    Stopping {
        session_id: Option<String>,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ToolState {
    Running,
    Succeeded,
    Failed,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ConfirmState {
    Pending,
    /// The answer is on its way to the daemon.
    Sending(String),
    Answered(String),
    /// The turn stopped waiting before an answer was delivered.
    Expired,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NoticeTone {
    Info,
    Warning,
    Error,
}

/// One rendered step of a thread.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TranscriptItem {
    User {
        text: String,
        /// The client that sent it, when another client did (ADR-0015).
        from: Option<String>,
    },
    Assistant {
        text: String,
    },
    Reasoning {
        text: String,
        /// `None` while the reasoning block is still streaming.
        duration_ms: Option<u64>,
        expanded: bool,
    },
    Tool {
        id: String,
        name: String,
        summary: String,
        state: ToolState,
        output: String,
        progress: Vec<String>,
        expanded: bool,
    },
    Confirm {
        id: String,
        name: String,
        details: String,
        state: ConfirmState,
        /// The answers to offer, in order (ADR-0015 Decision 6).
        answers: Vec<PromptAnswer>,
        /// A text answer is accepted, typed in the composer.
        accepts_text: bool,
    },
    Notice {
        tone: NoticeTone,
        text: String,
    },
}

/// What the sidebar shows next to a thread.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ThreadStatus {
    Idle,
    Running,
    NeedsApproval,
    Failed,
}

/// One conversation with the daemon agent.
#[derive(Clone, Debug)]
pub struct Thread {
    pub id: ThreadId,
    pub title: String,
    pub items: Vec<TranscriptItem>,
    pub turn: TurnPhase,
    /// Daemon agent profile for this thread's next turn; `None` is the
    /// daemon's default.
    pub profile: Option<String>,
    /// `provider/model` answering this thread's turns (`/model`, I-082
    /// S8c); `None` keeps the daemon's choice for the conversation.
    pub model: Option<String>,
    /// Cumulative tokens the latest turn reported.
    pub tokens: u64,
    /// Latest context-window warning, in percent.
    pub context_percent: Option<u8>,
    /// The conversation as the daemon last returned it.
    ///
    /// WHY: daemon turns are stateless; the client carries the exact
    /// transcript (tool calls and results included) into the next turn.
    history: Vec<ChatMessage>,
    failed_turn: Option<ChatFailedTurn>,
    previous_manifest: Option<ContextManifest>,
    /// The daemon keeps this conversation, so a turn sends only its new
    /// message (ADR-0015).
    stored: bool,
    /// Its transcript is here; a conversation listed from the daemon loads
    /// when it is opened.
    pub loaded: bool,
    /// The prompt it waits on, as the daemon's list last said.
    pub awaiting: Option<String>,
    /// The turn running here is another client's, so its opening message
    /// is shown with who sent it.
    following_other: bool,
    /// The conversation's unattended mode as the daemon last said, or as
    /// `/unattended` chose; `None`: the daemon's default.
    pub unattended: Option<UnattendedMode>,
    /// A mode `/unattended` chose, sent with the next turn only.
    unattended_next: Option<UnattendedMode>,
    /// When the daemon last changed it (RFC 3339), as its list said; shown
    /// on the row so rows with one title can be told apart (I-049 G9).
    pub updated_at: Option<String>,
}

impl Thread {
    fn new(id: ThreadId, first_prompt: &str, profile: Option<String>) -> Self {
        Self {
            id,
            title: thread_title(first_prompt),
            items: Vec::new(),
            turn: TurnPhase::Idle,
            profile,
            model: None,
            tokens: 0,
            context_percent: None,
            history: Vec::new(),
            failed_turn: None,
            previous_manifest: None,
            stored: false,
            loaded: true,
            awaiting: None,
            following_other: false,
            unattended: None,
            unattended_next: None,
            updated_at: None,
        }
    }

    /// A conversation the daemon lists, loaded when opened.
    fn listed(summary: &koteli_protocol::SessionSummary) -> Self {
        let title = summary.title.as_deref().unwrap_or("Untitled session");
        Self {
            stored: true,
            loaded: false,
            awaiting: summary.awaiting.clone(),
            unattended: summary.unattended,
            updated_at: Some(summary.updated_at.clone()).filter(|at| !at.is_empty()),
            ..Self::new(summary.session_id.clone(), title, None)
        }
    }

    /// Show a stored conversation: its text, and its tool calls as settled
    /// cards with their results.
    fn load(&mut self, stored: koteli_protocol::SessionMessagesResult) {
        self.items = transcript_items(&stored.messages);
        self.history = stored.messages;
        self.failed_turn = stored
            .failed_turn
            .filter(|_| stored.summary.retry_available);
        self.previous_manifest = None;
        self.stored = true;
        self.loaded = true;
        self.awaiting = stored.summary.awaiting;
        self.learn_unattended(stored.summary.unattended);
        if let Some(title) = stored.summary.title {
            self.title = thread_title(&title);
        }
    }

    pub fn is_busy(&self) -> bool {
        self.turn != TurnPhase::Idle
    }

    /// Take the daemon's mode, unless a choice made here waits to be sent.
    fn learn_unattended(&mut self, stored: Option<UnattendedMode>) {
        if self.unattended_next.is_none() {
            self.unattended = stored;
        }
    }

    /// A failed turn the daemon says is safe to replay.
    pub fn can_retry(&self) -> bool {
        self.turn == TurnPhase::Idle
            && self
                .failed_turn
                .as_ref()
                .is_some_and(|failed| failed.retry_allowed)
    }

    pub fn status(&self) -> ThreadStatus {
        let awaiting = self.items.iter().any(|item| {
            matches!(
                item,
                TranscriptItem::Confirm {
                    state: ConfirmState::Pending | ConfirmState::Sending(_),
                    ..
                }
            )
        });
        if awaiting || self.awaiting.is_some() {
            ThreadStatus::NeedsApproval
        } else if self.is_busy() {
            ThreadStatus::Running
        } else if matches!(
            self.items.last(),
            Some(TranscriptItem::Notice {
                tone: NoticeTone::Error,
                ..
            })
        ) {
            ThreadStatus::Failed
        } else {
            ThreadStatus::Idle
        }
    }

    /// The open prompt a text answer settles, if any.
    pub fn open_text_prompt(&self) -> Option<String> {
        self.items.iter().rev().find_map(|item| match item {
            TranscriptItem::Confirm {
                id,
                state: ConfirmState::Pending,
                accepts_text: true,
                ..
            } => Some(id.clone()),
            _ => None,
        })
    }

    fn session_id(&self) -> Option<&str> {
        match &self.turn {
            TurnPhase::Running { session_id } => Some(session_id),
            TurnPhase::Stopping { session_id } => session_id.as_deref(),
            TurnPhase::Idle | TurnPhase::Starting => None,
        }
    }

    /// WHY `&mut`: a chosen unattended mode is sent once, so a later switch
    /// by another client is not overwritten by this window's older choice.
    fn start_params(
        &mut self,
        messages: Vec<ChatMessage>,
        retry: Option<ChatFailedTurn>,
    ) -> Effect {
        Effect::StartAgentTurn {
            thread_id: self.id.clone(),
            params: Box::new(ChatAgentStartParams {
                skill: None,
                conversation_id: self.id.clone(),
                // WHY: a relative root resolves against the daemon's project
                // root, so the GUI never needs to know the absolute path.
                root: ".".into(),
                history: self.history.clone(),
                messages,
                retry,
                previous_manifest: self.previous_manifest.clone(),
                profile: self.profile.clone(),
                model_profile: None,
                model: self.model.clone(),
                reasoning_effort: None,
                system_prompt: None,
                allow_destructive: false,
                interactive_input: false,
                unattended: self.unattended_next.take(),
            }),
        }
    }

    /// The effect that runs a turn of `messages`: only the new messages for
    /// a conversation the daemon keeps, the whole history otherwise.
    fn turn_effect(&mut self, messages: Vec<ChatMessage>) -> Effect {
        if !self.stored {
            return self.start_params(messages, None);
        }
        Effect::SendToConversation {
            thread_id: self.id.clone(),
            params: Box::new(koteli_protocol::SessionSendParams {
                session_id: self.id.clone(),
                root: ".".into(),
                messages,
                profile: self.profile.clone(),
                model: self.model.clone(),
                unattended: self.unattended_next.take(),
                ..koteli_protocol::SessionSendParams::default()
            }),
        }
    }

    fn push_notice(&mut self, tone: NoticeTone, text: impl Into<String>) {
        self.items.push(TranscriptItem::Notice {
            tone,
            text: text.into(),
        });
    }

    fn apply_agent_event(&mut self, event: ChatAgentEvent) {
        match event {
            ChatAgentEvent::Token { text } => {
                if let Some(TranscriptItem::Assistant { text: current }) = self.items.last_mut() {
                    current.push_str(&text);
                } else {
                    self.items.push(TranscriptItem::Assistant { text });
                }
            }
            ChatAgentEvent::ThoughtDelta { text } => {
                if let Some(TranscriptItem::Reasoning {
                    text: current,
                    duration_ms: None,
                    ..
                }) = self.items.last_mut()
                {
                    current.push_str(&text);
                } else {
                    self.items.push(TranscriptItem::Reasoning {
                        text,
                        duration_ms: None,
                        expanded: false,
                    });
                }
            }
            ChatAgentEvent::ThoughtCompleted { text, duration_ms } => {
                if let Some(TranscriptItem::Reasoning {
                    text: current,
                    duration_ms: duration @ None,
                    ..
                }) = self.items.last_mut()
                {
                    if !text.is_empty() {
                        *current = text;
                    }
                    *duration = Some(duration_ms);
                } else if !text.is_empty() {
                    self.items.push(TranscriptItem::Reasoning {
                        text,
                        duration_ms: Some(duration_ms),
                        expanded: false,
                    });
                }
            }
            ChatAgentEvent::ToolCallMade { id, name, args } => {
                self.items.push(TranscriptItem::Tool {
                    id,
                    summary: tool_summary(&args),
                    name,
                    state: ToolState::Running,
                    output: String::new(),
                    progress: Vec::new(),
                    expanded: false,
                });
            }
            ChatAgentEvent::ToolSuccess { id, output } => {
                if let Some(TranscriptItem::Tool {
                    state, output: out, ..
                }) = self.tool_mut(&id)
                {
                    *state = ToolState::Succeeded;
                    *out = bounded(&output, TOOL_OUTPUT_CAPACITY);
                }
            }
            ChatAgentEvent::ToolError { id, name, error } => {
                if let Some(TranscriptItem::Tool { state, output, .. }) = self.tool_mut(&id) {
                    *state = ToolState::Failed;
                    *output = bounded(&error, TOOL_OUTPUT_CAPACITY);
                } else {
                    self.push_notice(NoticeTone::Error, format!("{name} failed: {error}"));
                }
            }
            // The GUI keeps its existing running cell; the live bash block is
            // a TUI design. The final ToolSuccess still carries the output.
            ChatAgentEvent::ToolOutput { .. } => {}
            ChatAgentEvent::ToolProgress { text, call_id, .. } => {
                // WHY by id first: delegations of one turn may run at once;
                // an older daemon sends no id, so the latest running call
                // takes the line.
                let running = self.items.iter_mut().rev().find(|item| {
                    matches!(
                        item,
                        TranscriptItem::Tool {
                            id,
                            state: ToolState::Running,
                            ..
                        } if call_id.as_ref().is_none_or(|call| call == id)
                    )
                });
                if let Some(TranscriptItem::Tool { progress, .. }) = running {
                    // INVARIANT: bounded; the oldest progress line goes first.
                    if progress.len() == TOOL_PROGRESS_CAPACITY {
                        progress.remove(0);
                    }
                    progress.push(text);
                }
            }
            // An older daemon's prompt: the answers this window always gave.
            ChatAgentEvent::ConfirmRequest { id, name, details } => {
                self.items.push(TranscriptItem::Confirm {
                    id,
                    name,
                    details,
                    state: ConfirmState::Pending,
                    answers: vec![
                        PromptAnswer::AllowOnce,
                        PromptAnswer::AllowSession,
                        PromptAnswer::Deny,
                    ],
                    accepts_text: false,
                });
            }
            ChatAgentEvent::Prompt {
                id,
                title,
                details,
                mut answers,
                accepts_text,
                ..
            } => {
                // An older daemon offers it, though it allows the one call.
                answers.retain(|answer| *answer != PromptAnswer::AllowDir);
                self.items.push(TranscriptItem::Confirm {
                    id,
                    name: title,
                    details,
                    state: ConfirmState::Pending,
                    answers,
                    accepts_text,
                });
            }
            ChatAgentEvent::TokenUsage { tokens } => self.tokens = tokens,
            ChatAgentEvent::LlmCallCompleted(telemetry) => {
                self.previous_manifest = Some(telemetry.manifest);
            }
            ChatAgentEvent::ContextWarning { percent, .. } => {
                self.context_percent = Some(percent);
            }
            ChatAgentEvent::Retry(status) => {
                self.push_notice(
                    NoticeTone::Warning,
                    format!(
                        "Provider call failed ({}); retrying {}/{}",
                        status.message, status.attempt, status.max_attempts
                    ),
                );
            }
            ChatAgentEvent::Transcript {
                messages,
                failed_turn,
            } => {
                self.history = messages;
                self.failed_turn = failed_turn;
            }
            ChatAgentEvent::Done => {}
            // WHY ignored: this window neither sends into a running turn nor
            // asks for the event, so the daemon never sends it one.
            ChatAgentEvent::MessageJoined { .. } => {}
            // WHY only another client's: this window showed its own prompt
            // when it sent it.
            ChatAgentEvent::UserMessage {
                messages,
                by_client,
            } => {
                if self.following_other {
                    let text = messages
                        .iter()
                        .map(|message| message.content.trim())
                        .filter(|text| !text.is_empty())
                        .collect::<Vec<_>>()
                        .join("\n");
                    self.items.push(TranscriptItem::User {
                        text,
                        from: Some(by_client),
                    });
                }
            }
            ChatAgentEvent::PromptResolved {
                id,
                name,
                answer,
                by_client,
            } => {
                // WHY only an open one: this window's own answer already
                // settled its card.
                if let Some(state) = self.confirm_mut(&id)
                    && matches!(state, ConfirmState::Pending | ConfirmState::Sending(_))
                {
                    // WHY the shared sentence: every client words a settled
                    // prompt alike.
                    let decision = answer.as_ref().map(|answer| match answer {
                        ChatConfirmationAction::AllowOnce
                        | ChatConfirmationAction::AllowSession
                        | ChatConfirmationAction::AllowDir => {
                            koteli_protocol::PromptDecision::Allowed
                        }
                        ChatConfirmationAction::AskAgent { .. } => {
                            koteli_protocol::PromptDecision::Answered
                        }
                        ChatConfirmationAction::Deny => koteli_protocol::PromptDecision::Denied,
                    });
                    *state = ConfirmState::Answered(koteli_protocol::prompt_settled_text(
                        &name,
                        decision,
                        by_client.as_deref(),
                    ));
                }
            }
            ChatAgentEvent::Error(failure) => {
                self.push_notice(NoticeTone::Error, failure.error.to_string());
            }
        }
    }

    fn tool_mut(&mut self, tool_id: &str) -> Option<&mut TranscriptItem> {
        self.items
            .iter_mut()
            .rev()
            .find(|item| matches!(item, TranscriptItem::Tool { id, .. } if id == tool_id))
    }

    fn confirm_mut(&mut self, confirm_id: &str) -> Option<&mut ConfirmState> {
        self.items.iter_mut().rev().find_map(|item| match item {
            TranscriptItem::Confirm { id, state, .. } if id == confirm_id => Some(state),
            _ => None,
        })
    }

    /// Settle everything a finished turn can no longer complete.
    fn finish_turn(&mut self, result: Result<(), String>) {
        self.turn = TurnPhase::Idle;
        self.following_other = false;
        for item in &mut self.items {
            match item {
                TranscriptItem::Tool { state, .. } if *state == ToolState::Running => {
                    *state = ToolState::Failed;
                }
                TranscriptItem::Confirm { state, .. }
                    if matches!(state, ConfirmState::Pending | ConfirmState::Sending(_)) =>
                {
                    *state = ConfirmState::Expired;
                }
                TranscriptItem::Reasoning { duration_ms, .. } if duration_ms.is_none() => {
                    *duration_ms = Some(0);
                }
                _ => {}
            }
        }
        if let Err(error) = result {
            let already_reported = matches!(
                self.items.last(),
                Some(TranscriptItem::Notice {
                    tone: NoticeTone::Error,
                    ..
                })
            );
            if !already_reported {
                self.push_notice(NoticeTone::Error, error);
            }
        }
    }
}

/// The model new turns run on, as the daemon or this window says (I-088 S2).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum DaemonModel {
    /// Not reported: not connected yet, or a daemon without a status.
    #[default]
    Unknown,
    /// `provider/model`, or the provider alone when it names no model.
    Named(String),
    /// None is set up: the daemon's line saying how to set one up.
    NotSetUp(String),
}

impl DaemonModel {
    /// What `status` says: its provider and model, or, with no provider
    /// (a daemon with no model set up, I-088 S1), its setup line.
    pub fn from_status(status: &koteli_protocol::DaemonStatusResult) -> Self {
        match (&status.llm_provider, &status.llm_model) {
            (Some(provider), Some(model)) => Self::Named(format!("{provider}/{model}")),
            (Some(provider), None) => Self::Named(provider.clone()),
            (None, _) => status
                .provider_status
                .as_ref()
                .and_then(|provider| provider.last_error_message.clone())
                .filter(|line| !line.is_empty())
                .map_or(Self::Unknown, Self::NotSetUp),
        }
    }
}

#[derive(Debug)]
pub enum Action {
    RequestConnect(ConnectionTarget),
    /// What the daemon's status says about its model, read at connect.
    DaemonModelLoaded(DaemonModel),
    /// The daemon's `default_agent`: a new conversation starts with it unless
    /// `/agent` already chose (I-049 G2).
    DefaultAgentLoaded(Option<String>),
    Connected {
        endpoint: DaemonEndpoint,
        tasks: Vec<TaskSummary>,
        /// The daemon's graph; none from a daemon without the graph API,
        /// whose retained events rebuild it instead.
        graph: Option<Box<GraphSnapshotResult>>,
        /// The profiles `/agent` offers; an older daemon may report none.
        profiles: Result<Vec<AgentProfileEntry>, String>,
    },
    ConnectionFailed {
        reason: String,
        /// Whether a daemon was there and refused, or failed to serve, this
        /// client: starting one is then no advice.
        answered: bool,
    },
    EventStreamClosed(String),
    EventReceived(EventFrame),
    /// An agent's history from the daemon's graph, for its pane.
    AgentHistoryLoaded(Result<Box<GraphNodeDetail>, String>),
    RequestRefresh,
    TasksLoaded(Result<Vec<TaskSummary>, String>),
    RequestCancel(TaskId),
    CancelFinished(Result<(), String>),
    RequestRetry(TaskId),
    RetryFinished(Result<(), String>),
    Navigate(Nav),
    OpenManualDialog,
    CloseManualDialog,
    RequestManualConnect {
        port: String,
        path: String,
    },
    /// Send a prompt on the current thread. `new_thread_id` names the thread
    /// to create when the draft thread is current.
    SendPrompt {
        text: String,
        new_thread_id: ThreadId,
    },
    /// Run a composer slash command.
    RunCommand {
        input: String,
    },
    /// Replay the current thread's failed turn.
    RetryTurn,
    /// Cancel the current thread's turn.
    StopTurn,
    /// Cancel a thread's turn from wherever it shows, such as its graph.
    StopThreadTurn(ThreadId),
    TurnStarted {
        thread_id: ThreadId,
        session_id: String,
    },
    AgentEvent {
        thread_id: ThreadId,
        event: Box<ChatAgentEvent>,
    },
    TurnFinished {
        thread_id: ThreadId,
        result: Result<(), String>,
    },
    AnswerConfirm {
        confirmation_id: String,
        action: ChatConfirmationAction,
    },
    ConfirmFinished {
        thread_id: ThreadId,
        confirmation_id: String,
        result: Result<bool, String>,
    },
    CancelTurnFinished(Result<(), String>),
    /// Expand or collapse one transcript item of the current thread.
    ToggleItem(usize),
    /// The pointer went down on the graph canvas, in canvas coordinates.
    GraphPress(Point),
    /// The pointer moved with its button held.
    GraphDrag(Point),
    GraphRelease,
    /// A wheel or touchpad delta over the graph canvas.
    GraphScroll(Point),
    /// Put every card of the current graph back where the layout places it.
    GraphRelayout,
    CloseGraphPane,
    /// Select the next or previous card and pan it into a canvas of
    /// `viewport` size.
    GraphStep {
        forward: bool,
        viewport: Point,
    },
    /// Open the pane on the selected card and pan the card into what is
    /// left of the canvas, `viewport` in size.
    GraphOpenSelected {
        viewport: Point,
    },
    /// Close the pane, or else drop the selection.
    GraphEscape,
    /// Move the selected card by a pixel offset.
    GraphMoveSelected(Point),
    /// Collapse or expand the selected card.
    GraphToggleCollapse,
    /// Steer the agent whose pane is open.
    Steer(SteerRequest),
    SteerFinished(Result<(), String>),
    /// The daemon's conversations, newest first (ADR-0015).
    ConversationsLoaded(Result<koteli_protocol::SessionListResult, String>),
    /// The daemon's models, for `/model` (I-082 S8c).
    ModelsLoaded(Result<koteli_protocol::ModelListResult, String>),
    /// One stored conversation, read for the thread that opened it.
    ConversationLoaded {
        thread_id: ThreadId,
        result: Result<Box<koteli_protocol::SessionMessagesResult>, String>,
    },
}

/// What the agent pane asks of its worker; the reducer checks it against
/// what the worker accepts now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SteerRequest {
    Ask(String),
    Interrupt,
    TakeControl,
    Release,
    Approve,
    /// Skip the waiting tool call, with an optional reason for the model.
    Deny(Option<String>),
}

/// A mode change sent to a worker, shown in its pane until the worker
/// reports a different mode.
///
/// WHY: a worker acts on steering only between steps, so without it the
/// pane would look as if nothing happened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SentSteer {
    pub node_id: String,
    pub text: &'static str,
    /// The worker's mode when it was sent.
    pub control: AgentControlMode,
}

/// Not `PartialEq`: `ChatAgentStartParams` carries free-form JSON.
#[derive(Clone, Debug)]
pub enum Effect {
    Connect(ConnectionTarget),
    RefreshTasks,
    CancelTask(TaskId),
    RetryTask(TaskId),
    StartAgentTurn {
        thread_id: ThreadId,
        params: Box<ChatAgentStartParams>,
    },
    AnswerConfirm {
        thread_id: ThreadId,
        session_id: String,
        confirmation_id: String,
        action: ChatConfirmationAction,
    },
    CancelTurn {
        conversation_id: ThreadId,
    },
    SteerAgent {
        agent_id: AgentId,
        steer: AgentSteer,
    },
    /// Fill in an agent's pane with what it did before the graph snapshot.
    LoadAgentHistory(AgentId),
    /// List the daemon's conversations.
    LoadConversations,
    /// Read one stored conversation into its thread.
    LoadConversation(ThreadId),
    /// Run a turn on a stored conversation with only its new messages.
    SendToConversation {
        thread_id: ThreadId,
        params: Box<koteli_protocol::SessionSendParams>,
    },
    /// Show a turn another client runs on the thread's conversation.
    FollowTurn {
        thread_id: ThreadId,
        session_id: String,
    },
    /// Follow the conversation's newest turn, which was running when it
    /// was read.
    FollowLatest(ThreadId),
    /// Ask for `model.list` (I-082 S8c).
    LoadModels,
}

/// Where the task list's refresh stands.
///
/// WHY: task events arrive in bursts, and a replay from the start of the
/// daemon's history sends hundreds; at most one refresh runs at a time, and
/// events during it ask for one more.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum TaskRefresh {
    #[default]
    Idle,
    Running,
    /// Running, and the result will already be out of date.
    Stale,
}

pub struct GuiModel {
    pub nav: Nav,
    pub connection: ConnectionStatus,
    pub active_endpoint: Option<DaemonEndpoint>,
    pub connection_error: Option<String>,
    /// The stored remote this window connects to (`--daemon`), shown in the
    /// status and used in its advice; `None` for a discovered daemon.
    pub remote: Option<String>,
    /// Why there is no connection, in the shared wording, shown as the
    /// connection's state rather than as an error (I-049 G10).
    pub disconnect_reason: Option<String>,
    /// Whether a daemon answered the connection that failed.
    pub daemon_answered: bool,
    /// The conversation last open, which `Ctrl+L` returns to from another
    /// view (I-049 G6).
    pub last_chat: Option<ThreadId>,
    pub operation_error: Option<String>,
    pub tasks: Vec<TaskSummary>,
    /// Newest first.
    pub threads: Vec<Thread>,
    /// The daemon's agent profiles, sorted by name.
    pub agent_profiles: Vec<AgentProfileEntry>,
    /// The profile a new thread inherits, or the daemon's default.
    pub draft_profile: Option<String>,
    /// The model `/model` chose before the first message (I-082 S8c).
    pub draft_model: Option<String>,
    /// The daemon's model, or its setup line, as read at connect.
    pub daemon_model: DaemonModel,
    /// Every `provider/model` the daemon's providers serve, in its order.
    pub models: Vec<String>,
    /// The unattended mode a new thread's first turn sets.
    pub draft_unattended: Option<UnattendedMode>,
    /// Output from the last slash command, shown above the composer.
    pub composer_notice: Option<String>,
    events: VecDeque<String>,
    pub show_terminal: bool,
    thinking_buffer: Option<String>,
    think_event_index: Option<usize>,
    pub showing_manual_dialog: bool,
    /// Agents and sessions, rebuilt from the daemon's retained events.
    pub graph: AgentGraph,
    /// Per graph view, by [`canvas_key`].
    canvases: HashMap<String, CanvasState>,
    /// The card whose pane is open.
    pub graph_pane: Option<String>,
    /// The card keys act on, drawn highlighted and on top.
    pub graph_selected: Option<String>,
    pub graph_sent: Option<SentSteer>,
    task_refresh: TaskRefresh,
    /// The daemon keeps conversations (it answered `conversation.list`).
    conversations_supported: bool,
}

impl GuiModel {
    pub fn new(show_terminal: bool) -> Self {
        Self {
            nav: Nav::Chat(None),
            connection: ConnectionStatus::Disconnected,
            active_endpoint: None,
            connection_error: None,
            remote: None,
            disconnect_reason: None,
            daemon_answered: false,
            last_chat: None,
            operation_error: None,
            tasks: Vec::new(),
            threads: Vec::new(),
            agent_profiles: Vec::new(),
            draft_profile: None,
            draft_model: None,
            daemon_model: DaemonModel::Unknown,
            models: Vec::new(),
            draft_unattended: None,
            composer_notice: None,
            events: VecDeque::with_capacity(EVENT_HISTORY_CAPACITY),
            show_terminal,
            thinking_buffer: None,
            think_event_index: None,
            showing_manual_dialog: false,
            graph: AgentGraph::new(),
            canvases: HashMap::new(),
            graph_pane: None,
            graph_selected: None,
            graph_sent: None,
            task_refresh: TaskRefresh::Idle,
            conversations_supported: false,
        }
    }

    pub fn is_connected(&self) -> bool {
        self.connection == ConnectionStatus::Connected
    }

    pub fn is_connecting(&self) -> bool {
        self.connection == ConnectionStatus::Connecting
    }

    /// What the composer says while nothing can be sent; `None` once
    /// connected.
    pub fn disconnected_hint(&self) -> Option<String> {
        if self.is_connected() {
            return None;
        }
        if self.is_connecting() {
            return Some("Connecting to the daemon…".into());
        }
        let state = koteli_protocol::NOT_CONNECTED;
        if self.daemon_answered {
            return Some(format!("{state}: \"Not connected\" on the left says why."));
        }
        // WHY not the shared advice for a local daemon: a daemon serves one
        // project, so where it is started decides which.
        let advice = match self.remote.as_deref() {
            None => "start `kotelid` in your project's folder".to_owned(),
            remote => koteli_protocol::daemon_advice(remote),
        };
        // WHY the click: unlike the TUI, the GUI does not connect again by
        // itself.
        Some(format!(
            "{state}: {advice}, then click \"Not connected\" on the left."
        ))
    }

    pub fn current_task(&self) -> Option<&TaskSummary> {
        match &self.nav {
            Nav::TaskDetail(task_id) => {
                let id = task_id.to_string();
                self.tasks.iter().find(|task| task.id == id)
            }
            Nav::Chat(_) | Nav::TaskList | Nav::Graph(_) => None,
        }
    }

    /// A graph view's canvas, as the user left it.
    pub fn canvas(&self, scope: GraphScope) -> Option<&CanvasState> {
        self.canvases.get(&canvas_key(scope))
    }

    fn canvas_mut(&mut self, scope: GraphScope) -> &mut CanvasState {
        self.canvases.entry(canvas_key(scope)).or_default()
    }

    /// Where a graph view's cards sit.
    pub fn graph_layout(&self, scope: GraphScope) -> CanvasLayout {
        match self.canvas(scope) {
            Some(state) => arrange(&self.graph, scope, state),
            None => arrange(&self.graph, scope, &CanvasState::default()),
        }
    }

    /// The selected card, when the current graph view shows it.
    fn selected_card(&self) -> Option<String> {
        let Nav::Graph(scope) = self.nav else {
            return None;
        };
        let selected = self.graph_selected.as_ref()?;
        self.graph_layout(scope)
            .card(selected)
            .map(|card| card.id.clone())
    }

    /// Open the pane on a card, which also selects it. An agent known only
    /// from the daemon's snapshot has its history loaded.
    fn open_graph_pane(&mut self, id: String) -> Vec<Effect> {
        if self.graph_pane.as_ref() != Some(&id) {
            self.graph_sent = None;
        }
        let partial = self
            .graph
            .node(&id)
            .is_some_and(|node| node.history_partial());
        self.graph_selected = Some(id.clone());
        let load = match id.parse::<AgentId>() {
            Ok(agent_id) if partial => vec![Effect::LoadAgentHistory(agent_id)],
            _ => Vec::new(),
        };
        self.graph_pane = Some(id);
        load
    }

    fn close_graph_pane(&mut self) {
        self.graph_pane = None;
        self.graph_sent = None;
    }

    /// The note for a mode change sent to the open pane's worker, while the
    /// worker still reports the mode it had.
    pub fn sent_steer(&self) -> Option<&'static str> {
        let sent = self.graph_sent.as_ref()?;
        let node = self.graph.node(&sent.node_id)?;
        (self.graph_pane.as_ref() == Some(&sent.node_id)
            && node.control == sent.control
            && !node.is_settled())
        .then_some(sent.text)
    }

    /// Refresh the task list now, or once the running refresh ends.
    fn refresh_tasks(&mut self) -> Vec<Effect> {
        match self.task_refresh {
            TaskRefresh::Idle => {
                self.task_refresh = TaskRefresh::Running;
                vec![Effect::RefreshTasks]
            }
            TaskRefresh::Running | TaskRefresh::Stale => {
                self.task_refresh = TaskRefresh::Stale;
                Vec::new()
            }
        }
    }

    /// Feed the graph; task changes refresh the task list, which names each
    /// task's session.
    fn apply_graph_event(&mut self, event: &Event, cursor: u64) -> Vec<Effect> {
        if let Some(evicted) = self.graph.apply_at(event, cursor) {
            if self.graph_pane.as_deref() == Some(evicted.as_str()) {
                self.close_graph_pane();
            }
            if self.graph_selected.as_deref() == Some(evicted.as_str()) {
                self.graph_selected = None;
            }
            for canvas in self.canvases.values_mut() {
                canvas.moved.remove(&evicted);
                canvas.collapsed.remove(&evicted);
            }
        }
        match event {
            Event::TaskCreated(_)
            | Event::TaskStarted(_)
            | Event::TaskCompleted(_, _)
            | Event::TaskFailed(_, _)
                if self.is_connected() =>
            {
                self.refresh_tasks()
            }
            _ => Vec::new(),
        }
    }

    /// The model the sidebar names: the one `/model` chose for the open
    /// session (or the next), else the daemon's, else the daemon's line
    /// saying how to set one up (I-088 S2).
    pub fn shown_model(&self) -> DaemonModel {
        let chosen = self
            .current_thread()
            .map_or(self.draft_model.clone(), |thread| thread.model.clone());
        chosen.map_or_else(|| self.daemon_model.clone(), DaemonModel::Named)
    }

    pub fn current_thread(&self) -> Option<&Thread> {
        match &self.nav {
            Nav::Chat(Some(id)) => self.thread(id),
            _ => None,
        }
    }

    /// The unattended mode the composer shows for `thread`, or for the
    /// draft when none is open.
    pub fn unattended_label(&self, thread: Option<&Thread>) -> &'static str {
        let mode = match thread {
            Some(thread) => thread.unattended,
            None => self.draft_unattended,
        };
        mode.map_or("daemon default", unattended_name)
    }

    /// The profile the composer should show: a thread's own choice, or the
    /// draft's when no thread is open.
    pub fn active_profile<'a>(&'a self, thread: Option<&'a Thread>) -> &'a str {
        match thread {
            Some(thread) => thread.profile.as_deref().unwrap_or("default"),
            None => self.draft_profile.as_deref().unwrap_or("default"),
        }
    }

    pub fn thread(&self, thread_id: &str) -> Option<&Thread> {
        self.threads.iter().find(|thread| thread.id == thread_id)
    }

    fn thread_mut(&mut self, thread_id: &str) -> Option<&mut Thread> {
        self.threads
            .iter_mut()
            .find(|thread| thread.id == thread_id)
    }

    /// Follow a turn the bus says started on an open thread, when it is not
    /// this window's own (another client sent it, ADR-0015).
    ///
    /// WHY only an idle, loaded thread: this window's own turn is busy from
    /// the moment it is sent, so the announcement of it changes nothing.
    fn follow_started_turn(&mut self, event: &Event) -> Vec<Effect> {
        let Event::ChatTurnStarted { session, turn_id } = event else {
            return Vec::new();
        };
        let Some(thread) = self.thread_mut(session) else {
            return Vec::new();
        };
        if thread.is_busy() || !thread.loaded {
            return Vec::new();
        }
        thread.turn = TurnPhase::Running {
            session_id: turn_id.clone(),
        };
        thread.following_other = true;
        vec![Effect::FollowTurn {
            thread_id: thread.id.clone(),
            session_id: turn_id.clone(),
        }]
    }

    /// Reload the conversation list when a turn starts, waits, or ends on a
    /// conversation this window does not follow (I-049 G1).
    ///
    /// WHY: the list is read on connect; without this a conversation another
    /// client starts never shows, and a row stays marked waiting after its
    /// prompt is answered elsewhere.
    fn list_change_effects(&self, event: &Event) -> Vec<Effect> {
        let session = match event {
            Event::ChatTurnStarted { session, .. }
            | Event::ChatTurnAwaiting { session, .. }
            | Event::ChatTurnEnded { session, .. } => session,
            _ => return Vec::new(),
        };
        let followed = self.thread(session).is_some_and(|thread| thread.loaded);
        if !self.conversations_supported || followed {
            return Vec::new();
        }
        vec![Effect::LoadConversations]
    }

    /// Reload a loaded, idle conversation the daemon added a notice to (a
    /// task it resumed at start ended, ADR-0017), so the notice shows.
    ///
    /// WHY idle only: the daemon announces a notice once no turn runs in the
    /// conversation, and a busy thread's own turn end brings its messages.
    fn notice_effects(&self, event: &Event) -> Vec<Effect> {
        let Event::ConversationNoticeAdded { session } = event else {
            return Vec::new();
        };
        match self.thread(session) {
            Some(thread) if thread.loaded && !thread.is_busy() => {
                vec![Effect::LoadConversation(thread.id.clone())]
            }
            _ => Vec::new(),
        }
    }

    /// Where `Ctrl+L` goes from a view other than a conversation: back to
    /// the last open conversation while it still exists, else a new one
    /// (I-049 G6).
    pub fn composer_target(&self) -> Nav {
        Nav::Chat(
            self.last_chat
                .clone()
                .filter(|id| self.thread(id).is_some()),
        )
    }

    /// The conversation `step` rows from the open one in the sidebar's order
    /// (`Alt+Up` is -1, `Alt+Down` +1), clamped to the list; from no open
    /// conversation, the first (I-049 G7).
    pub fn adjacent_conversation(&self, step: isize) -> Option<ThreadId> {
        let last = self.threads.len().checked_sub(1)?;
        let index = match &self.nav {
            Nav::Chat(Some(id)) => match self.threads.iter().position(|thread| &thread.id == id) {
                Some(index) => index.saturating_add_signed(step).min(last),
                None => 0,
            },
            _ => 0,
        };
        self.threads.get(index).map(|thread| thread.id.clone())
    }

    /// Where `Ctrl+G` goes: the open conversation's graph, or every
    /// conversation's when none is open (I-049 G7).
    pub fn graph_target(&self) -> Nav {
        Nav::Graph(
            self.current_thread()
                .and_then(|thread| session_scope(&thread.id))
                .unwrap_or(GraphScope::All),
        )
    }

    /// The action that answers the open conversation's waiting prompt with its
    /// `index`th answer (`Alt+1` is 0), as its button would (I-049 G7).
    pub fn prompt_answer_action(&self, index: usize) -> Option<Action> {
        self.current_thread()?
            .items
            .iter()
            .rev()
            .find_map(|item| match item {
                TranscriptItem::Confirm {
                    id,
                    state: ConfirmState::Pending,
                    answers,
                    ..
                } => answers.get(index).map(|answer| Action::AnswerConfirm {
                    confirmation_id: id.clone(),
                    action: answer.action(),
                }),
                _ => None,
            })
    }

    fn current_thread_mut(&mut self) -> Option<&mut Thread> {
        match &self.nav {
            Nav::Chat(Some(id)) => {
                let id = id.clone();
                self.thread_mut(&id)
            }
            _ => None,
        }
    }

    pub fn is_thinking(&self) -> bool {
        self.thinking_buffer.is_some()
    }

    pub fn recent_events(&self, limit: usize) -> Vec<String> {
        self.events.iter().rev().take(limit).cloned().collect()
    }

    /// Commands and profile names matching what the composer holds.
    pub fn command_suggestions(&self, input: &str) -> Vec<CommandSuggestion> {
        if !is_slash_input(input) {
            return Vec::new();
        }
        let trimmed = input.trim_start();
        if let Some(rest) = trimmed
            .strip_prefix("/model ")
            .or_else(|| trimmed.strip_prefix("/models "))
        {
            // WHY every word, anywhere: a model is found by part of its
            // name (`groq 70`), as in the TUI's `/models` pane.
            let words: Vec<String> = rest.split_whitespace().map(str::to_lowercase).collect();
            let reset = "default"
                .starts_with(rest.trim())
                .then(|| CommandSuggestion {
                    input: "/model default".into(),
                    description: "Go back to the daemon's model".into(),
                });
            return reset
                .into_iter()
                .chain(
                    self.models
                        .iter()
                        .filter(|id| {
                            let id = id.to_lowercase();
                            words.iter().all(|word| id.contains(word.as_str()))
                        })
                        .take(MODEL_SUGGESTIONS)
                        .map(|id| CommandSuggestion {
                            input: format!("/model {id}"),
                            description: String::new(),
                        }),
                )
                .collect();
        }
        if let Some(rest) = trimmed.strip_prefix("/agent ") {
            let prefix = rest.trim_start();
            if prefix.contains(char::is_whitespace) {
                return Vec::new();
            }
            let auto = koteli_protocol::AUTO_AGENT
                .starts_with(prefix)
                .then(|| CommandSuggestion {
                    input: format!("/agent {}", koteli_protocol::AUTO_AGENT),
                    description: "Answer questions, make changes, delegate large ones".into(),
                });
            return auto
                .into_iter()
                .chain(
                    self.agent_profiles
                        .iter()
                        .filter(|profile| profile.name.starts_with(prefix))
                        .map(|profile| {
                            let description = if profile.description.is_empty() {
                                profile.model.clone()
                            } else {
                                format!("{} · {}", profile.description, profile.model)
                            };
                            CommandSuggestion {
                                input: format!("/agent {}", profile.name),
                                description,
                            }
                        }),
                )
                .collect();
        }
        if trimmed.contains(char::is_whitespace) {
            return Vec::new();
        }
        SLASH_COMMANDS
            .iter()
            .filter(|command| command.name.starts_with(trimmed))
            .map(|command| CommandSuggestion {
                input: command.name.to_string(),
                description: command.description.to_string(),
            })
            .collect()
    }

    /// Project root the connected daemon serves, when it reports one.
    pub fn project_root(&self) -> Option<&str> {
        self.active_endpoint
            .as_ref()
            .and_then(|endpoint| endpoint.project_root.as_deref())
    }

    fn push_event_line(&mut self, line: String) -> usize {
        if self.events.len() == EVENT_HISTORY_CAPACITY {
            self.events.pop_front();
            self.think_event_index = self
                .think_event_index
                .and_then(|index| index.checked_sub(1));
        }
        self.events.push_back(line);
        self.events.len() - 1
    }

    fn apply_event(&mut self, frame: EventFrame) {
        if !self.show_terminal {
            return;
        }
        match &frame.event.event {
            Event::AIThinkStarted { .. } => {
                self.thinking_buffer = Some(String::new());
                let index = self.push_event_line("Agent thinking...".into());
                self.think_event_index = Some(index);
            }
            Event::AIThinkToken { token, .. } => {
                if let Some(buffer) = &mut self.thinking_buffer {
                    let remaining = THINKING_BUFFER_CAPACITY.saturating_sub(buffer.chars().count());
                    buffer.extend(token.chars().take(remaining));
                    let display = truncate(buffer, 600);
                    if let Some(index) = self.think_event_index
                        && index < self.events.len()
                    {
                        self.events[index] = display;
                    }
                }
            }
            Event::AIThinkCompleted { .. } => {
                let reasoning = frame.event.reasoning.as_deref().unwrap_or("");
                let final_text = if !reasoning.is_empty() {
                    truncate(reasoning, 800)
                } else if let Some(buffer) = &self.thinking_buffer {
                    let text = buffer.trim();
                    if text.is_empty() {
                        "Agent finished thinking".into()
                    } else {
                        truncate(text, 800)
                    }
                } else {
                    "Agent finished thinking".into()
                };
                if let Some(index) = self.think_event_index
                    && index < self.events.len()
                {
                    self.events[index] = final_text;
                } else {
                    self.push_event_line(final_text);
                }
                self.thinking_buffer = None;
                self.think_event_index = None;
            }
            _ => {
                let line = frame
                    .event
                    .event
                    .format_readable_with_reasoning(frame.event.reasoning.as_deref());
                if !line.is_empty() && !self.events.contains(&line) {
                    self.push_event_line(line);
                }
            }
        }
    }
}

impl Default for GuiModel {
    fn default() -> Self {
        Self::new(false)
    }
}

pub fn reduce(model: &mut GuiModel, action: Action) -> Vec<Effect> {
    let effects = reduce_action(model, action);
    // WHY after every action: a conversation opens through `Navigate`, a sent
    // prompt, and more; `Ctrl+L` returns to whichever was open last (I-049 G6).
    if let Nav::Chat(Some(id)) = &model.nav {
        model.last_chat = Some(id.clone());
    }
    effects
}

fn reduce_action(model: &mut GuiModel, action: Action) -> Vec<Effect> {
    match action {
        Action::RequestConnect(target) => {
            model.connection = ConnectionStatus::Connecting;
            model.active_endpoint = None;
            model.connection_error = None;
            model.disconnect_reason = None;
            model.daemon_answered = false;
            model.remote = match &target {
                ConnectionTarget::Remote(name) => Some(name.clone()),
                _ => None,
            };
            model.operation_error = None;
            vec![Effect::Connect(target)]
        }
        Action::DaemonModelLoaded(daemon_model) => {
            model.daemon_model = daemon_model;
            Vec::new()
        }
        Action::DefaultAgentLoaded(name) => {
            if model.draft_profile.is_none() {
                model.draft_profile = name;
            }
            Vec::new()
        }
        Action::Connected {
            endpoint,
            tasks,
            graph,
            profiles,
        } => {
            model.connection = ConnectionStatus::Connected;
            model.active_endpoint = Some(endpoint);
            model.connection_error = None;
            model.operation_error = None;
            // WHY a fresh graph: the subscription goes on from the daemon's
            // graph, or replays its retained events from the start, either
            // of which would add every step again. Moved cards stay; agent
            // ids do not change.
            model.graph = graph.map_or_else(AgentGraph::new, |snapshot| {
                AgentGraph::from_snapshot(&snapshot)
            });
            model.graph.set_tasks(&tasks);
            model.task_refresh = TaskRefresh::Idle;
            model.tasks = tasks;
            match profiles {
                Ok(mut profiles) => {
                    profiles.sort_by(|left, right| left.name.cmp(&right.name));
                    model.agent_profiles = profiles;
                }
                Err(error) => {
                    model.agent_profiles.clear();
                    model.operation_error = Some(format!("Could not load agent profiles: {error}"));
                }
            }
            model.showing_manual_dialog = false;
            vec![Effect::LoadConversations, Effect::LoadModels]
        }
        Action::ConversationsLoaded(Ok(listed)) => {
            model.conversations_supported = true;
            // WHY rebuild the order: the list now reloads while the window is
            // open (I-049 G1), so a conversation another client started must
            // land at the top, not after the ones already shown. Threads made
            // here and not stored yet are newest of all; the daemon's follow
            // in its order, newest first; any it no longer lists stay last.
            let mut ordered = Vec::with_capacity(model.threads.len());
            let mut rest = Vec::new();
            for thread in std::mem::take(&mut model.threads) {
                let listed_here = listed
                    .sessions
                    .iter()
                    .any(|summary| summary.session_id == thread.id);
                if !thread.stored && !listed_here {
                    ordered.push(thread);
                } else {
                    rest.push(thread);
                }
            }
            for summary in &listed.sessions {
                let mut thread = match rest
                    .iter()
                    .position(|thread| thread.id == summary.session_id)
                {
                    Some(index) => rest.remove(index),
                    None => Thread::listed(summary),
                };
                thread.stored = true;
                thread.awaiting = summary.awaiting.clone();
                thread.learn_unattended(summary.unattended);
                if !summary.updated_at.is_empty() {
                    thread.updated_at = Some(summary.updated_at.clone());
                }
                ordered.push(thread);
            }
            ordered.extend(rest);
            model.threads = ordered;
            Vec::new()
        }
        // WHY quiet: an older daemon keeps no conversations; threads work as
        // before without them.
        Action::ModelsLoaded(Ok(listed)) => {
            model.models = listed
                .providers
                .iter()
                .flat_map(|provider| {
                    provider
                        .models
                        .iter()
                        .map(move |id| format!("{}/{id}", provider.provider))
                })
                .collect();
            Vec::new()
        }
        // WHY quiet: `/model provider/model` still works by name, and an
        // unreachable daemon is already shown as such.
        Action::ModelsLoaded(Err(_)) => Vec::new(),
        Action::ConversationsLoaded(Err(_)) => {
            model.conversations_supported = false;
            Vec::new()
        }
        Action::ConversationLoaded { thread_id, result } => {
            let Some(thread) = model.thread_mut(&thread_id) else {
                return Vec::new();
            };
            match result {
                Ok(stored) => {
                    let running = stored.summary.last_outcome
                        == Some(koteli_protocol::SessionOutcome::Running);
                    thread.load(*stored);
                    if running && !thread.is_busy() {
                        thread.turn = TurnPhase::Starting;
                        thread.following_other = true;
                        return vec![Effect::FollowLatest(thread_id)];
                    }
                }
                Err(error) => {
                    thread.push_notice(NoticeTone::Error, format!("Could not open it: {error}"));
                }
            }
            Vec::new()
        }
        Action::ConnectionFailed { reason, answered } => {
            model.connection = ConnectionStatus::Disconnected;
            model.task_refresh = TaskRefresh::Idle;
            model.active_endpoint = None;
            // WHY the state, not the error banner: not reaching the daemon is
            // a connection state with advice, worded as in every client.
            model.disconnect_reason = Some(reason);
            model.daemon_answered = answered;
            Vec::new()
        }
        Action::EventStreamClosed(_) => {
            model.connection = ConnectionStatus::Disconnected;
            model.task_refresh = TaskRefresh::Idle;
            model.active_endpoint = None;
            model.disconnect_reason = Some(koteli_protocol::daemon_not_reachable(
                model.remote.as_deref(),
                "the connection was lost",
            ));
            Vec::new()
        }
        Action::AgentHistoryLoaded(Ok(detail)) => {
            model.graph.load_detail(&detail);
            Vec::new()
        }
        Action::AgentHistoryLoaded(Err(error)) => {
            model.operation_error = Some(format!("Could not load the agent's history: {error}"));
            Vec::new()
        }
        Action::EventReceived(frame) => {
            let mut effects = model.apply_graph_event(&frame.event.event, frame.cursor);
            effects.extend(model.follow_started_turn(&frame.event.event));
            effects.extend(model.list_change_effects(&frame.event.event));
            effects.extend(model.notice_effects(&frame.event.event));
            model.apply_event(frame);
            effects
        }
        Action::RequestRefresh => {
            if model.is_connected() {
                model.operation_error = None;
                let mut effects = model.refresh_tasks();
                effects.push(Effect::LoadConversations);
                effects
            } else {
                model.operation_error =
                    Some("Cannot refresh tasks: not connected to the daemon.".into());
                Vec::new()
            }
        }
        Action::TasksLoaded(result) => {
            match result {
                Ok(tasks) => {
                    model.graph.set_tasks(&tasks);
                    model.tasks = tasks;
                    model.operation_error = None;
                }
                Err(error) => model.operation_error = Some(format!("Refresh failed: {error}")),
            }
            let stale = model.task_refresh == TaskRefresh::Stale;
            model.task_refresh = TaskRefresh::Idle;
            if stale && model.is_connected() {
                model.refresh_tasks()
            } else {
                Vec::new()
            }
        }
        Action::RequestCancel(task_id) => {
            if model.is_connected() {
                model.operation_error = None;
                vec![Effect::CancelTask(task_id)]
            } else {
                model.operation_error =
                    Some("Cannot cancel a task: not connected to the daemon.".into());
                Vec::new()
            }
        }
        Action::CancelFinished(result) => {
            match result {
                Ok(()) => {
                    model.nav = Nav::TaskList;
                    return model.refresh_tasks();
                }
                Err(error) => model.operation_error = Some(format!("Cancel failed: {error}")),
            }
            Vec::new()
        }
        Action::RequestRetry(task_id) => {
            if model.is_connected() {
                model.operation_error = None;
                vec![Effect::RetryTask(task_id)]
            } else {
                model.operation_error =
                    Some("Cannot retry a task: not connected to the daemon.".into());
                Vec::new()
            }
        }
        Action::RetryFinished(result) => {
            match result {
                Ok(()) => {
                    model.nav = Nav::TaskList;
                    return model.refresh_tasks();
                }
                Err(error) => model.operation_error = Some(format!("Retry failed: {error}")),
            }
            Vec::new()
        }
        Action::Navigate(nav) => {
            if model.nav != nav {
                model.close_graph_pane();
                model.graph_selected = None;
            }
            model.nav = nav;
            model.operation_error = None;
            // A conversation listed from the daemon loads when opened.
            if let Nav::Chat(Some(id)) = &model.nav
                && model.thread(id).is_some_and(|thread| !thread.loaded)
                && model.is_connected()
            {
                return vec![Effect::LoadConversation(id.clone())];
            }
            Vec::new()
        }
        Action::OpenManualDialog => {
            model.showing_manual_dialog = true;
            model.connection_error = None;
            Vec::new()
        }
        Action::CloseManualDialog => {
            model.showing_manual_dialog = false;
            Vec::new()
        }
        Action::RequestManualConnect { port, path } => {
            let port = port.trim();
            if !port.is_empty() {
                return match port.parse::<u16>() {
                    Ok(0) => {
                        model.connection_error =
                            Some("Invalid daemon port: port 0 is not connectable".into());
                        Vec::new()
                    }
                    Ok(port) => reduce(
                        model,
                        Action::RequestConnect(ConnectionTarget::Endpoint(
                            DaemonEndpoint::loopback(port),
                        )),
                    ),
                    Err(error) => {
                        model.connection_error = Some(format!("Invalid daemon port: {error}"));
                        Vec::new()
                    }
                };
            }
            let path = path.trim();
            if path.is_empty() {
                model.connection_error = Some("Enter a daemon port or endpoint-file path.".into());
                Vec::new()
            } else {
                reduce(
                    model,
                    Action::RequestConnect(ConnectionTarget::EndpointFile(path.into())),
                )
            }
        }
        Action::SendPrompt {
            text,
            new_thread_id,
        } => send_prompt(model, text, new_thread_id),
        Action::RunCommand { input } => run_command(model, &input),
        Action::RetryTurn => {
            if !model.is_connected() {
                model.operation_error = Some("Cannot retry: not connected to the daemon.".into());
                return Vec::new();
            }
            let Some(thread) = model.current_thread_mut() else {
                return Vec::new();
            };
            if !thread.can_retry() {
                return Vec::new();
            }
            let failed = thread.failed_turn.take();
            thread.turn = TurnPhase::Starting;
            thread.push_notice(NoticeTone::Info, "Retrying the failed turn");
            vec![thread.start_params(Vec::new(), failed)]
        }
        Action::StopTurn => match model.current_thread().map(|thread| thread.id.clone()) {
            Some(thread_id) => stop_turn(model, &thread_id),
            None => Vec::new(),
        },
        Action::StopThreadTurn(thread_id) => stop_turn(model, &thread_id),
        Action::TurnStarted {
            thread_id,
            session_id,
        } => {
            if let Some(thread) = model.thread_mut(&thread_id) {
                // WHY: a stop requested before the daemon answered still
                // stands; only a starting turn becomes running.
                match &mut thread.turn {
                    TurnPhase::Starting => thread.turn = TurnPhase::Running { session_id },
                    TurnPhase::Stopping { session_id: known } => *known = Some(session_id),
                    TurnPhase::Idle | TurnPhase::Running { .. } => {}
                }
            }
            Vec::new()
        }
        Action::AgentEvent { thread_id, event } => {
            let supported = model.conversations_supported;
            if let Some(thread) = model.thread_mut(&thread_id) {
                // WHY: a turn's end stores the conversation in a daemon that
                // keeps them, so the next turn sends only what is new.
                if supported && matches!(*event, ChatAgentEvent::Transcript { .. }) {
                    thread.stored = true;
                }
                thread.apply_agent_event(*event);
            }
            Vec::new()
        }
        Action::TurnFinished { thread_id, result } => {
            if let Some(thread) = model.thread_mut(&thread_id) {
                thread.finish_turn(result);
            }
            Vec::new()
        }
        Action::AnswerConfirm {
            confirmation_id,
            action,
        } => {
            let Some(thread) = model.current_thread_mut() else {
                return Vec::new();
            };
            let Some(session_id) = thread.session_id().map(str::to_owned) else {
                return Vec::new();
            };
            let thread_id = thread.id.clone();
            match thread.confirm_mut(&confirmation_id) {
                Some(state) if *state == ConfirmState::Pending => {
                    *state = ConfirmState::Sending(confirmation_label(&action).into());
                }
                _ => return Vec::new(),
            }
            vec![Effect::AnswerConfirm {
                thread_id,
                session_id,
                confirmation_id,
                action,
            }]
        }
        Action::ConfirmFinished {
            thread_id,
            confirmation_id,
            result,
        } => {
            let Some(thread) = model.thread_mut(&thread_id) else {
                return Vec::new();
            };
            let mut error = None;
            if let Some(state) = thread.confirm_mut(&confirmation_id) {
                let label = match state {
                    ConfirmState::Sending(label) => label.clone(),
                    _ => return Vec::new(),
                };
                *state = match result {
                    Ok(true) => ConfirmState::Answered(label),
                    Ok(false) => ConfirmState::Expired,
                    Err(message) => {
                        error = Some(format!("Approval was not delivered: {message}"));
                        ConfirmState::Pending
                    }
                };
            }
            if error.is_some() {
                model.operation_error = error;
            }
            Vec::new()
        }
        Action::CancelTurnFinished(result) => {
            if let Err(error) = result {
                model.operation_error = Some(format!("Stop failed: {error}"));
            }
            Vec::new()
        }
        Action::ToggleItem(index) => {
            if let Some(thread) = model.current_thread_mut()
                && let Some(item) = thread.items.get_mut(index)
            {
                match item {
                    TranscriptItem::Reasoning { expanded, .. }
                    | TranscriptItem::Tool { expanded, .. } => *expanded = !*expanded,
                    _ => {}
                }
            }
            Vec::new()
        }
        Action::GraphPress(at) => {
            if let Nav::Graph(scope) = model.nav {
                let layout = model.graph_layout(scope);
                let selected = model.graph_selected.clone();
                model
                    .canvas_mut(scope)
                    .press(&layout, at, selected.as_deref());
            }
            Vec::new()
        }
        Action::GraphDrag(at) => {
            if let Nav::Graph(scope) = model.nav {
                let canvas = model.canvas_mut(scope);
                if canvas.drag_to(at)
                    && let Some(Drag::Card { id, .. }) = &canvas.drag
                {
                    // A dragged card is selected, which raises it.
                    model.graph_selected = Some(id.clone());
                }
            }
            Vec::new()
        }
        Action::GraphRelease => {
            if let Nav::Graph(scope) = model.nav {
                match model.canvas_mut(scope).release() {
                    Some(Click::Card(id)) => return model.open_graph_pane(id),
                    Some(Click::Toggle(id)) => {
                        model.canvas_mut(scope).toggle_collapsed(&id);
                        model.graph_selected = Some(id);
                    }
                    Some(Click::Empty) => model.graph_selected = None,
                    None => {}
                }
            }
            Vec::new()
        }
        Action::GraphScroll(delta) => {
            if let Nav::Graph(scope) = model.nav {
                model.canvas_mut(scope).scroll(delta);
            }
            Vec::new()
        }
        Action::GraphRelayout => {
            if let Nav::Graph(scope) = model.nav {
                model.canvas_mut(scope).relayout();
            }
            Vec::new()
        }
        Action::CloseGraphPane => {
            model.close_graph_pane();
            Vec::new()
        }
        Action::GraphStep { forward, viewport } => {
            if let Nav::Graph(scope) = model.nav {
                let layout = model.graph_layout(scope);
                let ids: Vec<&str> = layout.cards.iter().map(|card| card.id.as_str()).collect();
                let at = model
                    .graph_selected
                    .as_deref()
                    .and_then(|selected| ids.iter().position(|id| *id == selected));
                // WHY wrap: Tab cycles, as focus does elsewhere.
                let next = match (at, forward) {
                    _ if ids.is_empty() => None,
                    (None, true) => Some(0),
                    (None, false) => Some(ids.len() - 1),
                    (Some(at), true) => Some((at + 1) % ids.len()),
                    (Some(at), false) => Some((at + ids.len() - 1) % ids.len()),
                };
                if let Some(card) = next.map(|next| layout.cards[next].clone()) {
                    model.canvas_mut(scope).reveal(&card, viewport);
                    model.graph_selected = Some(card.id);
                }
            }
            Vec::new()
        }
        Action::GraphOpenSelected { viewport } => {
            if let Nav::Graph(scope) = model.nav
                && let Some(id) = model.selected_card()
            {
                if let Some(card) = model.graph_layout(scope).card(&id).cloned() {
                    model.canvas_mut(scope).reveal(&card, viewport);
                }
                return model.open_graph_pane(id);
            }
            Vec::new()
        }
        Action::GraphEscape => {
            if model.graph_pane.is_some() {
                model.close_graph_pane();
            } else {
                model.graph_selected = None;
            }
            Vec::new()
        }
        Action::GraphMoveSelected(by) => {
            if let Nav::Graph(scope) = model.nav
                && let Some(id) = model.selected_card()
                && let Some(card) = model.graph_layout(scope).card(&id).cloned()
            {
                model.canvas_mut(scope).move_card(&card, by);
            }
            Vec::new()
        }
        Action::GraphToggleCollapse => {
            if let Nav::Graph(scope) = model.nav
                && let Some(id) = model.selected_card()
            {
                model.canvas_mut(scope).toggle_collapsed(&id);
            }
            Vec::new()
        }
        Action::Steer(request) => steer(model, request),
        Action::SteerFinished(result) => {
            if let Err(error) = result {
                model.graph_sent = None;
                model.operation_error = Some(format!("Steering failed: {error}"));
            }
            Vec::new()
        }
    }
}

/// Send a pane's request to its worker when the worker accepts it now.
fn steer(model: &mut GuiModel, request: SteerRequest) -> Vec<Effect> {
    let Some(id) = model.graph_pane.clone() else {
        return Vec::new();
    };
    let Some(node) = model.graph.node(&id).filter(|node| !node.is_settled()) else {
        return Vec::new();
    };
    let actions = node.steer_actions();
    let pending = node.pending_approval().map(str::to_string);
    let control = node.control;
    let steer = match request {
        SteerRequest::Ask(text) if actions.ask && !text.trim().is_empty() => AgentSteer::Ask {
            text: text.trim().to_string(),
        },
        SteerRequest::Interrupt if actions.interrupt => AgentSteer::Interrupt,
        SteerRequest::TakeControl if actions.take_control => AgentSteer::TakeControl,
        SteerRequest::Release if actions.release => AgentSteer::Release,
        SteerRequest::Approve => match pending {
            Some(call_id) => AgentSteer::Approve { call_id },
            None => return Vec::new(),
        },
        SteerRequest::Deny(reason) => match pending {
            Some(call_id) => AgentSteer::Deny {
                call_id,
                reason: reason
                    .map(|reason| reason.trim().to_string())
                    .filter(|reason| !reason.is_empty()),
            },
            None => return Vec::new(),
        },
        _ => return Vec::new(),
    };
    let Ok(agent_id) = id.parse::<AgentId>() else {
        return Vec::new();
    };
    let sent = match steer {
        AgentSteer::Interrupt => Some("Interrupt sent — it stops after its current step."),
        AgentSteer::TakeControl => Some("Taking control — it waits for you from its next step."),
        AgentSteer::Release => Some("Releasing — it goes on alone from its next step."),
        _ => None,
    };
    if let Some(text) = sent {
        model.graph_sent = Some(SentSteer {
            node_id: id,
            text,
            control,
        });
    }
    vec![Effect::SteerAgent { agent_id, steer }]
}

fn stop_turn(model: &mut GuiModel, thread_id: &str) -> Vec<Effect> {
    let Some(thread) = model.thread_mut(thread_id) else {
        return Vec::new();
    };
    let session_id = match &thread.turn {
        TurnPhase::Starting => None,
        TurnPhase::Running { session_id } => Some(session_id.clone()),
        TurnPhase::Idle | TurnPhase::Stopping { .. } => return Vec::new(),
    };
    thread.turn = TurnPhase::Stopping { session_id };
    vec![Effect::CancelTurn {
        conversation_id: thread.id.clone(),
    }]
}

/// One canvas per view, so each keeps its own placement and pan.
fn canvas_key(scope: GraphScope) -> String {
    match scope {
        GraphScope::All => "all".into(),
        GraphScope::Task(task_id) => format!("task.{task_id}"),
        GraphScope::Session(session) => format!("session.{session}"),
    }
}

fn send_prompt(model: &mut GuiModel, text: String, new_thread_id: ThreadId) -> Vec<Effect> {
    let text = text.trim().to_string();
    if text.is_empty() {
        return Vec::new();
    }
    if !model.is_connected() {
        model.operation_error = Some("Cannot send: not connected to the daemon.".into());
        return Vec::new();
    }
    // WHY the composer answers: a worker's question waits for text, and the
    // composer is where text is typed (ADR-0015 Decision 6).
    if let Some(confirmation_id) = model.current_thread().and_then(Thread::open_text_prompt) {
        return reduce(
            model,
            Action::AnswerConfirm {
                confirmation_id,
                action: ChatConfirmationAction::AskAgent { message: text },
            },
        );
    }
    let thread_id = match &model.nav {
        Nav::Chat(Some(id)) if model.thread(id).is_some() => id.clone(),
        _ => {
            let profile = model.draft_profile.clone();
            let mut thread = Thread::new(new_thread_id.clone(), &text, profile);
            thread.model = model.draft_model.clone();
            thread.unattended_next = model.draft_unattended.take();
            thread.unattended = thread.unattended_next;
            model.threads.insert(0, thread);
            model.nav = Nav::Chat(Some(new_thread_id.clone()));
            new_thread_id
        }
    };
    if model.thread(&thread_id).is_some_and(Thread::is_busy) {
        model.operation_error = Some("Wait for the current turn to finish or stop it.".into());
        return Vec::new();
    }
    model.operation_error = None;
    model.composer_notice = None;
    let Some(thread) = model.thread_mut(&thread_id) else {
        return Vec::new();
    };
    thread.items.push(TranscriptItem::User {
        text: text.clone(),
        from: None,
    });
    thread.failed_turn = None;
    thread.turn = TurnPhase::Starting;
    vec![thread.turn_effect(vec![ChatMessage::user(text)])]
}

/// The transcript of stored `messages`: text as it was said, and each tool
/// call as a settled card holding its result.
///
/// WHY settled: the calls ran before this window opened the conversation; a
/// result that starts `error: ` (how the agent records a failure) failed.
fn transcript_items(messages: &[ChatMessage]) -> Vec<TranscriptItem> {
    let mut items = Vec::new();
    for message in messages {
        match message.role {
            // A notice the daemon added about a task it resumed (ADR-0017):
            // not something the user typed.
            ChatRole::User if message.source.as_deref() == Some(TASK_NOTICE_SOURCE) => {
                items.push(TranscriptItem::Notice {
                    tone: NoticeTone::Info,
                    text: message.content.trim().to_owned(),
                });
            }
            ChatRole::User => {
                let text = message.content.trim();
                if !text.is_empty() {
                    items.push(TranscriptItem::User {
                        text: text.to_owned(),
                        from: None,
                    });
                }
            }
            ChatRole::Assistant => {
                let text = message.content.trim();
                if !text.is_empty() {
                    items.push(TranscriptItem::Assistant {
                        text: text.to_owned(),
                    });
                }
                for call in &message.tool_calls {
                    items.push(TranscriptItem::Tool {
                        id: call.id.clone(),
                        name: call.name.clone(),
                        summary: tool_summary(&call.args),
                        state: ToolState::Succeeded,
                        output: String::new(),
                        progress: Vec::new(),
                        expanded: false,
                    });
                }
            }
            ChatRole::Tool => {
                let Some(call_id) = message.tool_call_id.as_deref() else {
                    continue;
                };
                let card = items
                    .iter_mut()
                    .rev()
                    .find(|item| matches!(item, TranscriptItem::Tool { id, .. } if id == call_id));
                if let Some(TranscriptItem::Tool { state, output, .. }) = card {
                    if message.content.starts_with("error: ") {
                        *state = ToolState::Failed;
                    }
                    *output = bounded(&message.content, TOOL_OUTPUT_CAPACITY);
                }
            }
        }
    }
    items
}

fn run_command(model: &mut GuiModel, input: &str) -> Vec<Effect> {
    let Some(command) = parse_slash_command(input) else {
        model.operation_error = Some("Commands start with '/'.".into());
        return Vec::new();
    };
    model.operation_error = None;
    model.composer_notice = None;
    match command {
        SlashCommand::Help => {
            model.composer_notice = Some(command_help());
            Vec::new()
        }
        SlashCommand::Agent(requested) => select_agent(model, requested),
        SlashCommand::Model(requested) => select_model(model, requested),
        SlashCommand::New => reduce(model, Action::Navigate(Nav::Chat(None))),
        SlashCommand::Tasks => reduce(model, Action::Navigate(Nav::TaskList)),
        SlashCommand::Graph => graph_command(model),
        SlashCommand::Retry => retry_command(model),
        SlashCommand::Stop => stop_command(model),
        SlashCommand::Unattended(requested) => unattended_command(model, requested.as_deref()),
        SlashCommand::Unknown => {
            model.composer_notice = None;
            model.operation_error = Some(format!(
                "Unknown command: {}. Type /help for the list.",
                input.trim()
            ));
            Vec::new()
        }
    }
}

fn select_agent(model: &mut GuiModel, requested: Option<String>) -> Vec<Effect> {
    let Some(name) = requested else {
        model.operation_error = None;
        model.composer_notice = Some(agent_roster_notice(model));
        return Vec::new();
    };
    let name = name.trim();
    if name.is_empty() {
        model.operation_error = Some("Usage: /agent <name>".into());
        return Vec::new();
    }
    if model.current_thread().is_some_and(Thread::is_busy) {
        model.operation_error = Some("Wait for the current turn to finish or stop it.".into());
        return Vec::new();
    }
    // WHY roster first: a declared profile named `default` is still a profile;
    // the reset keyword only applies when no such profile exists.
    let reset = name == "default"
        && !model
            .agent_profiles
            .iter()
            .any(|profile| profile.name == name);
    // WHY `auto` without a profile: it names auto mode, which the daemon
    // runs with no role profile, so the roster never lists it.
    if !reset
        && name != koteli_protocol::AUTO_AGENT
        && !model.agent_profiles.is_empty()
        && !model
            .agent_profiles
            .iter()
            .any(|profile| profile.name == name)
    {
        model.operation_error = Some(format!(
            "Unknown agent profile: {name}. Type /agent to list them."
        ));
        return Vec::new();
    }
    model.operation_error = None;
    model.composer_notice = None;
    if reset {
        model.draft_profile = None;
        if let Some(thread) = model.current_thread_mut() {
            thread.profile = None;
            thread.push_notice(
                NoticeTone::Info,
                "Agent reset to the daemon default for this session.",
            );
        } else {
            model.composer_notice =
                Some("Agent reset to the daemon default for the next session.".into());
        }
        return Vec::new();
    }
    let name = name.to_string();
    model.draft_profile = Some(name.clone());
    if let Some(thread) = model.current_thread_mut() {
        thread.profile = Some(name.clone());
        thread.push_notice(
            NoticeTone::Info,
            format!("Agent set to {name} for this session."),
        );
    } else {
        model.composer_notice = Some(format!("Agent set to {name} for the next session."));
    }
    Vec::new()
}

/// `/model`: show the session's model and ask for the list again;
/// `/model provider/model` chooses one, `/model default` goes back to the
/// daemon's (I-082 S8c).
fn select_model(model: &mut GuiModel, requested: Option<String>) -> Vec<Effect> {
    let current = model
        .current_thread()
        .map_or(model.draft_model.clone(), |thread| thread.model.clone())
        .unwrap_or_else(|| "the daemon's".into());
    let Some(name) = requested.map(|name| name.trim().to_owned()) else {
        model.composer_notice = Some(format!(
            "Model: {current}. {} models from your providers; type /model and a name to filter, or /model default.",
            model.models.len()
        ));
        return vec![Effect::LoadModels];
    };
    if model.current_thread().is_some_and(Thread::is_busy) {
        model.operation_error = Some("Wait for the current turn to finish or stop it.".into());
        return Vec::new();
    }
    let chosen = if name == "default" {
        None
    } else if koteli_protocol::split_model_id(&name).is_some() {
        Some(name)
    } else {
        model.operation_error = Some(format!(
            "{name} is not provider/model; type /model to list the models you can use."
        ));
        return Vec::new();
    };
    let said = match &chosen {
        Some(name) => format!("Model set to {name}"),
        None => "Model reset to the daemon's".into(),
    };
    model.draft_model = chosen.clone();
    match model.current_thread_mut() {
        Some(thread) => {
            thread.model = chosen;
            thread.push_notice(NoticeTone::Info, format!("{said} for this session."));
        }
        None => model.composer_notice = Some(format!("{said} for the next session.")),
    }
    Vec::new()
}

fn agent_roster_notice(model: &GuiModel) -> String {
    let current = model.active_profile(model.current_thread());
    if model.agent_profiles.is_empty() {
        return format!(
            "Agent: {current}. The daemon reported no profiles; use /agent <name> to set one or /agent default to reset."
        );
    }
    let names = std::iter::once(koteli_protocol::AUTO_AGENT)
        .chain(
            model
                .agent_profiles
                .iter()
                .map(|profile| profile.name.as_str()),
        )
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "Agent: {current}. Profiles: {names}. Use /agent <name> to switch or /agent default to reset."
    )
}

/// `/unattended [wait|automate]`: show the mode, or choose it from the
/// next turn on (ADR-0015 Decision 4); on the draft, for the new thread.
fn unattended_command(model: &mut GuiModel, requested: Option<&str>) -> Vec<Effect> {
    let mode = match requested.map(str::trim) {
        None => {
            model.composer_notice = Some(format!(
                "Unattended: {}",
                model.unattended_label(model.current_thread())
            ));
            return Vec::new();
        }
        Some("wait") => UnattendedMode::Wait,
        Some("automate") => UnattendedMode::Automate,
        Some(_) => {
            model.operation_error = Some("Usage: /unattended [wait|automate]".into());
            return Vec::new();
        }
    };
    match model.current_thread_mut() {
        Some(thread) => {
            thread.unattended_next = Some(mode);
            thread.unattended = Some(mode);
            thread.push_notice(
                NoticeTone::Info,
                format!(
                    "Unattended set to {} from the next turn.",
                    unattended_name(mode)
                ),
            );
        }
        None => {
            model.draft_unattended = Some(mode);
            model.composer_notice = Some(format!(
                "Unattended set to {} for the next session.",
                unattended_name(mode)
            ));
        }
    }
    Vec::new()
}

fn unattended_name(mode: UnattendedMode) -> &'static str {
    match mode {
        UnattendedMode::Wait => "wait",
        UnattendedMode::Automate => "automate",
    }
}

fn command_help() -> String {
    let mut text = String::from("Slash commands:");
    for command in SLASH_COMMANDS {
        text.push_str(&format!("\n{} — {}", command.name, command.description));
    }
    text
}

fn graph_command(model: &mut GuiModel) -> Vec<Effect> {
    let Some(thread) = model.current_thread() else {
        model.operation_error = Some("Open a session before opening its graph.".into());
        return Vec::new();
    };
    let Some(scope) = session_scope(&thread.id) else {
        model.operation_error = Some("This session has no graph.".into());
        return Vec::new();
    };
    reduce(model, Action::Navigate(Nav::Graph(scope)))
}

fn retry_command(model: &mut GuiModel) -> Vec<Effect> {
    if !model.current_thread().is_some_and(Thread::can_retry) {
        model.operation_error = Some("There is no failed turn to retry.".into());
        return Vec::new();
    }
    reduce(model, Action::RetryTurn)
}

fn stop_command(model: &mut GuiModel) -> Vec<Effect> {
    if !model.current_thread().is_some_and(Thread::is_busy) {
        model.operation_error = Some("No turn is running to stop.".into());
        return Vec::new();
    }
    reduce(model, Action::StopTurn)
}

/// An RFC 3339 time as `MM-DD HH:MM`, for rows that need to stay short; the
/// daemon writes UTC. `None` when `time` is not of that shape.
///
/// WHY by hand: the GUI has no date library, and the daemon's format is fixed.
pub fn short_time(time: &str) -> Option<String> {
    let bytes = time.as_bytes();
    let shaped = bytes.len() >= 16
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && (bytes[10] == b'T' || bytes[10] == b' ')
        && bytes[13] == b':'
        && [0, 1, 2, 3, 5, 6, 8, 9, 11, 12, 14, 15]
            .iter()
            .all(|&index| bytes[index].is_ascii_digit());
    shaped.then(|| format!("{} {}", &time[5..10], &time[11..16]))
}

/// The label an answered confirmation shows.
/// A user message's bubble text: who sent it first, when another client
/// did (ADR-0015).
pub fn user_bubble_text(text: &str, from: Option<&str>) -> String {
    match from {
        Some(client) => format!("{client} · {text}"),
        None => text.to_owned(),
    }
}

/// A prompt answer's button text.
pub fn answer_label(answer: PromptAnswer) -> &'static str {
    match answer {
        PromptAnswer::AllowOnce => "Allow once",
        PromptAnswer::AllowSession => "Allow for this session",
        PromptAnswer::AllowDir => "Allow in this directory",
        PromptAnswer::Deny => "Deny",
    }
}

/// What a prompt that accepts text tells the user.
pub const TEXT_ANSWER_HINT: &str = "Or type an answer in the composer and send it.";

pub fn confirmation_label(action: &ChatConfirmationAction) -> &'static str {
    match action {
        ChatConfirmationAction::AllowOnce => "Allowed once",
        ChatConfirmationAction::AllowSession => "Allowed for this session",
        ChatConfirmationAction::AllowDir => "Allowed in this directory",
        ChatConfirmationAction::AskAgent { .. } => "Sent back to the agent",
        ChatConfirmationAction::Deny => "Denied",
    }
}

fn thread_title(prompt: &str) -> String {
    let line = prompt.lines().next().unwrap_or_default().trim();
    if line.chars().count() <= THREAD_TITLE_CHARS {
        line.to_string()
    } else {
        let prefix: String = line.chars().take(THREAD_TITLE_CHARS - 1).collect();
        format!("{prefix}…")
    }
}

/// One-line description of a tool call's arguments.
///
/// WHY: tool arguments are free-form JSON; a path or command says what the
/// call does far better than the raw object.
pub fn tool_summary(args: &serde_json::Value) -> String {
    const KEYS: [&str; 7] = ["command", "path", "file", "pattern", "query", "url", "task"];
    if let Some(object) = args.as_object() {
        for key in KEYS {
            if let Some(value) = object.get(key).and_then(serde_json::Value::as_str) {
                return clip_line(value, TOOL_SUMMARY_CHARS);
            }
        }
        if object.is_empty() {
            return String::new();
        }
    }
    clip_line(&args.to_string(), TOOL_SUMMARY_CHARS)
}

fn clip_line(value: &str, max: usize) -> String {
    let line = value.lines().next().unwrap_or_default();
    let multiline = value.lines().nth(1).is_some();
    if line.chars().count() <= max && !multiline {
        line.to_string()
    } else {
        let prefix: String = line.chars().take(max.saturating_sub(1)).collect();
        format!("{prefix}…")
    }
}

fn bounded(value: &str, max: usize) -> String {
    if value.len() <= max {
        value.to_string()
    } else {
        truncate(value, max)
    }
}

/// A run of assistant text: prose or a fenced code block.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TextBlock {
    Prose(String),
    Code { lang: String, code: String },
}

/// Split assistant markdown into prose and fenced code blocks.
///
/// An unclosed fence runs to the end, so streaming code renders as code
/// before its closing fence arrives.
pub fn split_text_blocks(text: &str) -> Vec<TextBlock> {
    let mut blocks = Vec::new();
    let mut prose = String::new();
    let mut code: Option<(String, String)> = None;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim_start();
        match code.as_mut() {
            Some((lang, body)) => {
                if trimmed.trim_end() == "```" {
                    blocks.push(TextBlock::Code {
                        lang: std::mem::take(lang),
                        code: body.trim_end_matches('\n').to_string(),
                    });
                    code = None;
                } else {
                    body.push_str(line);
                }
            }
            None => {
                if let Some(rest) = trimmed.strip_prefix("```") {
                    let finished = prose.trim_matches('\n');
                    if !finished.trim().is_empty() {
                        blocks.push(TextBlock::Prose(finished.to_string()));
                    }
                    prose.clear();
                    code = Some((rest.trim().to_string(), String::new()));
                } else {
                    prose.push_str(line);
                }
            }
        }
    }
    if let Some((lang, body)) = code {
        blocks.push(TextBlock::Code {
            lang,
            code: body.trim_end_matches('\n').to_string(),
        });
    } else {
        let finished = prose.trim_matches('\n');
        if !finished.trim().is_empty() {
            blocks.push(TextBlock::Prose(finished.to_string()));
        }
    }
    blocks
}

/// The task detail's plan rows, as `koteli-cli task status` shows them: the
/// plan, then the complexity score tier routing picks the model by, then
/// the cheaper profile its spend budget routed it to (`-` for none).
pub fn plan_rows(plan: &TaskPlan) -> Vec<String> {
    let complexity = plan
        .complexity
        .as_ref()
        .map_or_else(|| "-".into(), |complexity| complexity.line());
    let routed = plan
        .routed
        .as_ref()
        .map_or_else(|| "-".into(), |route| route.line());
    vec![
        format!("Plan: {}", plan.line()),
        format!("Complexity: {complexity}"),
        format!("Routed: {routed}"),
    ]
}

pub fn truncate(value: &str, max: usize) -> String {
    let total_chars = value.chars().count();
    if total_chars <= max {
        value.to_string()
    } else {
        let prefix: String = value.chars().take(max).collect();
        let remaining = total_chars - max;
        format!("{prefix}... [{remaining} more chars]")
    }
}

#[cfg(test)]
mod tests {
    /// I-101 N7: a command `koteli-cli chat` or the TUI also has is listed
    /// with the words they list it with.
    #[test]
    fn a_shared_command_is_listed_with_the_shared_words() {
        for command in super::SLASH_COMMANDS {
            if let Some(shared) = koteli_protocol::wording::slash::shared(command.name) {
                assert_eq!(command.description, shared, "{}", command.name);
            }
        }
    }

    use koteli_protocol::{ChatFailure, TaskComplexity, TaskRoute};
    use koteli_shared::error::LLMError;

    use super::*;

    #[test]
    fn plan_rows_show_the_complexity_score_its_tier_and_factors() {
        let mut plan = TaskPlan {
            mode: "single".into(),
            runs_as: "worker".into(),
            steps: vec![vec!["src/lib.rs".into()]],
            reasons: vec!["one writable target".into()],
            unresolved: Vec::new(),
            complexity: Some(TaskComplexity {
                score: "0.08".into(),
                tier: "fast".into(),
                factors: vec!["files 1 (+0.03)".into(), "new work 1 (+0.05)".into()],
            }),
            routed: Some(TaskRoute {
                profile: "fast".into(),
                from: "powerful".into(),
                reason: "$0.25 left".into(),
            }),
            after: Vec::new(),
        };

        assert_eq!(
            plan_rows(&plan),
            [
                "Plan: single (worker), 1 step: [src/lib.rs]; because: one writable target",
                "Complexity: 0.08 fast: files 1 (+0.03), new work 1 (+0.05)",
                "Routed: fast, routed from powerful: $0.25 left",
            ]
        );
        plan.complexity = None;
        plan.routed = None;
        assert_eq!(plan_rows(&plan)[1], "Complexity: -");
        assert_eq!(plan_rows(&plan)[2], "Routed: -");
    }

    fn connected() -> GuiModel {
        GuiModel {
            connection: ConnectionStatus::Connected,
            ..GuiModel::default()
        }
    }

    /// A connected model with one thread whose turn is running.
    fn running_thread() -> GuiModel {
        let mut model = connected();
        reduce(
            &mut model,
            Action::SendPrompt {
                text: "fix the bug".into(),
                new_thread_id: "t1".into(),
            },
        );
        reduce(
            &mut model,
            Action::TurnStarted {
                thread_id: "t1".into(),
                session_id: "s1".into(),
            },
        );
        model
    }

    fn event(model: &mut GuiModel, event: ChatAgentEvent) {
        reduce(
            model,
            Action::AgentEvent {
                thread_id: "t1".into(),
                event: Box::new(event),
            },
        );
    }

    fn thread(model: &GuiModel) -> &Thread {
        model.thread("t1").unwrap()
    }

    fn profile(name: &str) -> AgentProfileEntry {
        AgentProfileEntry {
            name: name.into(),
            description: format!("{name} agent"),
            provider: "mock".into(),
            model: "mock".into(),
            context_window: None,
            tool_permissions: koteli_shared::task::ToolPermissions::default(),
            reasoning: None,
        }
    }

    fn connected_with_profiles(names: &[&str]) -> GuiModel {
        let mut model = connected();
        model.agent_profiles = names.iter().map(|name| profile(name)).collect();
        model
    }

    #[test]
    fn manual_port_connect_preserves_the_requested_endpoint() {
        let mut model = GuiModel::default();

        let effects = reduce(
            &mut model,
            Action::RequestManualConnect {
                port: "43199".into(),
                path: String::new(),
            },
        );

        assert!(matches!(
            effects.as_slice(),
            [Effect::Connect(ConnectionTarget::Endpoint(endpoint))]
                if *endpoint == DaemonEndpoint::loopback(43199)
        ));
        assert_eq!(model.connection, ConnectionStatus::Connecting);
    }

    #[test]
    fn invalid_manual_port_is_visible_without_starting_a_connection() {
        for port in ["not-a-port", "0"] {
            let mut model = GuiModel::default();
            let effects = reduce(
                &mut model,
                Action::RequestManualConnect {
                    port: port.into(),
                    path: String::new(),
                },
            );
            assert!(effects.is_empty());
            assert!(
                model
                    .connection_error
                    .as_deref()
                    .unwrap()
                    .starts_with("Invalid daemon port:")
            );
        }
    }

    /// A lost connection is a state in the shared wording, not an error
    /// banner, and names the remote when there is one (I-049 G10, G11).
    #[test]
    fn a_stream_disconnect_is_model_state() {
        let mut model = connected();

        reduce(
            &mut model,
            Action::EventStreamClosed("event stream closed".into()),
        );
        assert_eq!(model.connection, ConnectionStatus::Disconnected);
        assert_eq!(model.connection_error, None, "no error banner");
        assert_eq!(
            model.disconnect_reason.as_deref(),
            Some("daemon not reachable: the connection was lost; start `kotelid` and retry")
        );

        reduce(
            &mut model,
            Action::RequestConnect(ConnectionTarget::Remote("home".into())),
        );
        assert_eq!(model.remote.as_deref(), Some("home"));
        assert_eq!(model.disconnect_reason, None, "cleared while connecting");
        reduce(
            &mut model,
            Action::EventStreamClosed("event stream closed".into()),
        );
        assert!(
            model
                .disconnect_reason
                .as_deref()
                .is_some_and(|reason| reason.starts_with("remote daemon `home` not reachable")),
            "{:?}",
            model.disconnect_reason
        );
        reduce(
            &mut model,
            Action::ConnectionFailed {
                reason: "remote daemon `home` not reachable: refused; check …".into(),
                answered: false,
            },
        );
        assert_eq!(model.connection_error, None);
        assert!(
            model
                .disconnect_reason
                .as_deref()
                .unwrap()
                .contains("refused")
        );
    }

    /// The composer said only "reconnect to send", not how. The GUI does not
    /// connect again by itself, so it names the click that does.
    #[test]
    fn the_composer_says_what_to_do_without_a_daemon() {
        let mut model = connected();
        assert_eq!(model.disconnected_hint(), None);

        let failed = |answered| Action::ConnectionFailed {
            reason: "why".into(),
            answered,
        };
        for (target, action, expected) in [
            (
                ConnectionTarget::DiscoverFrom("project".into()),
                failed(false),
                "Not connected to the daemon: start `kotelid` in your project's folder, then \
                 click \"Not connected\" on the left.",
            ),
            (
                ConnectionTarget::Remote("home".into()),
                failed(false),
                "Not connected to the daemon: check that remote daemon `home` runs and that its \
                 tunnel, if any, is open, then click \"Not connected\" on the left.",
            ),
            // One runs, and starting another would change nothing.
            (
                ConnectionTarget::DiscoverFrom("project".into()),
                failed(true),
                "Not connected to the daemon: \"Not connected\" on the left says why.",
            ),
            (
                ConnectionTarget::DiscoverFrom("project".into()),
                Action::EventStreamClosed("closed".into()),
                "Not connected to the daemon: start `kotelid` in your project's folder, then \
                 click \"Not connected\" on the left.",
            ),
        ] {
            reduce(&mut model, Action::RequestConnect(target));
            assert_eq!(
                model.disconnected_hint().as_deref(),
                Some("Connecting to the daemon…")
            );
            reduce(&mut model, action);
            assert_eq!(model.disconnected_hint().as_deref(), Some(expected));
        }
    }

    /// A notice the daemon added (ADR-0017) reloads a loaded, idle
    /// conversation; a busy or unknown one waits.
    #[test]
    fn a_task_notice_reloads_an_idle_open_conversation() {
        let mut model = connected();
        model.conversations_supported = true;
        let notice = |session: &str| {
            frame(Event::ConversationNoticeAdded {
                session: session.into(),
            })
        };
        let reloads = |effects: &[Effect]| {
            effects
                .iter()
                .any(|effect| matches!(effect, Effect::LoadConversation(id) if id == "t1"))
        };
        reduce(
            &mut model,
            Action::SendPrompt {
                text: "fix the bug".into(),
                new_thread_id: "t1".into(),
            },
        );

        let busy = reduce(&mut model, notice("t1"));
        assert!(
            !reloads(&busy),
            "a busy thread's turn brings its messages: {busy:?}"
        );
        model.thread_mut("t1").unwrap().turn = TurnPhase::Idle;
        let idle = reduce(&mut model, notice("t1"));
        assert!(reloads(&idle), "{idle:?}");
        assert!(reduce(&mut model, notice("unknown")).is_empty());
    }

    #[test]
    fn a_stored_task_notice_shows_as_a_notice_not_a_prompt() {
        let mut notice =
            ChatMessage::user_instruction("Task t-1 … ended merged.", TASK_NOTICE_SOURCE);
        notice.trust = koteli_shared::context::ContextTrust::UntrustedData;

        let items = transcript_items(&[ChatMessage::user("fix it"), notice]);

        assert!(matches!(&items[0], TranscriptItem::User { text, .. } if text == "fix it"));
        assert!(
            matches!(&items[1], TranscriptItem::Notice { tone: NoticeTone::Info, text } if text == "Task t-1 … ended merged."),
            "{:?}",
            items[1]
        );
    }

    /// Another client's turn on a conversation this window does not follow
    /// reloads the list; one on a loaded conversation does not (I-049 G1).
    #[test]
    fn turns_elsewhere_reload_the_conversation_list() {
        let mut model = connected();
        model.conversations_supported = true;
        let started = |session: &str| {
            frame(Event::ChatTurnStarted {
                session: session.into(),
                turn_id: "turn-1".into(),
            })
        };
        let ended = |session: &str| {
            frame(Event::ChatTurnEnded {
                session: session.into(),
                turn_id: "turn-1".into(),
                outcome: koteli_shared::event::ChatTurnOutcome::Completed,
            })
        };

        for action in [started("unknown"), ended("unknown")] {
            let effects = reduce(&mut model, action);
            assert!(
                effects
                    .iter()
                    .any(|effect| matches!(effect, Effect::LoadConversations)),
                "{effects:?}"
            );
        }
        reduce(
            &mut model,
            Action::SendPrompt {
                text: "fix the bug".into(),
                new_thread_id: "t1".into(),
            },
        );
        assert!(model.thread("t1").is_some_and(|thread| thread.loaded));
        let effects = reduce(&mut model, ended("t1"));
        assert!(
            !effects
                .iter()
                .any(|effect| matches!(effect, Effect::LoadConversations)),
            "a followed conversation needs no reload: {effects:?}"
        );
        model.conversations_supported = false;
        let effects = reduce(&mut model, started("unknown"));
        assert!(
            !effects
                .iter()
                .any(|effect| matches!(effect, Effect::LoadConversations)),
            "an older daemon has no list: {effects:?}"
        );
    }

    #[test]
    fn event_history_is_bounded() {
        let mut model = GuiModel::default();
        for index in 0..EVENT_HISTORY_CAPACITY + 7 {
            model.push_event_line(format!("event-{index}"));
        }

        assert_eq!(model.events.len(), EVENT_HISTORY_CAPACITY);
        assert_eq!(model.events.front().unwrap(), "event-7");
    }

    #[test]
    fn unicode_truncation_is_character_safe() {
        assert_eq!(truncate("é界🙂z", 3), "é界🙂... [1 more chars]");
    }

    #[test]
    fn first_prompt_creates_a_thread_and_starts_a_turn() {
        let mut model = connected();

        let effects = reduce(
            &mut model,
            Action::SendPrompt {
                text: "  explain the scheduler  ".into(),
                new_thread_id: "t1".into(),
            },
        );

        let [Effect::StartAgentTurn { thread_id, params }] = effects.as_slice() else {
            panic!("expected one agent turn, got {effects:?}");
        };
        assert_eq!(thread_id, "t1");
        assert_eq!(params.conversation_id, "t1");
        assert_eq!(params.root, ".");
        assert!(params.history.is_empty());
        assert_eq!(
            params.messages,
            vec![ChatMessage::user("explain the scheduler")]
        );
        assert!(!params.allow_destructive);
        assert_eq!(model.nav, Nav::Chat(Some("t1".into())));
        assert_eq!(thread(&model).title, "explain the scheduler");
        assert_eq!(thread(&model).turn, TurnPhase::Starting);
    }

    #[test]
    fn slash_commands_parse_known_forms_and_reject_prompts() {
        assert_eq!(parse_slash_command("/help"), Some(SlashCommand::Help));
        assert_eq!(
            parse_slash_command("  /agent  planner  "),
            Some(SlashCommand::Agent(Some("planner".into())))
        );
        assert_eq!(
            parse_slash_command("/agent"),
            Some(SlashCommand::Agent(None))
        );
        assert_eq!(parse_slash_command("/new"), Some(SlashCommand::New));
        assert_eq!(parse_slash_command("/tasks"), Some(SlashCommand::Tasks));
        assert_eq!(parse_slash_command("/graph"), Some(SlashCommand::Graph));
        assert_eq!(parse_slash_command("/retry"), Some(SlashCommand::Retry));
        assert_eq!(parse_slash_command("/stop"), Some(SlashCommand::Stop));
        assert_eq!(parse_slash_command("/nope"), Some(SlashCommand::Unknown));
        assert_eq!(parse_slash_command("explain /agent"), None);
        assert_eq!(parse_slash_command("/agent planner\nmore"), None);
        assert!(is_slash_input("  /agent"));
        assert!(!is_slash_input("  explain /agent"));
        assert!(!is_slash_input("/agent planner\nmore"));
        assert!(!is_slash_input("\n/agent"));
        assert_eq!(parse_slash_command("\n/agent"), None);
    }

    fn listed_models() -> koteli_protocol::ModelListResult {
        use koteli_protocol::{ModelListOrigin, ProviderModels, ProviderSource};
        koteli_protocol::ModelListResult {
            providers: vec![ProviderModels {
                provider: "groq".into(),
                source: ProviderSource::Login,
                default: false,
                models: vec!["llama-70b".into(), "qwen-32b".into()],
                origin: ModelListOrigin::Provider,
                error: None,
            }],
        }
    }

    /// N5 (I-101): `/models`, the TUI's name for it, chooses the model as
    /// `/model` does, and completes the same way.
    #[test]
    fn models_chooses_and_completes_as_model_does() {
        assert_eq!(
            parse_slash_command("/models"),
            Some(SlashCommand::Model(None))
        );
        assert_eq!(
            parse_slash_command("/models groq/llama-70b"),
            Some(SlashCommand::Model(Some("groq/llama-70b".into())))
        );
        let mut model = connected();
        reduce(&mut model, Action::ModelsLoaded(Ok(listed_models())));
        let suggested: Vec<_> = model
            .command_suggestions("/models groq 70")
            .into_iter()
            .map(|suggestion| suggestion.input)
            .collect();
        assert_eq!(suggested, ["/model groq/llama-70b"]);
    }

    /// I-082 S8c: a connection asks for the models; `/model` completes from
    /// them by every word, and the chosen one answers the session's turns.
    #[test]
    fn the_model_command_lists_completes_and_chooses_a_model() {
        let mut model = connected();
        reduce(&mut model, Action::ModelsLoaded(Ok(listed_models())));
        assert_eq!(model.models, ["groq/llama-70b", "groq/qwen-32b"]);

        let suggested: Vec<_> = model
            .command_suggestions("/model groq 70")
            .into_iter()
            .map(|suggestion| suggestion.input)
            .collect();
        assert_eq!(suggested, ["/model groq/llama-70b"]);
        assert!(
            model
                .command_suggestions("/mo")
                .iter()
                .any(|suggestion| suggestion.input == "/model")
        );

        let effects = reduce(
            &mut model,
            Action::RunCommand {
                input: "/model".into(),
            },
        );
        assert!(
            matches!(effects.as_slice(), [Effect::LoadModels]),
            "{effects:?}"
        );
        assert!(
            model
                .composer_notice
                .as_deref()
                .unwrap()
                .contains("2 models")
        );

        reduce(
            &mut model,
            Action::RunCommand {
                input: "/model groq/llama-70b".into(),
            },
        );
        let effects = reduce(
            &mut model,
            Action::SendPrompt {
                text: "hello".into(),
                new_thread_id: "t1".into(),
            },
        );
        let [Effect::StartAgentTurn { params, .. }] = effects.as_slice() else {
            panic!("expected one agent turn, got {effects:?}");
        };
        assert_eq!(params.model.as_deref(), Some("groq/llama-70b"));

        // As `/agent`, never under a running turn.
        reduce(
            &mut model,
            Action::RunCommand {
                input: "/model default".into(),
            },
        );
        assert!(
            model
                .operation_error
                .as_deref()
                .unwrap()
                .contains("Wait for the current turn")
        );
        assert_eq!(thread(&model).model.as_deref(), Some("groq/llama-70b"));

        let mut fresh = connected();
        for input in ["/model groq/qwen-32b", "/model default"] {
            reduce(
                &mut fresh,
                Action::RunCommand {
                    input: input.into(),
                },
            );
        }
        assert_eq!(fresh.draft_model, None);
        assert!(fresh.composer_notice.as_deref().unwrap().contains("reset"));
    }

    /// I-088 S2: with no model set up the sidebar shows the daemon's setup
    /// line; a model `/model` picks is named instead, and `/model default`
    /// brings the line back.
    #[test]
    fn the_sidebar_shows_the_setup_line_until_a_model_is_picked() {
        let line = "No model is set up: log in to a provider first.";
        let no_model: koteli_protocol::DaemonStatusResult =
            serde_json::from_value(serde_json::json!({
                "running_tasks": 0,
                "queued_tasks": 0,
                "total_events": 0,
                "uptime_secs": 0,
                "provider_status": {
                    "provider": "",
                    "state": "invalid_config",
                    "last_error_kind": "auth",
                    "last_error_message": line,
                    "updated_at": "2026-12-07T00:00:00Z"
                }
            }))
            .unwrap();
        assert_eq!(
            DaemonModel::from_status(&no_model),
            DaemonModel::NotSetUp(line.into())
        );
        let named = koteli_protocol::DaemonStatusResult {
            llm_provider: Some("lm-studio".into()),
            llm_model: Some("qwen".into()),
            ..no_model.clone()
        };
        assert_eq!(
            DaemonModel::from_status(&named),
            DaemonModel::Named("lm-studio/qwen".into())
        );

        let mut model = connected();
        assert_eq!(model.shown_model(), DaemonModel::Unknown);
        reduce(
            &mut model,
            Action::DaemonModelLoaded(DaemonModel::from_status(&no_model)),
        );
        assert_eq!(model.shown_model(), DaemonModel::NotSetUp(line.into()));

        reduce(
            &mut model,
            Action::RunCommand {
                input: "/model lm-studio/qwen".into(),
            },
        );
        assert_eq!(
            model.shown_model(),
            DaemonModel::Named("lm-studio/qwen".into())
        );

        reduce(
            &mut model,
            Action::RunCommand {
                input: "/model default".into(),
            },
        );
        assert_eq!(model.shown_model(), DaemonModel::NotSetUp(line.into()));
    }

    #[test]
    fn the_model_command_refuses_a_name_without_a_provider() {
        let mut model = connected();
        reduce(
            &mut model,
            Action::RunCommand {
                input: "/model llama".into(),
            },
        );
        assert!(
            model
                .operation_error
                .as_deref()
                .unwrap()
                .contains("is not provider/model")
        );
        assert_eq!(model.draft_model, None);
    }

    #[test]
    fn the_agent_command_selects_the_profile_for_the_next_turn() {
        let mut model = connected_with_profiles(&["build", "planner"]);

        let effects = reduce(
            &mut model,
            Action::RunCommand {
                input: "/agent planner".into(),
            },
        );
        assert!(effects.is_empty());
        assert_eq!(model.draft_profile.as_deref(), Some("planner"));

        let effects = reduce(
            &mut model,
            Action::SendPrompt {
                text: "plan the change".into(),
                new_thread_id: "t1".into(),
            },
        );
        let [Effect::StartAgentTurn { params, .. }] = effects.as_slice() else {
            panic!("expected one agent turn, got {effects:?}");
        };
        assert_eq!(params.profile.as_deref(), Some("planner"));
        assert_eq!(thread(&model).profile.as_deref(), Some("planner"));
    }

    /// With no agent chosen a conversation runs in auto mode, and `/agent
    /// auto` returns to it although no profile has that name.
    #[test]
    fn auto_is_the_default_and_the_agent_command_can_choose_it() {
        let mut model = connected_with_profiles(&["build", "planner"]);
        reduce(
            &mut model,
            Action::DefaultAgentLoaded(Some(koteli_protocol::AUTO_AGENT.into())),
        );
        let effects = reduce(
            &mut model,
            Action::SendPrompt {
                text: "change it".into(),
                new_thread_id: "t1".into(),
            },
        );
        let [Effect::StartAgentTurn { params, .. }] = effects.as_slice() else {
            panic!("expected one agent turn, got {effects:?}");
        };
        assert_eq!(params.profile.as_deref(), Some(koteli_protocol::AUTO_AGENT));

        let mut chosen = connected_with_profiles(&["build", "planner"]);
        chosen.draft_profile = Some("planner".into());
        reduce(
            &mut chosen,
            Action::RunCommand {
                input: "/agent auto".into(),
            },
        );
        assert_eq!(chosen.operation_error, None);
        assert_eq!(chosen.draft_profile.as_deref(), Some("auto"));
        assert!(
            model
                .command_suggestions("/agent au")
                .iter()
                .any(|suggestion| suggestion.input == "/agent auto"),
            "auto is not offered"
        );
    }

    #[test]
    fn a_busy_thread_or_unknown_profile_refuses_the_switch() {
        let mut model = running_thread();
        model.agent_profiles = vec![profile("planner")];
        let effects = reduce(
            &mut model,
            Action::RunCommand {
                input: "/agent planner".into(),
            },
        );
        assert!(effects.is_empty());
        assert!(
            model
                .operation_error
                .as_deref()
                .unwrap()
                .contains("Wait for the current turn")
        );
        assert_eq!(thread(&model).profile, None);

        let mut model = connected_with_profiles(&["build"]);
        let effects = reduce(
            &mut model,
            Action::RunCommand {
                input: "/agent planner".into(),
            },
        );
        assert!(effects.is_empty());
        assert!(
            model
                .operation_error
                .as_deref()
                .unwrap()
                .contains("Unknown agent profile")
        );
        assert_eq!(model.draft_profile, None);
    }

    #[test]
    fn an_existing_thread_shows_its_own_profile_not_the_draft() {
        let mut model = connected_with_profiles(&["build", "planner"]);
        reduce(
            &mut model,
            Action::SendPrompt {
                text: "default thread".into(),
                new_thread_id: "t1".into(),
            },
        );
        model.draft_profile = Some("planner".into());

        assert_eq!(model.active_profile(model.current_thread()), "default");

        reduce(
            &mut model,
            Action::RunCommand {
                input: "/agent".into(),
            },
        );
        let notice = model.composer_notice.as_deref().unwrap();
        assert!(notice.contains("Agent: default."));
        assert!(!notice.contains("Agent: planner."));

        model.nav = Nav::Chat(None);
        assert_eq!(model.active_profile(None), "planner");
    }

    #[test]
    fn agent_switch_accepts_spaced_names_and_resets_to_default() {
        let mut model = connected_with_profiles(&["code reviewer", "planner"]);
        reduce(
            &mut model,
            Action::RunCommand {
                input: "/agent code reviewer".into(),
            },
        );
        assert_eq!(model.draft_profile.as_deref(), Some("code reviewer"));

        let id = Uuid::now_v7().to_string();
        reduce(
            &mut model,
            Action::SendPrompt {
                text: "review the change".into(),
                new_thread_id: id.clone(),
            },
        );
        model.thread_mut(&id).unwrap().turn = TurnPhase::Idle;
        assert_eq!(
            model.thread(&id).unwrap().profile.as_deref(),
            Some("code reviewer")
        );

        reduce(
            &mut model,
            Action::RunCommand {
                input: "/agent default".into(),
            },
        );
        assert_eq!(model.thread(&id).unwrap().profile, None);
        assert_eq!(model.draft_profile, None);
        assert!(model.thread(&id).unwrap().items.iter().any(|item| matches!(
            item,
            TranscriptItem::Notice { text, .. } if text.contains("reset")
        )));

        model.draft_profile = Some("planner".into());
        model.nav = Nav::Chat(None);
        reduce(
            &mut model,
            Action::RunCommand {
                input: "/agent default".into(),
            },
        );
        assert_eq!(model.draft_profile, None);
        assert!(model.composer_notice.as_deref().unwrap().contains("reset"));

        let mut model = connected_with_profiles(&["default"]);
        reduce(
            &mut model,
            Action::RunCommand {
                input: "/agent default".into(),
            },
        );
        assert_eq!(model.draft_profile.as_deref(), Some("default"));
    }

    #[test]
    fn the_agent_and_help_commands_report_what_is_available() {
        let mut model = connected_with_profiles(&["planner", "build"]);
        reduce(
            &mut model,
            Action::RunCommand {
                input: "/agent".into(),
            },
        );
        let roster = model.composer_notice.as_deref().unwrap();
        assert!(roster.contains("default"));
        assert!(roster.contains("build"));
        assert!(roster.contains("planner"));

        reduce(
            &mut model,
            Action::RunCommand {
                input: "/help".into(),
            },
        );
        let help = model.composer_notice.as_deref().unwrap();
        assert!(help.contains("/agent"));
        assert!(help.contains("/stop"));
    }

    #[test]
    fn navigation_commands_open_their_views() {
        let mut model = connected();
        reduce(
            &mut model,
            Action::RunCommand {
                input: "/tasks".into(),
            },
        );
        assert_eq!(model.nav, Nav::TaskList);
        reduce(
            &mut model,
            Action::RunCommand {
                input: "/new".into(),
            },
        );
        assert_eq!(model.nav, Nav::Chat(None));

        let effects = reduce(
            &mut model,
            Action::RunCommand {
                input: "/graph".into(),
            },
        );
        assert!(effects.is_empty());
        assert!(
            model
                .operation_error
                .as_deref()
                .unwrap()
                .contains("Open a session")
        );

        let id = Uuid::now_v7().to_string();
        reduce(
            &mut model,
            Action::SendPrompt {
                text: "show the graph".into(),
                new_thread_id: id.clone(),
            },
        );
        reduce(
            &mut model,
            Action::RunCommand {
                input: "/graph".into(),
            },
        );
        assert_eq!(model.nav, Nav::Graph(session_scope(&id).unwrap()));
    }

    #[test]
    fn retry_and_stop_commands_reuse_the_turn_actions() {
        let mut model = running_thread();
        let effects = reduce(
            &mut model,
            Action::RunCommand {
                input: "/stop".into(),
            },
        );
        assert!(matches!(
            effects.as_slice(),
            [Effect::CancelTurn { conversation_id }] if conversation_id == "t1"
        ));
        assert!(matches!(thread(&model).turn, TurnPhase::Stopping { .. }));

        let mut model = running_thread();
        event(
            &mut model,
            ChatAgentEvent::Transcript {
                messages: Vec::new(),
                failed_turn: Some(ChatFailedTurn {
                    prepared: vec![ChatMessage::user("fix the bug")],
                    turn_start: 0,
                    checkpoint_len: 0,
                    retry_allowed: true,
                }),
            },
        );
        reduce(
            &mut model,
            Action::TurnFinished {
                thread_id: "t1".into(),
                result: Err("provider down".into()),
            },
        );
        let effects = reduce(
            &mut model,
            Action::RunCommand {
                input: "/retry".into(),
            },
        );
        assert!(matches!(
            effects.as_slice(),
            [Effect::StartAgentTurn { .. }]
        ));

        let mut model = connected();
        let effects = reduce(
            &mut model,
            Action::RunCommand {
                input: "/stop".into(),
            },
        );
        assert!(effects.is_empty());
        assert!(
            model
                .operation_error
                .as_deref()
                .unwrap()
                .contains("No turn is running")
        );
    }

    #[test]
    fn command_suggestions_filter_commands_and_profiles() {
        let model = connected_with_profiles(&["build", "planner"]);

        let commands = model.command_suggestions("/");
        assert!(commands.iter().any(|command| command.input == "/agent"));
        assert!(commands.iter().any(|command| command.input == "/help"));
        assert_eq!(model.command_suggestions("/ag")[0].input, "/agent");

        let profiles = model.command_suggestions("/agent p");
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].input, "/agent planner");
        assert!(model.command_suggestions("explain").is_empty());
        assert!(model.command_suggestions("/agent planner extra").is_empty());
    }

    #[test]
    fn command_selection_wraps_and_the_window_keeps_it_visible() {
        assert_eq!(step_command_selection(0, 0, true), 0);
        assert_eq!(step_command_selection(0, 3, true), 1);
        assert_eq!(step_command_selection(2, 3, true), 0);
        assert_eq!(step_command_selection(0, 3, false), 2);
        assert_eq!(step_command_selection(1, 3, false), 0);

        assert_eq!(centered_window_start(0, 0, 8), 0);
        assert_eq!(centered_window_start(5, 4, 8), 0);
        assert_eq!(centered_window_start(21, 0, 8), 0);
        assert_eq!(centered_window_start(21, 10, 8), 6);
        assert_eq!(centered_window_start(21, 20, 8), 13);
    }

    #[test]
    fn connecting_sorts_the_profiles_and_keeps_chat_usable_when_they_fail() {
        let mut model = GuiModel::default();
        reduce(
            &mut model,
            Action::Connected {
                endpoint: DaemonEndpoint::loopback(42137),
                tasks: Vec::new(),
                graph: None,
                profiles: Ok(vec![profile("planner"), profile("build")]),
            },
        );
        assert_eq!(
            model
                .agent_profiles
                .iter()
                .map(|profile| profile.name.as_str())
                .collect::<Vec<_>>(),
            ["build", "planner"]
        );

        let mut model = GuiModel::default();
        reduce(
            &mut model,
            Action::Connected {
                endpoint: DaemonEndpoint::loopback(42137),
                tasks: Vec::new(),
                graph: None,
                profiles: Err("daemon unavailable".into()),
            },
        );
        assert!(model.agent_profiles.is_empty());
        assert_eq!(model.connection, ConnectionStatus::Connected);
        assert!(
            model
                .operation_error
                .as_deref()
                .unwrap()
                .contains("Could not load agent profiles")
        );
    }

    #[test]
    fn prompts_are_refused_offline_empty_or_while_a_turn_runs() {
        let mut offline = GuiModel::default();
        let send = |text: &str| Action::SendPrompt {
            text: text.into(),
            new_thread_id: "t2".into(),
        };
        assert!(reduce(&mut offline, send("hi")).is_empty());
        assert!(offline.operation_error.is_some());
        assert!(offline.threads.is_empty());

        let mut model = running_thread();
        assert!(reduce(&mut model, send("   ")).is_empty());
        assert!(reduce(&mut model, send("again")).is_empty());
        assert!(model.operation_error.is_some());
        assert_eq!(model.threads.len(), 1);
    }

    #[test]
    fn follow_up_prompt_carries_the_daemon_transcript() {
        let mut model = running_thread();
        let transcript = vec![
            ChatMessage::user("fix the bug"),
            ChatMessage::user("assistant reply stand-in"),
        ];
        event(
            &mut model,
            ChatAgentEvent::Transcript {
                messages: transcript.clone(),
                failed_turn: None,
            },
        );
        event(&mut model, ChatAgentEvent::Done);
        reduce(
            &mut model,
            Action::TurnFinished {
                thread_id: "t1".into(),
                result: Ok(()),
            },
        );

        let effects = reduce(
            &mut model,
            Action::SendPrompt {
                text: "now add a test".into(),
                new_thread_id: "unused".into(),
            },
        );
        let [Effect::StartAgentTurn { params, .. }] = effects.as_slice() else {
            panic!("expected one agent turn");
        };
        assert_eq!(params.history, transcript);
        assert_eq!(model.threads.len(), 1);
    }

    #[test]
    fn streamed_events_build_the_transcript() {
        let mut model = running_thread();
        event(
            &mut model,
            ChatAgentEvent::ThoughtDelta {
                text: "Look".into(),
            },
        );
        event(
            &mut model,
            ChatAgentEvent::ThoughtDelta { text: "ing".into() },
        );
        event(
            &mut model,
            ChatAgentEvent::ThoughtCompleted {
                text: String::new(),
                duration_ms: 1200,
            },
        );
        event(&mut model, ChatAgentEvent::Token { text: "Hel".into() });
        event(&mut model, ChatAgentEvent::Token { text: "lo".into() });
        event(
            &mut model,
            ChatAgentEvent::ToolCallMade {
                id: "c1".into(),
                name: "read_file".into(),
                args: serde_json::json!({"path": "src/lib.rs"}),
            },
        );
        event(
            &mut model,
            ChatAgentEvent::ToolSuccess {
                id: "c1".into(),
                output: "fn main() {}".into(),
            },
        );
        event(&mut model, ChatAgentEvent::TokenUsage { tokens: 321 });

        let items = &thread(&model).items;
        assert_eq!(
            items[1],
            TranscriptItem::Reasoning {
                text: "Looking".into(),
                duration_ms: Some(1200),
                expanded: false,
            }
        );
        assert_eq!(
            items[2],
            TranscriptItem::Assistant {
                text: "Hello".into()
            }
        );
        assert!(matches!(
            &items[3],
            TranscriptItem::Tool { summary, state: ToolState::Succeeded, output, .. }
                if summary == "src/lib.rs" && output == "fn main() {}"
        ));
        assert_eq!(thread(&model).tokens, 321);
    }

    #[test]
    fn progress_goes_to_the_call_it_names() {
        let mut model = running_thread();
        for id in ["c1", "c2"] {
            event(
                &mut model,
                ChatAgentEvent::ToolCallMade {
                    id: id.into(),
                    name: "delegate".into(),
                    args: serde_json::json!({}),
                },
            );
        }
        event(
            &mut model,
            ChatAgentEvent::ToolProgress {
                task_id: TaskId::new(),
                text: "for the first".into(),
                call_id: Some("c1".into()),
            },
        );

        let progress_of = |id: &str| {
            thread(&model)
                .items
                .iter()
                .find_map(|item| match item {
                    TranscriptItem::Tool {
                        id: tool, progress, ..
                    } if tool == id => Some(progress.clone()),
                    _ => None,
                })
                .unwrap()
        };
        assert_eq!(progress_of("c1"), ["for the first"]);
        assert!(progress_of("c2").is_empty());
    }

    #[test]
    fn tool_output_and_progress_are_bounded() {
        let mut model = running_thread();
        event(
            &mut model,
            ChatAgentEvent::ToolCallMade {
                id: "c1".into(),
                name: "delegate".into(),
                args: serde_json::json!({}),
            },
        );
        for index in 0..TOOL_PROGRESS_CAPACITY + 3 {
            event(
                &mut model,
                ChatAgentEvent::ToolProgress {
                    task_id: TaskId::new(),
                    text: format!("step {index}"),
                    call_id: None,
                },
            );
        }
        event(
            &mut model,
            ChatAgentEvent::ToolError {
                id: "c1".into(),
                name: "delegate".into(),
                error: "x".repeat(TOOL_OUTPUT_CAPACITY + 10),
            },
        );

        let TranscriptItem::Tool {
            state,
            output,
            progress,
            ..
        } = &thread(&model).items[1]
        else {
            panic!("expected a tool item");
        };
        assert_eq!(*state, ToolState::Failed);
        assert_eq!(progress.len(), TOOL_PROGRESS_CAPACITY);
        assert_eq!(progress[0], "step 3");
        assert!(output.ends_with("[10 more chars]"));
    }

    #[test]
    fn approvals_round_trip_through_the_running_session() {
        let mut model = running_thread();
        event(
            &mut model,
            ChatAgentEvent::ConfirmRequest {
                id: "q1".into(),
                name: "run_command".into(),
                details: "rm -rf target".into(),
            },
        );
        assert_eq!(thread(&model).status(), ThreadStatus::NeedsApproval);

        let effects = reduce(
            &mut model,
            Action::AnswerConfirm {
                confirmation_id: "q1".into(),
                action: ChatConfirmationAction::AllowOnce,
            },
        );
        assert!(matches!(
            effects.as_slice(),
            [Effect::AnswerConfirm { session_id, confirmation_id, action: ChatConfirmationAction::AllowOnce, .. }]
                if session_id == "s1" && confirmation_id == "q1"
        ));
        // A second click while the answer is in flight sends nothing.
        assert!(
            reduce(
                &mut model,
                Action::AnswerConfirm {
                    confirmation_id: "q1".into(),
                    action: ChatConfirmationAction::Deny,
                },
            )
            .is_empty()
        );

        reduce(
            &mut model,
            Action::ConfirmFinished {
                thread_id: "t1".into(),
                confirmation_id: "q1".into(),
                result: Ok(true),
            },
        );
        assert!(matches!(
            &thread(&model).items[1],
            TranscriptItem::Confirm { state: ConfirmState::Answered(label), .. }
                if label == "Allowed once"
        ));
        assert_eq!(thread(&model).status(), ThreadStatus::Running);
    }

    #[test]
    fn undelivered_or_failed_approvals_are_visible() {
        let mut model = running_thread();
        for id in ["q1", "q2"] {
            event(
                &mut model,
                ChatAgentEvent::ConfirmRequest {
                    id: id.into(),
                    name: "write_file".into(),
                    details: String::new(),
                },
            );
            reduce(
                &mut model,
                Action::AnswerConfirm {
                    confirmation_id: id.into(),
                    action: ChatConfirmationAction::Deny,
                },
            );
        }
        reduce(
            &mut model,
            Action::ConfirmFinished {
                thread_id: "t1".into(),
                confirmation_id: "q1".into(),
                result: Ok(false),
            },
        );
        reduce(
            &mut model,
            Action::ConfirmFinished {
                thread_id: "t1".into(),
                confirmation_id: "q2".into(),
                result: Err("connection refused".into()),
            },
        );

        let items = &thread(&model).items;
        assert!(matches!(
            &items[1],
            TranscriptItem::Confirm {
                state: ConfirmState::Expired,
                ..
            }
        ));
        assert!(matches!(
            &items[2],
            TranscriptItem::Confirm {
                state: ConfirmState::Pending,
                ..
            }
        ));
        assert!(
            model
                .operation_error
                .unwrap()
                .contains("connection refused")
        );
    }

    #[test]
    fn stop_cancels_by_conversation_and_survives_a_late_start() {
        let mut model = connected();
        reduce(
            &mut model,
            Action::SendPrompt {
                text: "long job".into(),
                new_thread_id: "t1".into(),
            },
        );

        let effects = reduce(&mut model, Action::StopTurn);
        assert!(matches!(
            effects.as_slice(),
            [Effect::CancelTurn { conversation_id }] if conversation_id == "t1"
        ));
        reduce(
            &mut model,
            Action::TurnStarted {
                thread_id: "t1".into(),
                session_id: "s1".into(),
            },
        );
        assert_eq!(
            thread(&model).turn,
            TurnPhase::Stopping {
                session_id: Some("s1".into())
            }
        );
        assert!(reduce(&mut model, Action::StopTurn).is_empty());
    }

    #[test]
    fn a_failed_turn_settles_open_items_and_offers_a_retry() {
        let mut model = running_thread();
        event(
            &mut model,
            ChatAgentEvent::ToolCallMade {
                id: "c1".into(),
                name: "grep".into(),
                args: serde_json::json!({"pattern": "TODO"}),
            },
        );
        event(
            &mut model,
            ChatAgentEvent::Transcript {
                messages: Vec::new(),
                failed_turn: Some(ChatFailedTurn {
                    prepared: vec![ChatMessage::user("fix the bug")],
                    turn_start: 0,
                    checkpoint_len: 0,
                    retry_allowed: true,
                }),
            },
        );
        event(
            &mut model,
            ChatAgentEvent::Error(ChatFailure::new(
                LLMError::InvalidResponse {
                    reason: "provider down".into(),
                },
                None,
            )),
        );
        reduce(
            &mut model,
            Action::TurnFinished {
                thread_id: "t1".into(),
                result: Err("provider down".into()),
            },
        );

        let current = thread(&model);
        assert_eq!(current.status(), ThreadStatus::Failed);
        assert!(current.can_retry());
        assert!(matches!(
            current.items[1],
            TranscriptItem::Tool {
                state: ToolState::Failed,
                ..
            }
        ));
        // The daemon's error is shown once, not again from the relay result.
        let errors = current
            .items
            .iter()
            .filter(|item| {
                matches!(
                    item,
                    TranscriptItem::Notice {
                        tone: NoticeTone::Error,
                        ..
                    }
                )
            })
            .count();
        assert_eq!(errors, 1);

        let effects = reduce(&mut model, Action::RetryTurn);
        let [Effect::StartAgentTurn { params, .. }] = effects.as_slice() else {
            panic!("expected a retry turn");
        };
        assert!(params.messages.is_empty());
        assert!(params.retry.as_ref().unwrap().retry_allowed);
        assert!(!thread(&model).can_retry());
    }

    #[test]
    fn unsafe_failed_turns_are_not_retried() {
        let mut model = running_thread();
        event(
            &mut model,
            ChatAgentEvent::Transcript {
                messages: Vec::new(),
                failed_turn: Some(ChatFailedTurn {
                    prepared: Vec::new(),
                    turn_start: 0,
                    checkpoint_len: 2,
                    retry_allowed: false,
                }),
            },
        );
        reduce(
            &mut model,
            Action::TurnFinished {
                thread_id: "t1".into(),
                result: Err("tool crashed".into()),
            },
        );

        assert!(!thread(&model).can_retry());
        assert!(reduce(&mut model, Action::RetryTurn).is_empty());
    }

    #[test]
    fn events_for_background_threads_update_that_thread() {
        let mut model = running_thread();
        reduce(&mut model, Action::Navigate(Nav::Chat(None)));
        event(&mut model, ChatAgentEvent::Token { text: "bg".into() });

        assert_eq!(
            thread(&model).items.last(),
            Some(&TranscriptItem::Assistant { text: "bg".into() })
        );
        // Unknown threads are ignored rather than created.
        reduce(
            &mut model,
            Action::AgentEvent {
                thread_id: "missing".into(),
                event: Box::new(ChatAgentEvent::Done),
            },
        );
        assert_eq!(model.threads.len(), 1);
    }

    #[test]
    fn toggling_expands_only_collapsible_items() {
        let mut model = running_thread();
        event(
            &mut model,
            ChatAgentEvent::ToolCallMade {
                id: "c1".into(),
                name: "ls".into(),
                args: serde_json::json!({}),
            },
        );
        reduce(&mut model, Action::ToggleItem(1));
        reduce(&mut model, Action::ToggleItem(0));
        reduce(&mut model, Action::ToggleItem(99));

        assert!(matches!(
            thread(&model).items[1],
            TranscriptItem::Tool { expanded: true, .. }
        ));
        assert!(matches!(
            &thread(&model).items[0],
            TranscriptItem::User { .. }
        ));
    }

    #[test]
    fn tool_summary_prefers_meaningful_arguments() {
        assert_eq!(
            tool_summary(&serde_json::json!({"command": "cargo test\n--all"})),
            "cargo test…"
        );
        assert_eq!(tool_summary(&serde_json::json!({})), "");
        assert_eq!(tool_summary(&serde_json::json!({"n": 3})), r#"{"n":3}"#);
        assert_eq!(
            tool_summary(&serde_json::json!({"path": "é".repeat(200)}))
                .chars()
                .count(),
            120
        );
    }

    #[test]
    fn long_titles_are_clipped_to_the_first_line() {
        assert_eq!(thread_title("short\nsecond"), "short");
        let title = thread_title(&"a".repeat(100));
        assert_eq!(title.chars().count(), THREAD_TITLE_CHARS);
        assert!(title.ends_with('…'));
    }

    #[test]
    fn text_blocks_split_fenced_code_including_unclosed_fences() {
        assert_eq!(
            split_text_blocks("Intro\n```rust\nfn a() {}\n```\nOutro"),
            vec![
                TextBlock::Prose("Intro".into()),
                TextBlock::Code {
                    lang: "rust".into(),
                    code: "fn a() {}".into()
                },
                TextBlock::Prose("Outro".into()),
            ]
        );
        assert_eq!(
            split_text_blocks("Start\n```\nstreaming"),
            vec![
                TextBlock::Prose("Start".into()),
                TextBlock::Code {
                    lang: String::new(),
                    code: "streaming".into()
                },
            ]
        );
        assert!(split_text_blocks("").is_empty());
    }

    fn summary(id: &str, awaiting: Option<&str>) -> koteli_protocol::SessionSummary {
        koteli_protocol::SessionSummary {
            session_id: id.into(),
            title: Some(format!("{id} title")),
            created_at: String::new(),
            updated_at: String::new(),
            message_count: 4,
            last_outcome: Some(koteli_protocol::SessionOutcome::Completed),
            retry_available: false,
            unattended: None,
            size_bytes: 0,
            awaiting: awaiting.map(str::to_owned),
            destructive_allowed: false,
        }
    }

    /// Times are shown to the minute (I-049 G4, G9); anything else is not
    /// guessed at.
    #[test]
    fn short_time_keeps_the_day_and_minute() {
        assert_eq!(
            short_time("2026-11-24T07:59:39.39521Z").as_deref(),
            Some("11-24 07:59")
        );
        assert_eq!(
            short_time("2026-11-24 07:59:00+00:00").as_deref(),
            Some("11-24 07:59")
        );
        for bad in ["", "2026-11-24", "yesterday at noon", "2026/11/24T07:59"] {
            assert_eq!(short_time(bad), None, "{bad}");
        }
    }

    /// `Ctrl+L` from another view returns to the last open conversation while
    /// it exists (I-049 G6).
    #[test]
    fn the_composer_returns_to_the_last_conversation() {
        let mut model = connected();
        assert_eq!(model.composer_target(), Nav::Chat(None), "none opened yet");
        listed(&mut model, vec![summary("a", None), summary("b", None)]);
        reduce(&mut model, Action::Navigate(Nav::Chat(Some("b".into()))));
        reduce(&mut model, Action::Navigate(Nav::TaskList));

        assert_eq!(model.composer_target(), Nav::Chat(Some("b".into())));

        model.threads.retain(|thread| thread.id != "b");
        assert_eq!(
            model.composer_target(),
            Nav::Chat(None),
            "a deleted one is not reopened"
        );

        // A sent prompt opens its conversation without `Navigate`.
        reduce(&mut model, Action::Navigate(Nav::Chat(None)));
        reduce(
            &mut model,
            Action::SendPrompt {
                text: "fix it".into(),
                new_thread_id: "sent".into(),
            },
        );
        reduce(&mut model, Action::Navigate(Nav::TaskList));
        assert_eq!(model.composer_target(), Nav::Chat(Some("sent".into())));
    }

    /// A listed conversation carries when the daemon last changed it.
    #[test]
    fn listed_conversations_carry_their_update_time() {
        let mut model = connected();
        let mut dated = summary("a", None);
        dated.updated_at = "2026-11-24T07:59:39Z".into();
        listed(&mut model, vec![dated, summary("b", None)]);

        assert_eq!(
            model
                .thread("a")
                .and_then(|thread| thread.updated_at.as_deref()),
            Some("2026-11-24T07:59:39Z")
        );
        assert_eq!(
            model
                .thread("b")
                .and_then(|thread| thread.updated_at.clone()),
            None
        );
    }

    /// A reload while the window is open puts a conversation another client
    /// started first among the stored ones, keeps one made here on top, and
    /// clears a waiting mark answered elsewhere (I-049 G1).
    #[test]
    fn a_reloaded_list_stays_newest_first_and_current() {
        let mut model = connected();
        listed(
            &mut model,
            vec![summary("b", Some("write_file")), summary("a", None)],
        );
        reduce(
            &mut model,
            Action::SendPrompt {
                text: "made here".into(),
                new_thread_id: "here".into(),
            },
        );

        listed(
            &mut model,
            vec![summary("c", None), summary("b", None), summary("a", None)],
        );

        let order: Vec<&str> = model
            .threads
            .iter()
            .map(|thread| thread.id.as_str())
            .collect();
        assert_eq!(order, ["here", "c", "b", "a"]);
        assert_eq!(
            model.thread("b").and_then(|thread| thread.awaiting.clone()),
            None
        );
    }

    fn listed(model: &mut GuiModel, summaries: Vec<koteli_protocol::SessionSummary>) {
        reduce(
            model,
            Action::ConversationsLoaded(Ok(koteli_protocol::SessionListResult {
                sessions: summaries,
                unreadable: Vec::new(),
            })),
        );
    }

    /// A stored conversation: a question, a `write_file` call and its
    /// result, and the answer.
    fn stored(
        id: &str,
        outcome: koteli_protocol::SessionOutcome,
    ) -> Box<koteli_protocol::SessionMessagesResult> {
        let mut call = ChatMessage::assistant("");
        call.tool_calls = vec![koteli_protocol::ToolCall {
            id: "call-1".into(),
            name: "write_file".into(),
            args: serde_json::json!({"path": "notes.txt"}),
        }];
        let mut result = ChatMessage::assistant("wrote 1 lines to notes.txt");
        result.role = ChatRole::Tool;
        result.tool_call_id = Some("call-1".into());
        let mut summary = summary(id, None);
        summary.last_outcome = Some(outcome);
        Box::new(koteli_protocol::SessionMessagesResult {
            summary,
            messages: vec![
                ChatMessage::user("first"),
                call,
                result,
                ChatMessage::assistant("done"),
            ],
            offset: 0,
            failed_turn: None,
            turns: Vec::new(),
        })
    }

    /// Open `id` from the daemon's list and load it.
    fn opened(model: &mut GuiModel, id: &str) {
        reduce(model, Action::Navigate(Nav::Chat(Some(id.into()))));
        reduce(
            model,
            Action::ConversationLoaded {
                thread_id: id.into(),
                result: Ok(stored(id, koteli_protocol::SessionOutcome::Completed)),
            },
        );
    }

    #[test]
    fn a_listed_conversation_opens_from_the_daemon_and_sends_only_whats_new() {
        let mut model = connected();
        listed(
            &mut model,
            vec![summary("c1", Some("write_file")), summary("c2", None)],
        );

        let c1 = model.thread("c1").unwrap();
        assert!(!c1.loaded);
        assert_eq!(
            c1.status(),
            ThreadStatus::NeedsApproval,
            "awaiting a prompt"
        );
        assert_eq!(model.thread("c2").unwrap().status(), ThreadStatus::Idle);

        let effects = reduce(&mut model, Action::Navigate(Nav::Chat(Some("c1".into()))));
        assert!(matches!(effects.as_slice(), [Effect::LoadConversation(id)] if id == "c1"));
        reduce(
            &mut model,
            Action::ConversationLoaded {
                thread_id: "c1".into(),
                result: Ok(stored("c1", koteli_protocol::SessionOutcome::Completed)),
            },
        );
        let c1 = model.thread("c1").unwrap();
        assert!(c1.loaded);
        assert_eq!(c1.items.len(), 3, "{:?}", c1.items);
        assert!(
            matches!(&c1.items[0], TranscriptItem::User { text, from: None } if text == "first")
        );
        assert!(matches!(
            &c1.items[1],
            TranscriptItem::Tool { name, state: ToolState::Succeeded, output, .. }
                if name == "write_file" && output.contains("wrote 1 lines")
        ));
        assert!(matches!(&c1.items[2], TranscriptItem::Assistant { text } if text == "done"));
        // Opening it again does not read it again.
        assert!(reduce(&mut model, Action::Navigate(Nav::Chat(Some("c1".into())))).is_empty());

        let effects = reduce(
            &mut model,
            Action::SendPrompt {
                text: "next".into(),
                new_thread_id: "unused".into(),
            },
        );
        let [Effect::SendToConversation { thread_id, params }] = effects.as_slice() else {
            panic!("a stored conversation sends, got {effects:?}");
        };
        assert_eq!(thread_id, "c1");
        assert_eq!(params.session_id, "c1");
        assert_eq!(params.messages.len(), 1, "the daemon holds the history");
        assert_eq!(params.messages[0].content, "next");
    }

    /// The daemon's mode is shown; `/unattended` sends a choice with the
    /// next turn only, on a stored thread and on a new one.
    #[test]
    fn unattended_is_shown_and_sent_once_with_the_next_turn() {
        let mut model = connected();
        let mut automated = summary("c1", None);
        automated.unattended = Some(UnattendedMode::Automate);
        listed(&mut model, vec![automated]);
        opened(&mut model, "c1");
        assert_eq!(
            model.unattended_label(model.current_thread()),
            "daemon default",
            "the loaded record names none"
        );
        listed(
            &mut model,
            vec![{
                let mut again = summary("c1", None);
                again.unattended = Some(UnattendedMode::Automate);
                again
            }],
        );
        assert_eq!(model.unattended_label(model.current_thread()), "automate");

        reduce(
            &mut model,
            Action::RunCommand {
                input: "/unattended wait".into(),
            },
        );
        // A list that still says automate does not undo a choice not yet sent.
        listed(
            &mut model,
            vec![{
                let mut again = summary("c1", None);
                again.unattended = Some(UnattendedMode::Automate);
                again
            }],
        );
        assert_eq!(model.unattended_label(model.current_thread()), "wait");
        let send = |model: &mut GuiModel| {
            let effects = reduce(
                model,
                Action::SendPrompt {
                    text: "next".into(),
                    new_thread_id: "unused".into(),
                },
            );
            let [Effect::SendToConversation { params, .. }] = effects.as_slice() else {
                panic!("a stored conversation sends, got {effects:?}");
            };
            params.unattended
        };
        assert_eq!(send(&mut model), Some(UnattendedMode::Wait));
        model.thread_mut("c1").unwrap().turn = TurnPhase::Idle;
        assert_eq!(send(&mut model), None, "sent once");

        reduce(
            &mut model,
            Action::RunCommand {
                input: "/unattended sometimes".into(),
            },
        );
        assert_eq!(
            model.operation_error.as_deref(),
            Some("Usage: /unattended [wait|automate]")
        );

        reduce(&mut model, Action::Navigate(Nav::Chat(None)));
        reduce(
            &mut model,
            Action::RunCommand {
                input: "/unattended automate".into(),
            },
        );
        assert_eq!(model.unattended_label(None), "automate");
        let effects = reduce(
            &mut model,
            Action::SendPrompt {
                text: "fresh".into(),
                new_thread_id: "t2".into(),
            },
        );
        let [Effect::StartAgentTurn { params, .. }] = effects.as_slice() else {
            panic!("a new thread imports, got {effects:?}");
        };
        assert_eq!(params.unattended, Some(UnattendedMode::Automate));
        assert_eq!(
            model.draft_unattended, None,
            "the draft's choice moved to t2"
        );
    }

    #[test]
    fn a_new_thread_imports_once_then_sends_when_the_daemon_keeps_it() {
        for supported in [true, false] {
            let mut model = connected();
            if supported {
                listed(&mut model, Vec::new());
            } else {
                reduce(
                    &mut model,
                    Action::ConversationsLoaded(Err("method not found".into())),
                );
            }
            let send = |model: &mut GuiModel, text: &str| {
                reduce(
                    model,
                    Action::SendPrompt {
                        text: text.into(),
                        new_thread_id: "t1".into(),
                    },
                )
            };
            let first = send(&mut model, "first");
            assert!(
                matches!(first.as_slice(), [Effect::StartAgentTurn { .. }]),
                "{first:?}"
            );
            reduce(
                &mut model,
                Action::TurnStarted {
                    thread_id: "t1".into(),
                    session_id: "s1".into(),
                },
            );
            event(
                &mut model,
                ChatAgentEvent::Transcript {
                    messages: vec![ChatMessage::user("first"), ChatMessage::assistant("one")],
                    failed_turn: None,
                },
            );
            reduce(
                &mut model,
                Action::TurnFinished {
                    thread_id: "t1".into(),
                    result: Ok(()),
                },
            );

            let second = send(&mut model, "second");
            if supported {
                assert!(
                    matches!(second.as_slice(), [Effect::SendToConversation { .. }]),
                    "{second:?}"
                );
            } else {
                assert!(
                    matches!(second.as_slice(), [Effect::StartAgentTurn { .. }]),
                    "an older daemon keeps no conversation: {second:?}"
                );
            }
        }
    }

    #[test]
    fn a_turn_another_client_starts_is_followed_and_shows_who_asked() {
        let mut model = connected();
        listed(&mut model, vec![summary("c1", None), summary("c2", None)]);
        opened(&mut model, "c1");
        let started = |session: &str| {
            frame(Event::ChatTurnStarted {
                session: session.into(),
                turn_id: "other-turn".into(),
            })
        };

        // c2 was never opened: nothing to follow into.
        assert!(
            !reduce(&mut model, started("c2"))
                .iter()
                .any(|e| matches!(e, Effect::FollowTurn { .. }))
        );
        let effects = reduce(&mut model, started("c1"));
        assert!(
            effects.iter().any(|effect| matches!(
                effect,
                Effect::FollowTurn { thread_id, session_id } if thread_id == "c1" && session_id == "other-turn"
            )),
            "{effects:?}"
        );
        assert!(model.thread("c1").unwrap().is_busy());
        // Announced again while it is followed: followed once.
        assert!(
            !reduce(&mut model, started("c1"))
                .iter()
                .any(|e| matches!(e, Effect::FollowTurn { .. }))
        );

        reduce(
            &mut model,
            Action::AgentEvent {
                thread_id: "c1".into(),
                event: Box::new(ChatAgentEvent::UserMessage {
                    messages: vec![ChatMessage::user("from elsewhere")],
                    by_client: "client-4".into(),
                }),
            },
        );
        let last = model.thread("c1").unwrap().items.last().cloned();
        assert_eq!(
            last,
            Some(TranscriptItem::User {
                text: "from elsewhere".into(),
                from: Some("client-4".into())
            })
        );
    }

    #[test]
    fn this_windows_own_turn_does_not_repeat_its_message() {
        let mut model = running_thread();
        event(
            &mut model,
            ChatAgentEvent::UserMessage {
                messages: vec![ChatMessage::user("fix the bug")],
                by_client: "client-1".into(),
            },
        );
        let users = thread(&model)
            .items
            .iter()
            .filter(|item| matches!(item, TranscriptItem::User { .. }))
            .count();
        assert_eq!(users, 1);
    }

    /// A new conversation starts with the daemon's `default_agent` unless
    /// `/agent` already chose one (I-049 G2).
    #[test]
    fn new_conversations_start_on_the_daemons_default_agent() {
        let mut model = connected();
        reduce(&mut model, Action::DefaultAgentLoaded(Some("build".into())));
        assert_eq!(model.draft_profile.as_deref(), Some("build"));
        reduce(
            &mut model,
            Action::SendPrompt {
                text: "fix it".into(),
                new_thread_id: "t1".into(),
            },
        );
        assert_eq!(
            model
                .thread("t1")
                .and_then(|thread| thread.profile.as_deref()),
            Some("build")
        );

        let mut chosen = connected();
        chosen.draft_profile = Some("planner".into());
        reduce(
            &mut chosen,
            Action::DefaultAgentLoaded(Some("build".into())),
        );
        assert_eq!(
            chosen.draft_profile.as_deref(),
            Some("planner"),
            "a choice is kept"
        );

        let mut older = connected();
        reduce(&mut older, Action::DefaultAgentLoaded(None));
        assert_eq!(older.draft_profile, None, "an older daemon names none");
    }

    /// `Alt+1`… answer the open conversation's waiting prompt as its buttons
    /// would; nothing waits, nothing is sent (I-049 G7).
    #[test]
    fn alt_digits_answer_the_waiting_prompt() {
        let mut model = running_thread();
        assert!(model.prompt_answer_action(0).is_none(), "nothing waits yet");
        event(
            &mut model,
            ChatAgentEvent::ConfirmRequest {
                id: "call-1".into(),
                name: "write_file".into(),
                details: "notes.txt".into(),
            },
        );

        assert!(
            matches!(
                model.prompt_answer_action(0),
                Some(Action::AnswerConfirm { ref confirmation_id, action: ChatConfirmationAction::AllowOnce })
                    if confirmation_id == "call-1"
            ),
            "the first answer allows once"
        );
        assert!(model.prompt_answer_action(9).is_none(), "no such answer");
        let answer = model.prompt_answer_action(0).unwrap();
        let effects = reduce(&mut model, answer);
        assert!(
            effects
                .iter()
                .any(|effect| matches!(effect, Effect::AnswerConfirm { .. })),
            "{effects:?}"
        );
        assert!(model.prompt_answer_action(0).is_none(), "answered once");
    }

    /// `Alt+Up`/`Alt+Down` move through the sidebar, and `Ctrl+G` opens the
    /// open conversation's graph or every one's (I-049 G7).
    #[test]
    fn keys_move_through_conversations_and_open_the_graph() {
        let mut model = connected();
        assert_eq!(model.adjacent_conversation(1), None, "no conversations");
        assert_eq!(model.graph_target(), Nav::Graph(GraphScope::All));
        listed(
            &mut model,
            vec![summary("a", None), summary("b", None), summary("c", None)],
        );

        assert_eq!(
            model.adjacent_conversation(1).as_deref(),
            Some("a"),
            "from none, the first"
        );
        reduce(&mut model, Action::Navigate(Nav::Chat(Some("b".into()))));
        assert_eq!(model.adjacent_conversation(1).as_deref(), Some("c"));
        assert_eq!(model.adjacent_conversation(-1).as_deref(), Some("a"));
        reduce(&mut model, Action::Navigate(Nav::Chat(Some("c".into()))));
        assert_eq!(
            model.adjacent_conversation(1).as_deref(),
            Some("c"),
            "clamped at the end"
        );

        let expected = session_scope("c").map_or(Nav::Graph(GraphScope::All), Nav::Graph);
        assert_eq!(model.graph_target(), expected);
    }

    #[test]
    fn a_prompt_settled_elsewhere_closes_and_says_by_whom() {
        let cases = [
            (
                Some(ChatConfirmationAction::AllowOnce),
                Some("client-4"),
                ConfirmState::Answered("write_file allowed by client-4".into()),
            ),
            (
                Some(ChatConfirmationAction::Deny),
                Some("automation"),
                ConfirmState::Answered("write_file denied by automation".into()),
            ),
            (
                None,
                None,
                ConfirmState::Answered(
                    "the write_file prompt expired unanswered; the call was denied".into(),
                ),
            ),
        ];
        for (answer, by, expected) in cases {
            let mut model = running_thread();
            event(
                &mut model,
                ChatAgentEvent::ConfirmRequest {
                    id: "call-1".into(),
                    name: "write_file".into(),
                    details: "notes.txt".into(),
                },
            );
            event(
                &mut model,
                ChatAgentEvent::PromptResolved {
                    id: "call-1".into(),
                    name: "write_file".into(),
                    answer,
                    by_client: by.map(str::to_owned),
                },
            );
            let state = thread(&model).items.iter().find_map(|item| match item {
                TranscriptItem::Confirm { state, .. } => Some(state.clone()),
                _ => None,
            });
            assert_eq!(state, Some(expected));
        }
    }

    #[test]
    fn a_conversation_opened_mid_turn_follows_that_turn() {
        let mut model = connected();
        listed(&mut model, vec![summary("c1", None)]);
        reduce(&mut model, Action::Navigate(Nav::Chat(Some("c1".into()))));

        let effects = reduce(
            &mut model,
            Action::ConversationLoaded {
                thread_id: "c1".into(),
                result: Ok(stored("c1", koteli_protocol::SessionOutcome::Running)),
            },
        );

        assert!(
            matches!(effects.as_slice(), [Effect::FollowLatest(id)] if id == "c1"),
            "{effects:?}"
        );
        assert!(model.thread("c1").unwrap().is_busy());
    }

    fn question(model: &mut GuiModel) {
        event(
            model,
            ChatAgentEvent::Prompt {
                id: "ask_human-task-1-1".into(),
                kind: koteli_protocol::PromptKind::WorkerQuestion {
                    task_id: "task-1".into(),
                },
                title: "A worker asks a question".into(),
                details: "seconds or milliseconds?".into(),
                answers: vec![PromptAnswer::AllowOnce, PromptAnswer::Deny],
                accepts_text: true,
            },
        );
    }

    /// T-510: a daemon before 0.2.0-rc.4 offers "Allow in this directory",
    /// which allowed the one call only.
    #[test]
    fn an_older_daemons_answer_for_the_directory_is_not_offered() {
        let mut model = running_thread();
        event(
            &mut model,
            ChatAgentEvent::Prompt {
                id: "call-1".into(),
                kind: koteli_protocol::PromptKind::ToolPermission {
                    tool: "bash".into(),
                },
                title: "Allow bash?".into(),
                details: "ls".into(),
                answers: vec![
                    PromptAnswer::AllowOnce,
                    PromptAnswer::AllowSession,
                    PromptAnswer::AllowDir,
                    PromptAnswer::Deny,
                ],
                accepts_text: true,
            },
        );

        let Some(TranscriptItem::Confirm { answers, .. }) = thread(&model).items.last() else {
            panic!("no prompt card");
        };
        assert_eq!(
            answers,
            &[
                PromptAnswer::AllowOnce,
                PromptAnswer::AllowSession,
                PromptAnswer::Deny
            ]
        );
    }

    #[test]
    fn a_typed_prompt_offers_its_own_answers() {
        let mut model = running_thread();
        question(&mut model);

        let card = thread(&model).items.last().cloned();
        let Some(TranscriptItem::Confirm {
            name,
            answers,
            accepts_text,
            state,
            ..
        }) = card
        else {
            panic!("a card, got {card:?}");
        };
        assert_eq!(name, "A worker asks a question");
        assert_eq!(answers, [PromptAnswer::AllowOnce, PromptAnswer::Deny]);
        assert!(accepts_text);
        assert_eq!(state, ConfirmState::Pending);
        assert_eq!(
            answers.iter().map(|a| answer_label(*a)).collect::<Vec<_>>(),
            ["Allow once", "Deny"]
        );
    }

    #[test]
    fn the_composer_answers_an_open_question_in_text() {
        let mut model = running_thread();
        question(&mut model);

        let effects = reduce(
            &mut model,
            Action::SendPrompt {
                text: "  seconds  ".into(),
                new_thread_id: "unused".into(),
            },
        );

        let [
            Effect::AnswerConfirm {
                confirmation_id,
                action,
                ..
            },
        ] = effects.as_slice()
        else {
            panic!("the text answers the question, got {effects:?}");
        };
        assert_eq!(confirmation_id, "ask_human-task-1-1");
        assert_eq!(
            action,
            &ChatConfirmationAction::AskAgent {
                message: "seconds".into()
            }
        );
        assert!(
            thread(&model).open_text_prompt().is_none(),
            "no longer open"
        );
        assert_eq!(model.threads.len(), 1, "no new thread");
    }

    #[test]
    fn an_older_daemons_prompt_keeps_its_buttons_and_takes_no_text() {
        let mut model = running_thread();
        event(
            &mut model,
            ChatAgentEvent::ConfirmRequest {
                id: "call-1".into(),
                name: "write_file".into(),
                details: "notes.txt".into(),
            },
        );
        let Some(TranscriptItem::Confirm {
            answers,
            accepts_text,
            ..
        }) = thread(&model).items.last().cloned()
        else {
            panic!("a card");
        };
        assert_eq!(
            answers,
            [
                PromptAnswer::AllowOnce,
                PromptAnswer::AllowSession,
                PromptAnswer::Deny
            ]
        );
        assert!(!accepts_text);

        let effects = reduce(
            &mut model,
            Action::SendPrompt {
                text: "hello".into(),
                new_thread_id: "unused".into(),
            },
        );
        assert!(effects.is_empty(), "the turn is busy: {effects:?}");
    }

    #[test]
    fn another_clients_bubble_names_it() {
        assert_eq!(user_bubble_text("hi", None), "hi");
        assert_eq!(user_bubble_text("hi", Some("client-4")), "client-4 · hi");
    }

    fn frame(event: Event) -> Action {
        Action::EventReceived(EventFrame {
            subscription_id: 1,
            cursor: 0,
            event: koteli_shared::event::EventRecord {
                id: koteli_shared::id::EventId::new(),
                timestamp: "2026-10-26T01:02:03Z".parse().unwrap(),
                agent_id: None,
                event,
                reasoning: None,
                parent_id: None,
            },
        })
    }

    fn spawned(task: TaskId) -> (koteli_shared::id::AgentId, Action) {
        let id = koteli_shared::id::AgentId::new();
        let action = frame(Event::AgentNodeSpawned {
            id,
            parent_id: None,
            label: "implement".into(),
            task_id: task,
        });
        (id, action)
    }

    fn task_in(task: TaskId, session: &str) -> TaskSummary {
        TaskSummary {
            id: format!("task-{task}"),
            description: "tidy both files".into(),
            kind: "implement".into(),
            state: "Running".into(),
            created_at: "2026-10-26T01:00:00Z".into(),
            session: Some(session.into()),
            parent_id: None,
            ..Default::default()
        }
    }

    #[test]
    fn events_build_the_graph_even_without_the_event_log() {
        let mut model = connected();
        assert!(!model.show_terminal);
        let task = TaskId::new();
        let (id, action) = spawned(task);

        reduce(&mut model, action);
        reduce(
            &mut model,
            frame(Event::AgentNodeThinking {
                id,
                task_id: task,
                step: "reading the tests".into(),
            }),
        );

        let node = model.graph.node(&id.to_string()).unwrap();
        assert_eq!(node.latest_line(), Some("reading the tests"));
        assert!(model.recent_events(10).is_empty());
    }

    #[test]
    fn task_events_refresh_the_task_list_one_at_a_time() {
        let mut model = connected();
        let task = TaskId::new();

        let first = reduce(&mut model, frame(Event::TaskCreated(task)));
        assert!(matches!(first.as_slice(), [Effect::RefreshTasks]));
        // A burst while the refresh runs asks for one more, once.
        assert!(reduce(&mut model, frame(Event::TaskStarted(task))).is_empty());
        assert!(reduce(&mut model, frame(Event::TaskStarted(task))).is_empty());

        let session = Uuid::now_v7().to_string();
        let again = reduce(
            &mut model,
            Action::TasksLoaded(Ok(vec![task_in(task, &session)])),
        );
        assert!(matches!(again.as_slice(), [Effect::RefreshTasks]));
        assert_eq!(model.graph.sessions[0].session, session);
        assert!(reduce(&mut model, Action::TasksLoaded(Ok(Vec::new()))).is_empty());

        // A disconnect forgets the refresh it was waiting for.
        reduce(&mut model, frame(Event::TaskCreated(task)));
        reduce(&mut model, Action::EventStreamClosed("closed".into()));
        model.connection = ConnectionStatus::Connected;
        let after = reduce(&mut model, frame(Event::TaskCreated(task)));
        assert!(matches!(after.as_slice(), [Effect::RefreshTasks]));
    }

    /// A chat another client runs is listed, and its root follows its turn,
    /// from the daemon's turn events alone.
    #[test]
    fn turn_events_list_a_session_and_drive_its_root() {
        let mut model = connected();
        let session = Uuid::now_v7().to_string();

        let effects = reduce(
            &mut model,
            frame(Event::ChatTurnStarted {
                session: session.clone(),
                turn_id: "turn".into(),
            }),
        );
        assert!(effects.is_empty(), "a turn does not refresh the task list");
        assert_eq!(model.graph.sessions[0].session, session);
        assert_eq!(
            model.graph.sessions[0].state(),
            koteli_graph::RootState::TurnRunning
        );

        reduce(
            &mut model,
            frame(Event::ChatTurnEnded {
                session: session.clone(),
                turn_id: "turn".into(),
                outcome: koteli_shared::event::ChatTurnOutcome::Failed,
            }),
        );
        assert_eq!(
            model.graph.sessions[0].state(),
            koteli_graph::RootState::TurnFailed
        );
    }

    #[test]
    fn connecting_again_rebuilds_the_graph_from_the_replay() {
        let mut model = connected();
        let task = TaskId::new();
        let (_, action) = spawned(task);
        reduce(&mut model, action);
        let session = Uuid::now_v7().to_string();

        reduce(
            &mut model,
            Action::Connected {
                endpoint: DaemonEndpoint::loopback(42137),
                tasks: vec![task_in(task, &session)],
                graph: None,
                profiles: Ok(Vec::new()),
            },
        );

        assert!(model.graph.nodes.is_empty());
        assert_eq!(model.graph.sessions.len(), 1);
    }

    #[test]
    fn a_graph_from_the_daemons_snapshot_loads_an_agents_history_when_its_pane_opens() {
        let (task, agent) = (TaskId::new(), koteli_shared::id::AgentId::new());
        let mut daemon = AgentGraph::new();
        daemon.add_node(agent, None, "implement", &task.to_string());
        daemon.add_message(
            agent,
            koteli_shared::event::AgentMessageRole::Task,
            "edit src/lib.rs",
        );
        let mut model = connected();
        reduce(
            &mut model,
            Action::Connected {
                endpoint: DaemonEndpoint::loopback(42137),
                tasks: Vec::new(),
                graph: Some(Box::new(daemon.snapshot(4, true))),
                profiles: Ok(Vec::new()),
            },
        );
        let id = agent.to_string();
        assert!(model.graph.node(&id).unwrap().history_partial());

        reduce(&mut model, Action::Navigate(Nav::Graph(GraphScope::All)));
        model.graph_selected = Some(id.clone());
        let effects = reduce(
            &mut model,
            Action::GraphOpenSelected {
                viewport: (800., 600.),
            },
        );
        assert!(
            matches!(effects.as_slice(), [Effect::LoadAgentHistory(asked)] if *asked == agent),
            "{effects:?}"
        );

        let thought = |step: &str| Event::AgentNodeThinking {
            id: agent,
            task_id: task,
            step: step.into(),
        };
        daemon.add_thinking_step(agent, "reading");
        let detail = daemon.node_detail(&id, 6).unwrap();
        reduce(&mut model, Action::AgentHistoryLoaded(Ok(Box::new(detail))));
        let at = |cursor: u64, event: Event| match frame(event) {
            Action::EventReceived(frame) => Action::EventReceived(EventFrame { cursor, ..frame }),
            _ => unreachable!(),
        };
        reduce(&mut model, at(5, thought("reading")));
        reduce(&mut model, at(6, thought("editing")));

        let node = model.graph.node(&id).unwrap();
        assert!(!node.history_partial());
        assert_eq!(node.thinking_steps, ["reading", "editing"]);
        assert_eq!(node.title(), "edit src/lib.rs");

        reduce(
            &mut model,
            Action::AgentHistoryLoaded(Err("the daemon's graph is behind".into())),
        );
        assert!(model.operation_error.unwrap().contains("behind"));
    }

    #[test]
    fn the_graph_canvas_opens_panes_moves_cards_and_relayouts() {
        let mut model = connected();
        let task = TaskId::new();
        let (id, action) = spawned(task);
        reduce(&mut model, action);
        let id = id.to_string();
        reduce(&mut model, Action::Navigate(Nav::Graph(GraphScope::All)));
        let card = model
            .graph_layout(GraphScope::All)
            .card(&id)
            .unwrap()
            .clone();

        reduce(&mut model, Action::GraphPress((card.x + 5., card.y + 5.)));
        reduce(&mut model, Action::GraphRelease);
        assert_eq!(model.graph_pane.as_deref(), Some(id.as_str()));

        reduce(&mut model, Action::GraphPress((card.x + 5., card.y + 5.)));
        reduce(&mut model, Action::GraphDrag((card.x + 105., card.y + 5.)));
        reduce(&mut model, Action::GraphRelease);
        let moved = model.graph_layout(GraphScope::All);
        assert_eq!(moved.card(&id).unwrap().x, card.x + 100.);
        // Each view keeps its own canvas.
        let task_view = GraphScope::Task(task);
        assert_eq!(model.graph_layout(task_view).card(&id).unwrap().x, card.x);

        reduce(&mut model, Action::GraphScroll((0., -40.)));
        assert_eq!(model.canvas(GraphScope::All).unwrap().offset, (0., 40.));
        reduce(&mut model, Action::GraphRelayout);
        assert_eq!(
            model.graph_layout(GraphScope::All).card(&id).unwrap().x,
            card.x
        );

        reduce(&mut model, Action::CloseGraphPane);
        assert_eq!(model.graph_pane, None);
        reduce(&mut model, Action::GraphPress((card.x + 5., card.y + 5.)));
        reduce(&mut model, Action::GraphRelease);
        reduce(&mut model, Action::Navigate(Nav::TaskList));
        assert_eq!(model.graph_pane, None);
    }

    #[test]
    fn a_pane_closes_when_its_agent_leaves_the_graph() {
        let mut model = connected();
        let task = TaskId::new();
        let (first, action) = spawned(task);
        reduce(&mut model, action);
        model.graph_pane = Some(first.to_string());

        for _ in 0..koteli_graph::MAX_GRAPH_NODES {
            reduce(&mut model, spawned(task).1);
        }

        assert!(model.graph.node(&first.to_string()).is_none());
        assert_eq!(model.graph_pane, None);
    }

    #[test]
    fn a_thread_turn_stops_from_its_graph_and_threads_name_their_session() {
        let mut model = running_thread();
        reduce(&mut model, Action::Navigate(Nav::Graph(GraphScope::All)));
        // The current-thread stop does nothing off the thread.
        assert!(reduce(&mut model, Action::StopTurn).is_empty());

        let effects = reduce(&mut model, Action::StopThreadTurn("t1".into()));
        assert!(matches!(
            effects.as_slice(),
            [Effect::CancelTurn { conversation_id }] if conversation_id == "t1"
        ));
        assert!(matches!(thread(&model).turn, TurnPhase::Stopping { .. }));

        let session = Uuid::now_v7();
        assert_eq!(
            session_scope(&session.to_string()),
            Some(GraphScope::Session(session))
        );
        assert_eq!(session_scope("gui-1-2-3"), None);
    }

    #[test]
    fn keys_select_open_move_and_collapse_cards() {
        let mut model = connected();
        let task = TaskId::new();
        let (first, action) = spawned(task);
        reduce(&mut model, action);
        let (second, action) = spawned(task);
        reduce(&mut model, action);
        let (first, second) = (first.to_string(), second.to_string());
        reduce(&mut model, Action::Navigate(Nav::Graph(GraphScope::All)));
        let viewport = (2000., 2000.);
        let step = |model: &mut GuiModel, forward| {
            reduce(model, Action::GraphStep { forward, viewport });
            model.graph_selected.clone()
        };

        // Tab walks the cards in layout order and wraps; nothing opens.
        assert_eq!(step(&mut model, true).as_ref(), Some(&first));
        assert_eq!(step(&mut model, true).as_ref(), Some(&second));
        assert_eq!(step(&mut model, true).as_ref(), Some(&first));
        assert_eq!(step(&mut model, false).as_ref(), Some(&second));
        assert_eq!(model.graph_pane, None);

        // Enter opens it; Escape closes the pane, then drops the selection.
        reduce(&mut model, Action::GraphOpenSelected { viewport });
        assert_eq!(model.graph_pane.as_ref(), Some(&second));
        reduce(&mut model, Action::GraphEscape);
        assert_eq!(model.graph_pane, None);
        assert_eq!(model.graph_selected.as_ref(), Some(&second));

        let before = model.graph_layout(GraphScope::All).card(&second).cloned();
        let before = before.unwrap();
        reduce(&mut model, Action::GraphMoveSelected((16., -64.)));
        reduce(&mut model, Action::GraphToggleCollapse);
        let after = model.graph_layout(GraphScope::All).card(&second).cloned();
        let after = after.unwrap();
        assert_eq!((after.x, after.y), (before.x + 16., before.y - 64.));
        assert_eq!(after.height, crate::graph::COLLAPSED_HEIGHT);

        // A click on a card's toggle collapses it without opening it.
        let card = model.graph_layout(GraphScope::All).card(&first).cloned();
        let card = card.unwrap();
        let toggle = (card.x + crate::graph::CARD_WIDTH - 20., card.y + 20.);
        reduce(&mut model, Action::GraphPress(toggle));
        reduce(&mut model, Action::GraphRelease);
        assert_eq!(model.graph_pane, None);
        assert_eq!(model.graph_selected.as_ref(), Some(&first));
        let short = model.graph_layout(GraphScope::All).card(&first).cloned();
        assert_eq!(short.unwrap().height, crate::graph::COLLAPSED_HEIGHT);

        reduce(&mut model, Action::GraphEscape);
        assert_eq!(model.graph_selected, None);
        // Keys need a selection.
        reduce(&mut model, Action::GraphOpenSelected { viewport });
        assert_eq!(model.graph_pane, None);
    }

    #[test]
    fn the_pane_steers_its_worker_only_as_the_worker_allows() {
        use koteli_shared::event::{AgentMessageRole, ApprovalState};

        let mut model = connected();
        let task = TaskId::new();
        let (id, action) = spawned(task);
        reduce(&mut model, action);
        let steer_of = |effects: Vec<Effect>| match effects.as_slice() {
            [Effect::SteerAgent { agent_id, steer }] if *agent_id == id => Some(steer.clone()),
            [] => None,
            other => panic!("unexpected effects: {other:?}"),
        };
        // No pane, no steering.
        assert_eq!(
            steer_of(reduce(&mut model, Action::Steer(SteerRequest::Interrupt))),
            None
        );

        model.graph_pane = Some(id.to_string());
        // A coordinator (no task message yet) cannot be steered.
        assert_eq!(
            steer_of(reduce(&mut model, Action::Steer(SteerRequest::Interrupt))),
            None
        );
        reduce(
            &mut model,
            frame(Event::AgentNodeMessage {
                id,
                task_id: task,
                role: AgentMessageRole::Task,
                content: "task: tidy".into(),
            }),
        );

        assert_eq!(
            steer_of(reduce(&mut model, Action::Steer(SteerRequest::Interrupt))),
            Some(AgentSteer::Interrupt)
        );
        assert!(model.sent_steer().is_some());
        // Release is for a worker that waits; it is running.
        assert_eq!(
            steer_of(reduce(&mut model, Action::Steer(SteerRequest::Release))),
            None
        );
        reduce(
            &mut model,
            frame(Event::AgentNodeControl {
                id,
                task_id: task,
                mode: AgentControlMode::Paused,
            }),
        );
        // The worker reported its new mode, so the note goes.
        assert_eq!(model.sent_steer(), None);
        assert_eq!(
            steer_of(reduce(&mut model, Action::Steer(SteerRequest::Interrupt))),
            None
        );
        assert_eq!(
            steer_of(reduce(
                &mut model,
                Action::Steer(SteerRequest::Ask(" ".into()))
            )),
            None
        );
        assert_eq!(
            steer_of(reduce(
                &mut model,
                Action::Steer(SteerRequest::Ask(" go on \n".into()))
            )),
            Some(AgentSteer::Ask {
                text: "go on".into()
            })
        );

        // Decisions need a waiting call, and a blank reason is none.
        assert_eq!(
            steer_of(reduce(&mut model, Action::Steer(SteerRequest::Approve))),
            None
        );
        reduce(
            &mut model,
            frame(Event::AgentNodeApproval {
                id,
                task_id: task,
                call_id: "call-1".into(),
                tool: "write_file".into(),
                args: "{}".into(),
                state: ApprovalState::Pending,
            }),
        );
        assert_eq!(
            steer_of(reduce(&mut model, Action::Steer(SteerRequest::Approve))),
            Some(AgentSteer::Approve {
                call_id: "call-1".into()
            })
        );
        assert_eq!(
            steer_of(reduce(
                &mut model,
                Action::Steer(SteerRequest::Deny(Some("  ".into())))
            )),
            Some(AgentSteer::Deny {
                call_id: "call-1".into(),
                reason: None
            })
        );

        // A failed send says so and drops the note.
        reduce(&mut model, Action::Steer(SteerRequest::TakeControl));
        assert!(model.graph_sent.is_some());
        reduce(&mut model, Action::SteerFinished(Err("gone".into())));
        assert_eq!(model.graph_sent, None);
        assert!(model.operation_error.as_deref().unwrap().contains("gone"));

        // A finished worker takes nothing.
        reduce(&mut model, frame(Event::TaskCompleted(task, Ok(()))));
        assert_eq!(
            steer_of(reduce(&mut model, Action::Steer(SteerRequest::Approve))),
            None
        );
    }
}
