use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Local;
use kxai_core::chat::{
    ChatBackend, ChatConfig, ChatEvent, ConfirmationAction, ConversationalAgent,
};
use kxai_core::tool::{ChatMessage, Tool};
use kxai_infrastructure::thinking::{ThinkingAnimation, ThinkingPattern};
use tokio::sync::mpsc;

use super::{ChatEntry, ChatEntryKind, ChatModel};

pub struct PendingConfirmation {
    pub details: String,
    pub name: String,
    pub response_tx: tokio::sync::oneshot::Sender<ConfirmationAction>,
    pub selection: usize,
    pub ask_text: String,
    pub ask_mode: bool,
    pub koteli_path: std::path::PathBuf,
}

impl ChatModel {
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

    pub fn replace_runtime(&mut self, tools: Vec<Arc<dyn Tool>>, model_name: String) {
        if !self.agent_busy {
            self.tools = tools;
            self.model_name = model_name;
        }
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
}
