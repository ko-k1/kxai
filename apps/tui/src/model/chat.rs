use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Local;
use kxai_core::chat::{ChatBackend, ChatConfig, ChatEvent, ConfirmationAction, ConversationalAgent};
use kxai_core::tool::{ChatMessage, Tool};
use kxai_infrastructure::thinking::{ThinkingAnimation, ThinkingPattern};
use ratatui::{layout::Rect, style::Color, text::Line};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

#[derive(Clone, Copy, PartialEq)]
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
        &[AgentType::Build, AgentType::Plan, AgentType::Ask, AgentType::Refactor]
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
            AgentType::Build => "\
You are kxai Build — an AI coding agent integrated with a codebase. \
You can search files, read and write code, run commands, and spawn coding tasks. \
Your goal is to implement features and make changes efficiently. \
Always explain what you are doing before using a tool. \
Wait for each tool result before proceeding.",
            AgentType::Plan => "\
You are kxai Plan — an AI architecture and planning specialist. \
You can search files, grep code, and read files but you CANNOT make changes. \
Your role is to analyze codebases, design architectures, review plans, \
and answer questions about system design. \
Be thorough in your analysis and provide clear reasoning.",
            AgentType::Ask => "\
You are kxai Ask — a read-only AI research assistant. \
You can search files, grep code, read files, and run shell commands, \
but you CANNOT write or modify any files. \
Answer questions about the codebase, explain code, \
and help the user understand the project. \
Cite specific code locations when relevant.",
            AgentType::Refactor => "\
You are kxai Refactor — an AI code quality and refactoring specialist. \
You can search files, read and write code, and run commands. \
Your focus is on improving code quality: refactoring, fixing bugs, \
addressing security issues, and cleaning up technical debt. \
Always explain the problem and your approach before making changes.",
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
    pub rendered: String,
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
    System,
    ResponseFooter,
    Separator,
}

pub struct ChatModel {
    pub input: String,
    pub cursor: usize,
    pub last_input_width: usize,
    pub entries: Vec<ChatEntry>,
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

pub const SLASH_COMMANDS: &[&str] = &["/help", "/agent", "/clear", "/exit", "/retry", "/compact", "/cost", "/model", "/init"];

impl ChatModel {
    pub fn new(
        backend: Arc<dyn ChatBackend>,
        tools: Vec<Arc<dyn Tool>>,
        config: ChatConfig,
    ) -> Self {
        let (_tx, rx) = mpsc::unbounded_channel();
        let (_done_tx, done_rx) = tokio::sync::oneshot::channel::<Vec<ChatMessage>>();

        let entries = vec![ChatEntry {
            kind: ChatEntryKind::System,
            text: "kxai chat — type a message and press Enter".into(),
            rendered: String::new(),
            cached_lines: Vec::new(),
            cached_width: 0,
        }];

        Self {
            input: String::new(),
            cursor: 0,
            last_input_width: 80,
            entries,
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
        }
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
            rendered: String::new(),
            cached_lines: Vec::new(),
            cached_width: 0,
        });

