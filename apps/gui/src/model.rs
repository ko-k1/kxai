//! Pure GUI state and its reducer.
//!
//! WHY: every daemon interaction is an [`Effect`] the app executes, so the
//! whole interaction model — threads, agent turns, approvals, tasks — is
//! testable without GPUI, a runtime, or a daemon.

use std::collections::VecDeque;
use std::path::PathBuf;

use koteli_protocol::{
    ChatAgentEvent, ChatAgentStartParams, ChatConfirmationAction, ChatFailedTurn, ChatMessage,
    DaemonEndpoint, EventFrame, TaskSummary,
};
use koteli_shared::context::ContextManifest;
use koteli_shared::event::Event;
use koteli_shared::id::TaskId;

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

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Nav {
    /// A conversation thread, or the empty draft thread when `None`.
    Chat(Option<ThreadId>),
    TaskList,
    TaskDetail(TaskId),
    SubmitTask,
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
    Endpoint(DaemonEndpoint),
    EndpointFile(PathBuf),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SubmitNotice {
    pub is_error: bool,
    pub message: String,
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
}

impl Thread {
    fn new(id: ThreadId, first_prompt: &str) -> Self {
        Self {
            id,
            title: thread_title(first_prompt),
            items: Vec::new(),
            turn: TurnPhase::Idle,
            tokens: 0,
            context_percent: None,
            history: Vec::new(),
            failed_turn: None,
            previous_manifest: None,
        }
    }

    pub fn is_busy(&self) -> bool {
        self.turn != TurnPhase::Idle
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
        if awaiting {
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

    fn session_id(&self) -> Option<&str> {
        match &self.turn {
            TurnPhase::Running { session_id } => Some(session_id),
            TurnPhase::Stopping { session_id } => session_id.as_deref(),
            TurnPhase::Idle | TurnPhase::Starting => None,
        }
    }

    fn start_params(&self, messages: Vec<ChatMessage>, retry: Option<ChatFailedTurn>) -> Effect {
        Effect::StartAgentTurn {
            thread_id: self.id.clone(),
            params: Box::new(ChatAgentStartParams {
                conversation_id: self.id.clone(),
                // WHY: a relative root resolves against the daemon's project
                // root, so the GUI never needs to know the absolute path.
                root: ".".into(),
                history: self.history.clone(),
                messages,
                retry,
                previous_manifest: self.previous_manifest.clone(),
                profile: None,
                system_prompt: None,
                allow_destructive: false,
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
            ChatAgentEvent::ToolProgress { text, .. } => {
                let running = self.items.iter_mut().rev().find(|item| {
                    matches!(
                        item,
                        TranscriptItem::Tool {
                            state: ToolState::Running,
                            ..
                        }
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
            ChatAgentEvent::ConfirmRequest { id, name, details } => {
                self.items.push(TranscriptItem::Confirm {
                    id,
                    name,
                    details,
                    state: ConfirmState::Pending,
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

#[derive(Debug)]
pub enum Action {
    RequestConnect(ConnectionTarget),
    Connected {
        endpoint: DaemonEndpoint,
        tasks: Vec<TaskSummary>,
    },
    ConnectionFailed(String),
    EventStreamClosed(String),
    EventReceived(EventFrame),
    RequestRefresh,
    TasksLoaded(Result<Vec<TaskSummary>, String>),
    RequestSubmit {
        description: String,
        targets: String,
    },
    SubmitFinished(Result<(), String>),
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
    ClearSubmitNotice,
    /// Send a prompt on the current thread. `new_thread_id` names the thread
    /// to create when the draft thread is current.
    SendPrompt {
        text: String,
        new_thread_id: ThreadId,
    },
    /// Replay the current thread's failed turn.
    RetryTurn,
    /// Cancel the current thread's turn.
    StopTurn,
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
}

/// Not `PartialEq`: `ChatAgentStartParams` carries free-form JSON.
#[derive(Clone, Debug)]
pub enum Effect {
    Connect(ConnectionTarget),
    RefreshTasks,
    SubmitTask {
        description: String,
        targets: Vec<String>,
    },
    CancelTask(TaskId),
    RetryTask(TaskId),
    ScheduleSubmitNoticeClear,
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
}

pub struct GuiModel {
    pub nav: Nav,
    pub connection: ConnectionStatus,
    pub active_endpoint: Option<DaemonEndpoint>,
    pub connection_error: Option<String>,
    pub operation_error: Option<String>,
    pub tasks: Vec<TaskSummary>,
    /// Newest first.
    pub threads: Vec<Thread>,
    events: VecDeque<String>,
    pub show_terminal: bool,
    pub submitting: bool,
    pub submit_notice: Option<SubmitNotice>,
    thinking_buffer: Option<String>,
    think_event_index: Option<usize>,
    pub showing_manual_dialog: bool,
}

impl GuiModel {
    pub fn new(show_terminal: bool) -> Self {
        Self {
            nav: Nav::Chat(None),
            connection: ConnectionStatus::Disconnected,
            active_endpoint: None,
            connection_error: None,
            operation_error: None,
            tasks: Vec::new(),
            threads: Vec::new(),
            events: VecDeque::with_capacity(EVENT_HISTORY_CAPACITY),
            show_terminal,
            submitting: false,
            submit_notice: None,
            thinking_buffer: None,
            think_event_index: None,
            showing_manual_dialog: false,
        }
    }

    pub fn is_connected(&self) -> bool {
        self.connection == ConnectionStatus::Connected
    }

    pub fn is_connecting(&self) -> bool {
        self.connection == ConnectionStatus::Connecting
    }

    pub fn current_task(&self) -> Option<&TaskSummary> {
        match &self.nav {
            Nav::TaskDetail(task_id) => {
                let id = task_id.to_string();
                self.tasks.iter().find(|task| task.id == id)
            }
            Nav::Chat(_) | Nav::TaskList | Nav::SubmitTask => None,
        }
    }

    pub fn current_thread(&self) -> Option<&Thread> {
        match &self.nav {
            Nav::Chat(Some(id)) => self.thread(id),
            _ => None,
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
    match action {
        Action::RequestConnect(target) => {
            model.connection = ConnectionStatus::Connecting;
            model.active_endpoint = None;
            model.connection_error = None;
            model.operation_error = None;
            vec![Effect::Connect(target)]
        }
        Action::Connected { endpoint, tasks } => {
            model.connection = ConnectionStatus::Connected;
            model.active_endpoint = Some(endpoint);
            model.connection_error = None;
            model.tasks = tasks;
            model.showing_manual_dialog = false;
            Vec::new()
        }
        Action::ConnectionFailed(error) | Action::EventStreamClosed(error) => {
            model.connection = ConnectionStatus::Disconnected;
            model.active_endpoint = None;
            model.connection_error = Some(error);
            Vec::new()
        }
        Action::EventReceived(frame) => {
            model.apply_event(frame);
            Vec::new()
        }
        Action::RequestRefresh => {
            if model.is_connected() {
                model.operation_error = None;
                vec![Effect::RefreshTasks]
            } else {
                model.operation_error = Some("Cannot refresh tasks while disconnected.".into());
                Vec::new()
            }
        }
        Action::TasksLoaded(result) => {
            match result {
                Ok(tasks) => {
                    model.tasks = tasks;
                    model.operation_error = None;
                }
                Err(error) => model.operation_error = Some(format!("Refresh failed: {error}")),
            }
            Vec::new()
        }
        Action::RequestSubmit {
            description,
            targets,
        } => {
            if model.submitting {
                return Vec::new();
            }
            if !model.is_connected() {
                model.submit_notice = Some(SubmitNotice {
                    is_error: true,
                    message: "Submit failed: daemon is disconnected".into(),
                });
                return Vec::new();
            }
            let description = description.trim().to_string();
            if description.is_empty() {
                model.submit_notice = Some(SubmitNotice {
                    is_error: true,
                    message: "Description is required.".into(),
                });
                return Vec::new();
            }
            let targets = targets
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(str::to_owned)
                .collect();
            model.submitting = true;
            model.submit_notice = None;
            model.operation_error = None;
            vec![Effect::SubmitTask {
                description,
                targets,
            }]
        }
        Action::SubmitFinished(result) => {
            model.submitting = false;
            match result {
                Ok(()) => {
                    model.submit_notice = Some(SubmitNotice {
                        is_error: false,
                        message: "Task submitted successfully".into(),
                    });
                    vec![Effect::RefreshTasks, Effect::ScheduleSubmitNoticeClear]
                }
                Err(error) => {
                    model.submit_notice = Some(SubmitNotice {
                        is_error: true,
                        message: format!("Submit failed: {error}"),
                    });
                    Vec::new()
                }
            }
        }
        Action::RequestCancel(task_id) => {
            if model.is_connected() {
                model.operation_error = None;
                vec![Effect::CancelTask(task_id)]
            } else {
                model.operation_error = Some("Cannot cancel a task while disconnected.".into());
                Vec::new()
            }
        }
        Action::CancelFinished(result) => {
            match result {
                Ok(()) => {
                    model.nav = Nav::TaskList;
                    return vec![Effect::RefreshTasks];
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
                model.operation_error = Some("Cannot retry a task while disconnected.".into());
                Vec::new()
            }
        }
        Action::RetryFinished(result) => {
            match result {
                Ok(()) => {
                    model.nav = Nav::TaskList;
                    return vec![Effect::RefreshTasks];
                }
                Err(error) => model.operation_error = Some(format!("Retry failed: {error}")),
            }
            Vec::new()
        }
        Action::Navigate(nav) => {
            model.nav = nav;
            model.operation_error = None;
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
        Action::ClearSubmitNotice => {
            model.submit_notice = None;
            Vec::new()
        }
        Action::SendPrompt {
            text,
            new_thread_id,
        } => send_prompt(model, text, new_thread_id),
        Action::RetryTurn => {
            if !model.is_connected() {
                model.operation_error = Some("Cannot retry while disconnected.".into());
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
        Action::StopTurn => {
            let Some(thread) = model.current_thread_mut() else {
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
            if let Some(thread) = model.thread_mut(&thread_id) {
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
    }
}

fn send_prompt(model: &mut GuiModel, text: String, new_thread_id: ThreadId) -> Vec<Effect> {
    let text = text.trim().to_string();
    if text.is_empty() {
        return Vec::new();
    }
    if !model.is_connected() {
        model.operation_error = Some("Cannot send while the daemon is disconnected.".into());
        return Vec::new();
    }
    let thread_id = match &model.nav {
        Nav::Chat(Some(id)) if model.thread(id).is_some() => id.clone(),
        _ => {
            model
                .threads
                .insert(0, Thread::new(new_thread_id.clone(), &text));
            model.nav = Nav::Chat(Some(new_thread_id.clone()));
            new_thread_id
        }
    };
    if model.thread(&thread_id).is_some_and(Thread::is_busy) {
        model.operation_error = Some("Wait for the current turn to finish or stop it.".into());
        return Vec::new();
    }
    model.operation_error = None;
    let Some(thread) = model.thread_mut(&thread_id) else {
        return Vec::new();
    };
    thread
        .items
        .push(TranscriptItem::User { text: text.clone() });
    thread.failed_turn = None;
    thread.turn = TurnPhase::Starting;
    vec![thread.start_params(vec![ChatMessage::user(text)], None)]
}

/// The label an answered confirmation shows.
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
    use koteli_protocol::ChatFailure;
    use koteli_shared::error::LLMError;

    use super::*;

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

    #[test]
    fn submit_uses_trimmed_input_and_requires_the_active_connection() {
        let mut model = connected();

        let effects = reduce(
            &mut model,
            Action::RequestSubmit {
                description: "  refactor GUI  ".into(),
                targets: " app.rs \n\n views.rs\n".into(),
            },
        );
        assert!(matches!(
            effects.as_slice(),
            [Effect::SubmitTask { description, targets }]
                if description == "refactor GUI" && targets == &["app.rs", "views.rs"]
        ));
        assert!(model.submitting);

        let mut offline = GuiModel::default();
        assert!(
            reduce(
                &mut offline,
                Action::RequestSubmit {
                    description: "task".into(),
                    targets: String::new(),
                },
            )
            .is_empty()
        );
        assert!(offline.submit_notice.unwrap().is_error);
    }

    #[test]
    fn submit_failure_and_stream_disconnect_are_model_state() {
        let mut model = GuiModel {
            submitting: true,
            ..connected()
        };

        reduce(
            &mut model,
            Action::SubmitFinished(Err("daemon rejected task".into())),
        );
        assert_eq!(
            model.submit_notice.as_ref().unwrap().message,
            "Submit failed: daemon rejected task"
        );

        reduce(
            &mut model,
            Action::EventStreamClosed("event stream closed".into()),
        );
        assert_eq!(model.connection, ConnectionStatus::Disconnected);
        assert_eq!(
            model.connection_error.as_deref(),
            Some("event stream closed")
        );
    }

    #[test]
    fn successful_submit_refreshes_and_schedules_the_notice_clear() {
        let mut model = GuiModel {
            submitting: true,
            ..connected()
        };

        let effects = reduce(&mut model, Action::SubmitFinished(Ok(())));
        assert!(matches!(
            effects.as_slice(),
            [Effect::RefreshTasks, Effect::ScheduleSubmitNoticeClear]
        ));
        assert_eq!(
            model.submit_notice.as_ref().unwrap().message,
            "Task submitted successfully"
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
}
