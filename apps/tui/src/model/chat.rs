use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Local, Utc};
use kxai_core::chat::{
    ChatBackend, ChatConfig, ChatEvent, ConfirmationAction, ConversationalAgent,
};
use kxai_core::tool::{ChatMessage, ChatRole, Tool};
use kxai_infrastructure::thinking::{ThinkingAnimation, ThinkingPattern};
use ratatui::{layout::Rect, style::Color, text::Line};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::session::SessionInfo;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AgentType {
    Build,
    Plan,
    Ask,
    Refactor,
}

impl AgentType {
    pub fn name(&self) -> &'static str {
        match self {
            AgentType::Build => "Build",
            AgentType::Plan => "Plan",
            AgentType::Ask => "Ask",
            AgentType::Refactor => "Refactor",
        }
    }

    pub fn color(&self) -> Color {
        match self {
            AgentType::Build => Color::Rgb(63, 185, 80),
            AgentType::Plan => Color::Rgb(95, 62, 251),
            AgentType::Ask => Color::Rgb(210, 153, 34),
            AgentType::Refactor => Color::Rgb(248, 81, 73),
        }
    }

    pub fn description(&self) -> &'static str {
        match self {
            AgentType::Build => "Build and implement features",
            AgentType::Plan => "Plan architecture and design",
            AgentType::Ask => "Ask questions (read-only)",
            AgentType::Refactor => "Debug, refactor, and fix security issues",
        }
    }

    pub fn list() -> &'static [AgentType] {
        &[
            AgentType::Build,
            AgentType::Plan,
            AgentType::Ask,
            AgentType::Refactor,
        ]
    }

    pub fn next_in_rotation(self) -> AgentType {
        let agents = Self::list();
        let idx = agents.iter().position(|agent| *agent == self).unwrap_or(0);
        agents[(idx + 1) % agents.len()]
    }

    pub fn profile_name(&self) -> &'static str {
        match self {
            AgentType::Build => "build",
            AgentType::Plan => "planner",
            AgentType::Ask => "architect",
            AgentType::Refactor => "code-reviewer",
        }
    }

    pub fn system_prompt(&self) -> &'static str {
        match self {
            AgentType::Build => {
                "\
You are kxai Build — an AI coding agent integrated with a codebase. \
You can search files, read and write code, run commands, and spawn coding tasks. \
Your goal is to implement features and make changes efficiently. \
Always explain what you are doing before using a tool. \
Wait for each tool result before proceeding."
            }
            AgentType::Plan => {
                "\
You are kxai Plan — an AI architecture and planning specialist. \
You can search files, grep code, and read files but you CANNOT make changes. \
Your role is to analyze codebases, design architectures, review plans, \
and answer questions about system design. \
Be thorough in your analysis and provide clear reasoning."
            }
            AgentType::Ask => {
                "\
You are kxai Ask — a read-only AI research assistant. \
You can search files, grep code, read files, and run shell commands, \
but you CANNOT write or modify any files. \
Answer questions about the codebase, explain code, \
and help the user understand the project. \
Cite specific code locations when relevant."
            }
            AgentType::Refactor => {
                "\
You are kxai Refactor — an AI code quality and refactoring specialist. \
You can search files, read and write code, and run commands. \
Your focus is on improving code quality: refactoring, fixing bugs, \
addressing security issues, and cleaning up technical debt. \
Always explain the problem and your approach before making changes."
            }
        }
    }

    pub fn allows_write(&self) -> bool {
        match self {
            AgentType::Build | AgentType::Refactor => true,
            AgentType::Plan | AgentType::Ask => false,
        }
    }

    pub fn allows_command(&self) -> bool {
        true
    }
}

pub struct ChatEntry {
    pub kind: ChatEntryKind,
    pub text: String,
    pub render_key: Option<u64>,
    pub cached_lines: Vec<Line<'static>>,
    pub cached_width: u16,
}

#[derive(PartialEq)]
pub enum ChatEntryKind {
    UserMessage,
    AssistantToken,
    ToolCall,
    ToolSuccess,
    ToolError,
    ResponseFooter,
    Separator,
}

#[derive(Clone, Debug)]
pub struct ChatNotification {
    pub text: String,
    pub expires_at: Instant,
}

const MAX_CHAT_NOTIFICATIONS: usize = 4;
const MIN_NOTIFICATION_MS: u64 = 3_000;
const MAX_NOTIFICATION_MS: u64 = 10_000;

pub struct ChatModel {
    pub input: String,
    pub cursor: usize,
    pub last_input_width: usize,
    pub entries: Vec<ChatEntry>,
    pub notifications: Vec<ChatNotification>,
    pub scroll: usize,
    pub auto_scroll: bool,
    pub agent_busy: bool,

    pub thinking_anim: Option<ThinkingAnimation>,
    pub slash_selection: usize,
    pub show_help: bool,
    pub help_area: Rect,
    pub show_agent_picker: bool,
    pub current_agent: AgentType,
    pub agent_picker_selection: usize,
    pub agent_picker_area: Rect,
    pub show_session_picker: bool,
    pub session_picker_selection: usize,
    pub session_search: String,
    pub session_picker_area: Rect,
    pub scrollbar_area: Rect,
    pub max_scroll: usize,