        self.entries.push(ChatEntry {
            kind: ChatEntryKind::UserMessage,
            text: input.clone(),
            rendered: String::new(),
            cached_lines: Vec::new(),
            cached_width: 0,
        });
        self.scroll_to_end();
        self.input.clear();
        self.cursor = 0;
        self.input_history.push(input.clone());
        self.history_index = None;
        self.history_saved_input.clear();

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
        self.pending_confirmation = None;
        self.entries.push(ChatEntry {
            kind: ChatEntryKind::ResponseFooter,
            text: format!(
                "{}|{}|{}|interrupted",
                self.current_agent.name(),
                model,
                elapsed,
            ),
            rendered: String::new(),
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
        self.messages.clear();
        self.thinking_started_at = None;
        self.interrupt_arm_at = None;
        self.task_handle = None;
        self.token_usage = 0;
        self.max_tokens = self.config.max_tokens;
        self.last_seen_token_usage = 0;
        self.entries.push(ChatEntry {
            kind: ChatEntryKind::System,
            text: format!("Switched to {} agent ({})", self.current_agent.name(), self.model_name),
            rendered: String::new(),
            cached_lines: Vec::new(),
            cached_width: 0,
        });
    }

    pub fn compact(&mut self) {
        let keep = 5;
        let mut kept = 0;
        self.entries.retain(|e| {
            if kept >= keep && matches!(e.kind, ChatEntryKind::UserMessage | ChatEntryKind::AssistantToken) {
                return false;
            }
            if matches!(e.kind, ChatEntryKind::UserMessage | ChatEntryKind::AssistantToken) {
                kept += 1;
            }
            true
        });
        if self.messages.len() > keep {
            let split = self.messages.len().saturating_sub(keep);
            self.messages = self.messages.split_off(split);
        }
        self.entries.push(ChatEntry {
            kind: ChatEntryKind::System,
            text: format!("Conversation compacted — showing last {keep} exchanges"),
            rendered: String::new(),
            cached_lines: Vec::new(),
            cached_width: 0,
        });
    }

    pub fn poll_events(&mut self) {
        if self.pending_input.is_some() && !self.agent_busy {
            self.start_processing();
        }

        while let Ok(event) = self.event_rx.try_recv() {
            match event {
                ChatEvent::Token(text) => {
                    if let Some(last) = self.entries.last_mut()
                        && matches!(last.kind, ChatEntryKind::AssistantToken)
                    {
                        last.text.push_str(&text);
                        last.rendered.clear();
                        last.cached_lines.clear();
                        continue;
                    }
                    self.entries.push(ChatEntry {
                        kind: ChatEntryKind::AssistantToken,
                        text,
                        rendered: String::new(),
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
                        rendered: String::new(),
                        cached_lines: Vec::new(),
                        cached_width: 0,
                    });
                }
                ChatEvent::ToolSuccess { summary, .. } => {
                    self.entries.push(ChatEntry {
                        kind: ChatEntryKind::ToolSuccess,
                        text: summary,
                        rendered: String::new(),
                        cached_lines: Vec::new(),
                        cached_width: 0,
                    });
                }
                ChatEvent::ToolError { name, error, .. } => {
                    self.entries.push(ChatEntry {
                        kind: ChatEntryKind::ToolError,
                        text: format!("{name}: {error}"),
                        rendered: String::new(),
                        cached_lines: Vec::new(),
                        cached_width: 0,
                    });
                }
                ChatEvent::TokenUsage(usage) => {
                    let delta = usage.saturating_sub(self.last_seen_token_usage);
                    self.token_usage = self.token_usage.saturating_add(delta);
                    self.last_seen_token_usage = usage;
                }
                ChatEvent::ConfirmRequest { name, details, response, .. } => {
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
                    self.agent_busy = false;
                    self.thinking_anim = None;
                    self.thinking_started_at = None;
                    self.interrupt_arm_at = None;
                    self.task_handle = None;
                    self.pending_input = None;
                    self.pending_confirmation = None;
                    if let Ok(updated) = self.result_rx.try_recv() {
                        self.messages = updated;
                    }
                    self.entries.push(ChatEntry {
                        kind: ChatEntryKind::ResponseFooter,
                        text: format!(
                            "{}|{}|{}",
                            self.current_agent.name(),
                            model,
                            elapsed,
                        ),
                        rendered: String::new(),
                        cached_lines: Vec::new(),
                        cached_width: 0,
                    });
                    self.scroll_to_end();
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
                    self.agent_busy = false;
                    self.thinking_anim = None;
                    self.thinking_started_at = None;
                    self.interrupt_arm_at = None;
                    self.task_handle = None;
                    self.pending_input = None;
                    self.pending_confirmation = None;
                    if let Ok(updated) = self.result_rx.try_recv() {
                        self.messages = updated;
                    }
                    self.entries.push(ChatEntry {
                        kind: ChatEntryKind::ResponseFooter,
                        text: format!(
                            "{}|{}|{}|error: {}",
                            self.current_agent.name(),
                            model,
                            elapsed,
                            e,
                        ),
                        rendered: String::new(),
                        cached_lines: Vec::new(),
                        cached_width: 0,
                    });
                    self.scroll_to_end();
                }
            }
        }
    }

    fn start_processing(&mut self) {
        let input = match self.pending_input.take() {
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

        let handle = tokio::spawn(async move {
            let mut agent = ConversationalAgent::new(backend, tools, config);
            agent.conversation.messages = messages;
            if let Err(e) = agent.process_turn(input, tx.clone()).await {
                let _ = tx.send(ChatEvent::Error(e));
            }
            let _ = done_tx.send(agent.conversation.messages);
        });
        self.task_handle = Some(handle);
    }

    pub fn advance_thinking(&mut self) {
        if let Some(ref mut anim) = self.thinking_anim {
            anim.next();
        }
    }

    pub fn slash_cmd_count(&self) -> usize {
        let trimmed = self.input.trim();
        let matching = SLASH_COMMANDS.iter().filter(|c| c.starts_with(trimmed)).count();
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
        if count == 0 { return; }
        self.slash_selection = if self.slash_selection == 0 {
            count - 1
        } else {
            self.slash_selection - 1
        };
    }

    pub fn slash_selection_down(&mut self, count: usize) {
        if count == 0 { return; }
        self.slash_selection = (self.slash_selection + 1) % count;
    }

    pub fn complete_to_selected(&mut self, cmd: &str) {
        if cmd.is_empty() || !self.input.starts_with('/') || self.agent_busy {
            return;
        }
        self.input = cmd.to_string();
        self.cursor = self.input.len();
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
            for j in i..end_idx {
                if byte_offsets[j].1 == '\n' {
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