    pub messages: Vec<ChatMessage>,
    pub model_name: String,
    backend: Arc<dyn ChatBackend>,
    tools: Vec<Arc<dyn Tool>>,
    config: ChatConfig,
    input_history: Vec<String>,
    pub history_index: Option<usize>,
    pub history_saved_input: String,

    pub last_key_time: Option<Instant>,

    event_rx: mpsc::UnboundedReceiver<ChatEvent>,
    result_rx: tokio::sync::oneshot::Receiver<Vec<ChatMessage>>,
    pending_input: Option<String>,

    pub thinking_started_at: Option<Instant>,
    pub interrupt_arm_at: Option<Instant>,
    task_handle: Option<JoinHandle<()>>,
    pub last_separator_date: Option<String>,
    pub last_separator_text: Option<String>,

    pub pending_confirmation: Option<PendingConfirmation>,

    pub token_usage: u64,
    pub max_tokens: u64,
    last_seen_token_usage: u64,
    session_synced_len: usize,
    session_synced_token_usage: u64,
    pending_response_footer: Option<String>,
}

pub struct PendingConfirmation {
    pub details: String,
    pub name: String,
    pub response_tx: tokio::sync::oneshot::Sender<ConfirmationAction>,
    pub selection: usize,
    pub ask_text: String,
    pub ask_mode: bool,
    pub koteli_path: std::path::PathBuf,
}

pub struct ChatCompaction {
    pub compacted_messages: Vec<ChatMessage>,
    pub active_messages: Vec<ChatMessage>,
}

pub const SLASH_COMMANDS: &[&str] = &[
    "/help", "/agent", "/new", "/exit", "/retry", "/compact", "/cost", "/model", "/session",
    "/init",
];

impl ChatModel {
    pub fn new(
        backend: Arc<dyn ChatBackend>,
        tools: Vec<Arc<dyn Tool>>,
        config: ChatConfig,
    ) -> Self {
        let (_tx, rx) = mpsc::unbounded_channel();
        let (_done_tx, done_rx) = tokio::sync::oneshot::channel::<Vec<ChatMessage>>();

        let mut chat = Self {
            input: String::new(),
            cursor: 0,
            last_input_width: 80,
            entries: Vec::new(),
            notifications: Vec::new(),
            scroll: 0,
            auto_scroll: true,
            agent_busy: false,

            thinking_anim: None,
            slash_selection: 0,
            show_help: false,
            help_area: Rect::default(),
            show_agent_picker: false,
            current_agent: AgentType::Ask,
            agent_picker_selection: 0,
            agent_picker_area: Rect::default(),
            show_session_picker: false,
            session_picker_selection: 0,
            session_search: String::new(),
            session_picker_area: Rect::default(),
            scrollbar_area: Rect::default(),
            max_scroll: 0,
            messages: Vec::new(),
            model_name: String::new(),
            backend,
            tools,
            max_tokens: config.max_tokens,
            config,
            input_history: Vec::new(),
            history_index: None,
            history_saved_input: String::new(),
            last_key_time: None,
            event_rx: rx,
            result_rx: done_rx,
            pending_input: None,
            thinking_started_at: None,
            interrupt_arm_at: None,
            task_handle: None,
            last_separator_date: None,
            last_separator_text: None,
            pending_confirmation: None,
            token_usage: 0,
            last_seen_token_usage: 0,
            session_synced_len: 0,
            session_synced_token_usage: 0,
            pending_response_footer: None,
        };
        chat.notify_info("kxai chat - type a message and press Enter");
        chat
    }

    pub fn notification_duration_for_text(text: &str) -> Duration {
        let char_count = text.chars().count() as u64;
        let millis = 1_500u64.saturating_add(55u64.saturating_mul(char_count));
        Duration::from_millis(millis.clamp(MIN_NOTIFICATION_MS, MAX_NOTIFICATION_MS))
    }

    pub fn notify_info(&mut self, text: impl Into<String>) {
        self.notify(text);
    }

    pub fn notify_warn(&mut self, text: impl Into<String>) {
        self.notify(text);
    }

    pub fn notify_error(&mut self, text: impl Into<String>) {
        self.notify(text);
    }

    fn notify(&mut self, text: impl Into<String>) {
        self.notify_at(text, Instant::now());
    }

    fn notify_at(&mut self, text: impl Into<String>, created_at: Instant) {
        let text = text.into();
        let expires_at = created_at + Self::notification_duration_for_text(&text);
        self.prune_expired_notifications_at(created_at);
        self.notifications
            .push(ChatNotification { text, expires_at });
        let overflow = self
            .notifications
            .len()
            .saturating_sub(MAX_CHAT_NOTIFICATIONS);
        if overflow > 0 {
            self.notifications.drain(0..overflow);
        }
    }

    pub fn prune_expired_notifications(&mut self) {
        self.prune_expired_notifications_at(Instant::now());
    }

    fn prune_expired_notifications_at(&mut self, now: Instant) {
        self.notifications.retain(|notice| notice.expires_at > now);
    }

    pub fn restore_session(&mut self, messages: Vec<ChatMessage>, token_usage: u64) {
        self.messages = messages;
        self.token_usage = token_usage;
        self.last_seen_token_usage = 0;
        self.session_synced_len = self.messages.len();
        self.session_synced_token_usage = token_usage;
        self.pending_response_footer = None;
        self.input_history = self
            .messages
            .iter()
            .filter(|m| m.role == ChatRole::User)
            .map(|m| m.content.clone())
            .collect();
        self.history_index = None;
        self.history_saved_input.clear();
        self.rebuild_entries_from_messages();
    }

    pub fn start_new_session(&mut self) {
        self.reset_chat_state("Started new session.");
    }

    fn reset_chat_state(&mut self, system_message: impl Into<String>) {
        self.messages.clear();
        self.entries.clear();
        self.input.clear();
        self.cursor = 0;
        self.slash_selection = 0;
        self.show_help = false;
        self.show_agent_picker = false;
        self.show_session_picker = false;
        self.session_search.clear();
        self.scroll = 0;
        self.auto_scroll = true;
        self.max_scroll = 0;
        self.input_history.clear();
        self.history_index = None;
        self.history_saved_input.clear();
        self.last_separator_date = None;
        self.last_separator_text = None;
        self.token_usage = 0;
        self.last_seen_token_usage = 0;
        self.session_synced_len = 0;
        self.session_synced_token_usage = 0;
        self.pending_response_footer = None;
        self.pending_confirmation = None;
        self.notify_info(system_message);
        self.scroll_to_end();
    }

    pub fn pending_session_messages(&self) -> &[ChatMessage] {
        if self.session_synced_len > self.messages.len() {
            &[]
        } else {
            &self.messages[self.session_synced_len..]
        }
    }

    pub fn mark_session_messages_synced(&mut self) {
        self.session_synced_len = self.messages.len();
    }

    pub fn session_token_needs_sync(&self) -> bool {
        self.session_synced_token_usage != self.token_usage
    }

    pub fn mark_session_token_synced(&mut self) {
        self.session_synced_token_usage = self.token_usage;
    }

    pub fn reset_session_sync_tracking(&mut self) {
        self.session_synced_len = 0;
        self.session_synced_token_usage = 0;
    }

    fn rebuild_entries_from_messages(&mut self) {
        self.entries.clear();
        self.last_separator_date = None;
        self.last_separator_text = None;
        if self.messages.is_empty() {
            return;
        }

        for message in &self.messages {
            match message.role {
                ChatRole::User => self.entries.push(ChatEntry {
                    kind: ChatEntryKind::UserMessage,
                    text: message.content.clone(),
                    render_key: None,
                    cached_lines: Vec::new(),
                    cached_width: 0,
                }),
                ChatRole::Assistant => {
                    if !message.content.is_empty() {
                        self.entries.push(ChatEntry {
                            kind: ChatEntryKind::AssistantToken,
                            text: message.content.clone(),
                            render_key: None,
                            cached_lines: Vec::new(),
                            cached_width: 0,
                        });
                    }
                    for call in &message.tool_calls {
                        let args = serde_json::to_string_pretty(&call.args).unwrap_or_default();
                        self.entries.push(ChatEntry {
                            kind: ChatEntryKind::ToolCall,
                            text: format!("[{}] {args}", call.name),
                            render_key: None,
                            cached_lines: Vec::new(),
                            cached_width: 0,
                        });
                    }
                }
                ChatRole::Tool => self.entries.push(ChatEntry {
                    kind: ChatEntryKind::ToolSuccess,
                    text: message.content.clone(),
                    render_key: None,
                    cached_lines: Vec::new(),
                    cached_width: 0,
                }),
            }
        }
        self.scroll_to_end();
    }

    pub fn send(&mut self, input: String) {
        if input.is_empty() || self.agent_busy {
            return;
        }

        let now = Local::now();
        let today = now.format("%m/%d/%Y").to_string();
        let time = now.format("%H:%M").to_string();
        let sep_text = if self.last_separator_date.as_deref() != Some(&today) {
            self.last_separator_date = Some(today.clone());
            today
        } else {
            time
        };
        let sep_is_new = self.last_separator_text.as_deref() != Some(&sep_text);
        self.last_separator_text = Some(sep_text.clone());
        self.entries.push(ChatEntry {
            kind: ChatEntryKind::Separator,
            text: if sep_is_new { sep_text } else { String::new() },
            render_key: None,
            cached_lines: Vec::new(),
            cached_width: 0,
        });

        self.entries.push(ChatEntry {
            kind: ChatEntryKind::UserMessage,
            text: input.clone(),
            render_key: None,
            cached_lines: Vec::new(),
            cached_width: 0,
        });
        self.scroll_to_end();
        self.input.clear();
        self.cursor = 0;
        self.input_history.push(input.clone());
        self.history_index = None;
        self.history_saved_input.clear();

        self.messages.push(ChatMessage::user(input.clone()));
        self.pending_input = Some(input);
    }

    pub fn retry_last_input(&mut self) {
        if self.agent_busy {
            return;
        }
        let last = match self.input_history.last() {
            Some(s) => s.clone(),
            None => return,
        };
        self.send(last);
    }

    pub fn arm_interrupt(&mut self) {
        if self.agent_busy {
            self.interrupt_arm_at = Some(Instant::now());
        }
    }

    pub fn is_interrupt_armed(&self) -> bool {
        self.interrupt_arm_at
            .is_some_and(|t| t.elapsed() < Duration::from_secs(2))
    }

    pub fn interrupt(&mut self) {
        if !self.agent_busy {
            return;
        }
        if let Some(handle) = self.task_handle.take() {
            handle.abort();
        }
        let elapsed = self
            .thinking_started_at
            .map(|t| Self::format_elapsed(t.elapsed()))
            .unwrap_or_else(|| "0s".to_string());
        let model = if self.model_name.is_empty() {
            "unknown"
        } else {
            &self.model_name
        };
        self.agent_busy = false;
        self.thinking_anim = None;
        self.thinking_started_at = None;
        self.interrupt_arm_at = None;
        self.pending_input = None;
        self.pending_response_footer = None;
        self.pending_confirmation = None;
        self.entries.push(ChatEntry {
            kind: ChatEntryKind::ResponseFooter,
            text: format!(
                "{}|{}|{}|interrupted",
                self.current_agent.name(),
                model,
                elapsed,
            ),
            render_key: None,
            cached_lines: Vec::new(),
            cached_width: 0,
        });
        self.scroll_to_end();
    }

    pub fn elapsed_while_thinking(&self) -> Option<Duration> {
        self.thinking_started_at.map(|t| t.elapsed())
    }

    pub fn format_elapsed(d: Duration) -> String {
        let total_secs = d.as_secs();
        let hours = total_secs / 3600;
        let minutes = (total_secs % 3600) / 60;
        let seconds = total_secs % 60;
        if hours > 0 {
            format!("{hours}h {minutes:02}m {seconds:02}s")
        } else if minutes > 0 {
            format!("{minutes}m {seconds:02}s")
        } else {
            format!("{seconds}s")
        }
    }

    pub fn format_elapsed_short(d: Duration) -> String {
        let total_secs = d.as_secs();
        let minutes = total_secs / 60;
        let seconds = total_secs % 60;
        format!("{minutes:02}:{seconds:02}")
    }

    pub fn switch_agent(
        &mut self,
        backend: Arc<dyn ChatBackend>,
        tools: Vec<Arc<dyn Tool>>,
        config: ChatConfig,
        model_name: String,
    ) {
        self.backend = backend;
        self.tools = tools;
        self.config = config;
        self.model_name = model_name;
        self.thinking_started_at = None;
        self.interrupt_arm_at = None;
        self.task_handle = None;
        self.notify_info(format!(
            "Switched to {} agent ({})",
            self.current_agent.name(),
            self.model_name
        ));
    }

    pub fn default_compaction_summary(&self, keep: usize) -> String {
        let compact_count = self.messages.len().saturating_sub(keep);
        let mut lines = vec![format!(
            "Compacted summary of {compact_count} earlier message(s)."
        )];
        for (idx, message) in self.messages.iter().take(compact_count).enumerate() {
            let role = match message.role {
                ChatRole::User => "User",
                ChatRole::Assistant => "Assistant",
                ChatRole::Tool => "Tool",
            };
            let snippet = message
                .content
                .lines()
                .next()
                .unwrap_or_default()
                .chars()
                .take(160)
                .collect::<String>();
            if !snippet.trim().is_empty() {
                lines.push(format!("{}. {role}: {snippet}", idx + 1));
            }
        }
        lines.join("\n")
    }

    pub fn compact_with_summary(&mut self, summary: String, keep: usize) -> Option<ChatCompaction> {
        if self.agent_busy {
            return None;
        }
        if self.messages.len() <= keep {
            self.notify_info(format!("Nothing to compact - fewer than {keep} messages"));
            self.scroll_to_end();
            return None;
        }

        let split = self.messages.len().saturating_sub(keep);
        let compacted_messages = self.messages[..split].to_vec();
        let kept_messages = self.messages[split..].to_vec();
        let summary_message = ChatMessage::assistant(summary);

        self.messages.clear();
        self.messages.push(summary_message);
        self.messages.extend(kept_messages);
        self.token_usage = 0;
        self.last_seen_token_usage = 0;
        self.rebuild_entries_from_messages();
        self.notify_info(format!(
            "Conversation compacted - showing last {keep} messages"
        ));
        self.scroll_to_end();

        Some(ChatCompaction {
            compacted_messages,
            active_messages: self.messages.clone(),
        })
    }

    fn finish_pending_response(&mut self) {
        let Some(footer) = self.pending_response_footer.take() else {
            return;
        };

        match self.result_rx.try_recv() {
            Ok(updated) => {
                self.messages = updated;
            }
            Err(tokio::sync::oneshot::error::TryRecvError::Empty) => {
                self.pending_response_footer = Some(footer);
                return;
            }
            Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {}
        }

        self.agent_busy = false;
        self.thinking_anim = None;
        self.thinking_started_at = None;
        self.interrupt_arm_at = None;
        self.task_handle = None;
        self.pending_input = None;
        self.pending_confirmation = None;
        self.entries.push(ChatEntry {
            kind: ChatEntryKind::ResponseFooter,
            text: footer,
            render_key: None,
            cached_lines: Vec::new(),
            cached_width: 0,
        });
        self.scroll_to_end();
    }

    pub fn poll_events(&mut self) {
        if self.pending_input.is_some() && !self.agent_busy {
            self.start_processing();
        }
        self.finish_pending_response();

        while let Ok(event) = self.event_rx.try_recv() {
            match event {
                ChatEvent::Token(text) => {
                    if let Some(last) = self.entries.last_mut()
                        && matches!(last.kind, ChatEntryKind::AssistantToken)
                    {
                        last.text.push_str(&text);
                        last.render_key = None;
                        last.cached_lines.clear();
                        continue;
                    }
                    self.entries.push(ChatEntry {
                        kind: ChatEntryKind::AssistantToken,
                        text,
                        render_key: None,
                        cached_lines: Vec::new(),
                        cached_width: 0,
                    });
                    self.scroll_to_end();
                }
                ChatEvent::ToolCallMade { name, args, .. } => {
                    let args_str = serde_json::to_string_pretty(&args).unwrap_or_default();
                    self.entries.push(ChatEntry {
                        kind: ChatEntryKind::ToolCall,
                        text: format!("[{name}] {args_str}"),
                        render_key: None,
                        cached_lines: Vec::new(),
                        cached_width: 0,
                    });
                }
                ChatEvent::ToolSuccess { summary, .. } => {
                    self.entries.push(ChatEntry {
                        kind: ChatEntryKind::ToolSuccess,
                        text: summary,
                        render_key: None,
                        cached_lines: Vec::new(),
                        cached_width: 0,
                    });
                }
                ChatEvent::ToolError { name, error, .. } => {
                    self.entries.push(ChatEntry {
                        kind: ChatEntryKind::ToolError,
                        text: format!("{name}: {error}"),
                        render_key: None,
                        cached_lines: Vec::new(),
                        cached_width: 0,
                    });
                }
                ChatEvent::TokenUsage(usage) => {
                    let delta = usage.saturating_sub(self.last_seen_token_usage);
                    self.token_usage = self.token_usage.saturating_add(delta);
                    self.last_seen_token_usage = usage;
                }
                ChatEvent::ConfirmRequest {
                    name,
                    details,
                    response,
                    ..
                } => {
                    let cwd = std::env::current_dir().unwrap_or_default();
                    self.pending_confirmation = Some(PendingConfirmation {
                        details,
                        name,
                        response_tx: response,
                        selection: 0,
                        ask_text: String::new(),
                        ask_mode: false,
                        koteli_path: cwd.join(".koteli"),
                    });
                }
                ChatEvent::Done => {
                    let elapsed = self
                        .thinking_started_at
                        .map(|t| Self::format_elapsed(t.elapsed()))
                        .unwrap_or_else(|| "0s".to_string());
                    let model = if self.model_name.is_empty() {
                        "unknown".to_string()
                    } else {
                        self.model_name.clone()
                    };
                    self.pending_response_footer = Some(format!(
                        "{}|{}|{}",
                        self.current_agent.name(),
                        model,
                        elapsed,
                    ));
                    self.finish_pending_response();
                }
                ChatEvent::Error(ref e) => {
                    let elapsed = self
                        .thinking_started_at
                        .map(|t| Self::format_elapsed(t.elapsed()))
                        .unwrap_or_else(|| "0s".to_string());
                    let model = if self.model_name.is_empty() {
                        "unknown".to_string()
                    } else {
                        self.model_name.clone()
                    };
                    self.pending_response_footer = Some(format!(
                        "{}|{}|{}|error: {}",
                        self.current_agent.name(),
                        model,
                        elapsed,
                        e,
                    ));
                    self.finish_pending_response();
                }
            }
        }
        self.finish_pending_response();
    }

    fn start_processing(&mut self) {
        let _input = match self.pending_input.take() {
            Some(s) => s,
            None => return,
        };

        let messages = self.messages.clone();
        let backend = self.backend.clone();
        let tools = self.tools.clone();
        let config = self.config.clone();
        let (tx, rx) = mpsc::unbounded_channel();
        let (done_tx, done_rx) = tokio::sync::oneshot::channel::<Vec<ChatMessage>>();

        self.event_rx = rx;
        self.result_rx = done_rx;
        self.agent_busy = true;
        self.thinking_started_at = Some(Instant::now());
        self.interrupt_arm_at = None;
        self.thinking_anim = Some(ThinkingAnimation::new(ThinkingPattern::ThinkingSpinner));
        self.last_seen_token_usage = 0;
        self.pending_response_footer = None;

        let handle = tokio::spawn(async move {
            let mut agent = ConversationalAgent::new(backend, tools, config);
            agent.conversation.messages = messages;
            if let Err(e) = agent.process_existing_turn(tx.clone()).await {
                let _ = tx.send(ChatEvent::Error(e));
            }
            let _ = done_tx.send(agent.conversation.messages);
        });
        self.task_handle = Some(handle);
    }

    pub fn advance_thinking(&mut self) {
        if let Some(ref mut anim) = self.thinking_anim {
            anim.advance();
        }
    }

    pub fn slash_cmd_count(&self) -> usize {
        let trimmed = self.input.trim();
        let matching = SLASH_COMMANDS
            .iter()
            .filter(|c| c.starts_with(trimmed))
            .count();
        if matching == 0 && trimmed.len() > 1 {
            SLASH_COMMANDS.len()
        } else {
            matching.max(1)
        }
    }

    pub fn reset_slash_selection(&mut self) {
        self.slash_selection = 0;
    }

    pub fn slash_selection_up(&mut self, count: usize) {
        if count == 0 {
            return;
        }
        self.slash_selection = if self.slash_selection == 0 {
            count - 1
        } else {
            self.slash_selection - 1
        };
    }

    pub fn slash_selection_down(&mut self, count: usize) {
        if count == 0 {
            return;
        }
        self.slash_selection = (self.slash_selection + 1) % count;
    }

    pub fn complete_to_selected(&mut self, cmd: &str) {
        if cmd.is_empty() || !self.input.starts_with('/') {
            return;
        }
        self.input = cmd.to_string();
        self.cursor = self.input.len();
    }

    pub fn clear_session_search(&mut self) {
        self.session_search.clear();
        self.session_picker_selection = 0;
    }

    pub fn clamp_session_picker_selection(&mut self, session_count: usize) {
        if session_count == 0 {
            self.session_picker_selection = 0;
        } else {
            self.session_picker_selection = self
                .session_picker_selection
                .min(session_count.saturating_sub(1));
        }
    }

    pub fn session_picker_sessions<'a>(&self, sessions: &'a [SessionInfo]) -> Vec<&'a SessionInfo> {
        let mut filtered: Vec<&SessionInfo> = sessions
            .iter()
            .filter(|info| self.session_matches_search(info))
            .collect();
        filtered.sort_by_key(|info| info.updated_at);
        filtered.reverse();
        filtered
    }

    pub fn session_picker_ids(&self, sessions: &[SessionInfo]) -> Vec<uuid::Uuid> {
        self.session_picker_sessions(sessions)
            .into_iter()
            .map(|info| info.id)
            .collect()
    }

    pub fn session_picker_title(info: &SessionInfo) -> String {
        let title = info.title.trim();
        if title.is_empty() {
            "Untitled".to_string()
        } else {
            title.to_string()
        }
    }

    pub fn session_picker_short_id(id: uuid::Uuid) -> String {
        id.to_string().chars().take(8).collect()
    }

    pub fn session_picker_timestamp(ts: DateTime<Utc>) -> String {
        ts.with_timezone(&Local)
            .format("%Y-%m-%d %H:%M")
            .to_string()
    }

    fn session_matches_search(&self, info: &SessionInfo) -> bool {
        let query = self.session_search.trim().to_ascii_lowercase();
        if query.is_empty() {
            return true;
        }

        let fields = [
            Self::session_picker_title(info),
            info.id.to_string(),
            Self::session_picker_short_id(info.id),
            info.agent.clone(),
            info.model.clone(),
            Self::session_picker_timestamp(info.updated_at),
        ];
        fields
            .iter()
            .any(|field| field.to_ascii_lowercase().contains(&query))
    }

    pub fn insert_at_cursor(&mut self, c: char) {
        if self.cursor >= self.input.len() {
            self.input.push(c);
        } else {
            self.input.insert(self.cursor, c);
        }
        self.cursor += c.len_utf8();
    }

    pub fn insert_str_at_cursor(&mut self, s: &str) {
        if self.cursor >= self.input.len() {
            self.input.push_str(s);
        } else {
            self.input.insert_str(self.cursor, s);
        }
        self.cursor += s.len();
        if self.input.starts_with('/') {
            self.reset_slash_selection();
        }
    }

    pub fn delete_before_cursor(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let prev = self.input[..self.cursor]
            .char_indices()
            .last()
            .map(|(i, _)| i)
            .unwrap_or(0);
        self.input.remove(prev);
        self.cursor = prev;
    }

    pub fn cursor_left(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let prev = self.input[..self.cursor]
            .char_indices()
            .last()
            .map(|(i, _)| i)
            .unwrap_or(0);
        self.cursor = prev;
    }

    pub fn cursor_right(&mut self) {
        if self.cursor >= self.input.len() {
            return;
        }
        let c = self.input[self.cursor..].chars().next().unwrap();
        self.cursor += c.len_utf8();
    }

    fn visual_line_starts(&self) -> Vec<usize> {
        let width = self.last_input_width;
        if width == 0 || self.input.is_empty() {
            return vec![0];
        }
        let byte_offsets: Vec<(usize, char)> = self.input.char_indices().collect();
        let mut starts = vec![0usize];
        let mut i: usize = 0;
        while i < byte_offsets.len() {
            let end_idx = (i + width).min(byte_offsets.len());
            let mut nl_at = None;
            for (j, (_, ch)) in byte_offsets.iter().enumerate().take(end_idx).skip(i) {
                if *ch == '\n' {
                    nl_at = Some(j);
                    break;
                }
            }
            let break_idx = if let Some(nl) = nl_at {
                nl
            } else if end_idx >= byte_offsets.len() {
                end_idx
            } else {
                let mut pos = end_idx;
                while pos > i && !byte_offsets[pos - 1].1.is_whitespace() {
                    pos -= 1;
                }
                if pos > i { pos } else { end_idx }
            };
            i = break_idx;
            if i < byte_offsets.len() && byte_offsets[i].1 == '\n' {
                i += 1;
            }
            if i < byte_offsets.len() {
                starts.push(byte_offsets[i].0);
            }
        }
        starts
    }

    pub fn cursor_up(&mut self) {
        if self.last_input_width == 0 || self.input.is_empty() {
            return;
        }
        let starts = self.visual_line_starts();
        let cur_idx = starts.iter().rposition(|&s| s <= self.cursor).unwrap_or(0);
        if cur_idx == 0 {
            return;
        }
        let col = self.cursor - starts[cur_idx];
        let prev_start = starts[cur_idx - 1];
        let prev_end = starts.get(cur_idx).copied().unwrap_or(self.input.len());
        let prev_len = prev_end - prev_start;
        self.cursor = prev_start + col.min(prev_len);
    }

    pub fn cursor_down(&mut self) {
        if self.last_input_width == 0 || self.input.is_empty() {
            return;
        }
        let starts = self.visual_line_starts();
        let cur_idx = starts.iter().rposition(|&s| s <= self.cursor).unwrap_or(0);
        let last_idx = starts.len() - 1;
        if cur_idx == last_idx {
            return;
        }
        let col = self.cursor - starts[cur_idx];
        let next_start = starts[cur_idx + 1];
        let next_end = starts.get(cur_idx + 2).copied().unwrap_or(self.input.len());
        let next_len = next_end - next_start;
        self.cursor = next_start + col.min(next_len);
    }

    pub fn scroll_up(&mut self) {
        self.auto_scroll = false;
        self.scroll = self.scroll.saturating_sub(2);
    }

    pub fn scroll_down(&mut self) {
        self.scroll = self.scroll.saturating_add(2);
    }

    pub fn scroll_to_end(&mut self) {
        self.auto_scroll = true;
    }

    pub fn history_up(&mut self) {
        if self.input_history.is_empty() {
            return;
        }
        match self.history_index {
            None => {
                self.history_saved_input = self.input.clone();
                let idx = self.input_history.len() - 1;
                self.input = self.input_history[idx].clone();
                self.history_index = Some(idx);
            }
            Some(i) if i > 0 => {
                let idx = i - 1;
                self.input = self.input_history[idx].clone();
                self.history_index = Some(idx);
            }
            _ => {}
        }
        self.cursor = 0;
    }

    pub fn history_down(&mut self) {
        if self.input_history.is_empty() {
            return;
        }
        match self.history_index {
            Some(i) if i < self.input_history.len() - 1 => {
                let idx = i + 1;
                self.input = self.input_history[idx].clone();
                self.history_index = Some(idx);
            }
            Some(_) => {
                self.input = std::mem::take(&mut self.history_saved_input);
                self.history_index = None;
            }
            None => {}
        }
        self.cursor = self.input.len();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use kxai_core::chat::ChatResponse;
    use kxai_core::tool::ToolDef;

    struct NoopBackend;

    #[async_trait]
    impl ChatBackend for NoopBackend {
        async fn chat(
            &self,
            _messages: &[ChatMessage],
            _system_prompt: Option<&str>,
            _tools: &[ToolDef],
        ) -> Result<ChatResponse, String> {
            Ok(ChatResponse {
                content: "ok".into(),
                tool_calls: Vec::new(),
                token_usage: 0,
            })
        }
    }

    fn session_info_for_test(
        id: uuid::Uuid,
        title: &str,
        agent: &str,
        model: &str,
        updated_at: DateTime<Utc>,
    ) -> SessionInfo {
        SessionInfo {
            id,
            title: title.to_string(),
            created_at: updated_at,
            updated_at,
            compact_head: 0,
            token_usage: 0,
            message_count: 0,
            agent: agent.to_string(),
            model: model.to_string(),
        }
    }

    #[test]
    fn agent_type_next_in_rotation_follows_picker_order() {
        assert_eq!(AgentType::Build.next_in_rotation(), AgentType::Plan);
        assert_eq!(AgentType::Plan.next_in_rotation(), AgentType::Ask);
        assert_eq!(AgentType::Ask.next_in_rotation(), AgentType::Refactor);
        assert_eq!(AgentType::Refactor.next_in_rotation(), AgentType::Build);
    }

    #[test]
    fn session_picker_filters_by_visible_fields() {
        use chrono::TimeZone;

        let backend = Arc::new(NoopBackend);
        let mut chat = ChatModel::new(backend, Vec::new(), ChatConfig::default());
        let alpha_id = uuid::Uuid::parse_str("01890abc-def0-7000-8000-000000000001").unwrap();
        let beta_id = uuid::Uuid::parse_str("02890abc-def0-7000-8000-000000000002").unwrap();
        let alpha_ts = Utc.with_ymd_and_hms(2026, 7, 4, 12, 30, 0).unwrap();
        let beta_ts = Utc.with_ymd_and_hms(2026, 7, 3, 8, 0, 0).unwrap();
        let sessions = vec![
            session_info_for_test(alpha_id, "Deploy Alpha", "Build", "gpt-alpha", alpha_ts),
            session_info_for_test(beta_id, "Review Beta", "Ask", "gpt-beta", beta_ts),
        ];
        let alpha_visible_ts = ChatModel::session_picker_timestamp(alpha_ts);

        for query in [
            "deploy",
            "01890abc-def0-7000-8000-000000000001",
            "01890abc",
            "build",
            "gpt-alpha",
            alpha_visible_ts.as_str(),
        ] {
            chat.session_search = query.to_string();
            assert_eq!(chat.session_picker_ids(&sessions), vec![alpha_id]);
        }

        chat.session_search.clear();
        assert_eq!(chat.session_picker_ids(&sessions), vec![alpha_id, beta_id]);
    }

    #[test]
    fn switch_agent_preserves_history_token_state_and_notifies() {
        let backend = Arc::new(NoopBackend);
        let config = ChatConfig {
            max_tokens: 123,
            system_prompt: "old".into(),
            ..Default::default()
        };
        let mut chat = ChatModel::new(backend.clone(), Vec::new(), config);
        chat.current_agent = AgentType::Plan;
        chat.messages.push(ChatMessage::user("keep me"));
        chat.input_history.push("keep me".into());
        chat.token_usage = 42;
        chat.max_tokens = 999;
        chat.mark_session_messages_synced();
        chat.mark_session_token_synced();

        chat.current_agent = AgentType::Build;
        chat.switch_agent(
            backend,
            Vec::new(),
            ChatConfig {
                max_tokens: 321,
                system_prompt: "new".into(),
                ..Default::default()
            },
            "test-model".into(),
        );

        assert_eq!(chat.messages.len(), 1);
        assert_eq!(chat.messages[0].content, "keep me");
        assert_eq!(chat.input_history, vec!["keep me"]);
        assert_eq!(chat.token_usage, 42);
        assert_eq!(chat.max_tokens, 999);
        assert!(
            chat.notifications
                .last()
                .unwrap()
                .text
                .contains("Switched to Build agent")
        );
        assert!(chat.entries.iter().all(|entry| {
            matches!(
                entry.kind,
                ChatEntryKind::UserMessage
                    | ChatEntryKind::AssistantToken
                    | ChatEntryKind::ToolCall
                    | ChatEntryKind::ToolSuccess
                    | ChatEntryKind::ToolError
                    | ChatEntryKind::ResponseFooter
                    | ChatEntryKind::Separator
            )
        }));
    }

    #[test]
    fn new_session_creates_notification_without_transcript_entry() {
        let backend = Arc::new(NoopBackend);
        let mut chat = ChatModel::new(backend, Vec::new(), ChatConfig::default());
        chat.entries.push(ChatEntry {
            kind: ChatEntryKind::UserMessage,
            text: "old message".into(),
            render_key: None,
            cached_lines: Vec::new(),
            cached_width: 0,
        });

        chat.start_new_session();

        assert!(chat.entries.is_empty());
        assert!(
            chat.notifications
                .last()
                .unwrap()
                .text
                .contains("Started new session")
        );
    }

    #[test]
    fn notifications_expire_after_computed_lifetime() {
        let backend = Arc::new(NoopBackend);
        let mut chat = ChatModel::new(backend, Vec::new(), ChatConfig::default());
        chat.notifications.clear();

        let now = Instant::now();
        chat.notify_at("short", now);
        let notice = chat.notifications.first().unwrap();
        let expires_at = notice.expires_at;
        assert_eq!(
            expires_at.duration_since(now),
            ChatModel::notification_duration_for_text("short")
        );

        chat.prune_expired_notifications_at(expires_at - Duration::from_millis(1));
        assert_eq!(chat.notifications.len(), 1);
        chat.prune_expired_notifications_at(expires_at);
        assert!(chat.notifications.is_empty());
    }

    #[test]
    fn notifications_retain_latest_few_active_items() {
        let backend = Arc::new(NoopBackend);
        let mut chat = ChatModel::new(backend, Vec::new(), ChatConfig::default());
        chat.notifications.clear();
        let now = Instant::now();

        for idx in 0..(MAX_CHAT_NOTIFICATIONS + 2) {
            chat.notify_at(format!("notice {idx}"), now);
        }

        assert_eq!(chat.notifications.len(), MAX_CHAT_NOTIFICATIONS);
        let texts: Vec<_> = chat
            .notifications
            .iter()
            .map(|notice| notice.text.as_str())
            .collect();
        assert_eq!(texts, vec!["notice 2", "notice 3", "notice 4", "notice 5"]);
    }

    #[test]
    fn compaction_replaces_old_messages_and_resets_tokens() {
        let backend = Arc::new(NoopBackend);
        let mut chat = ChatModel::new(backend, Vec::new(), ChatConfig::default());
        chat.messages = vec![
            ChatMessage::user("u1"),
            ChatMessage::assistant("a1"),
            ChatMessage::user("u2"),
            ChatMessage::assistant("a2"),
            ChatMessage::user("u3"),
            ChatMessage::assistant("a3"),
        ];
        chat.token_usage = 88;

        let compaction = chat
            .compact_with_summary("summary".into(), 2)
            .expect("messages should compact");

        assert_eq!(compaction.compacted_messages.len(), 4);
        assert_eq!(chat.messages.len(), 3);
        assert_eq!(chat.messages[0].role, ChatRole::Assistant);
        assert_eq!(chat.messages[0].content, "summary");
        assert_eq!(chat.messages[1].content, "u3");
        assert_eq!(chat.messages[2].content, "a3");
        assert_eq!(chat.token_usage, 0);
    }
}
