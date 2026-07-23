use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Local;
use kxai_core::chat::{
    ChatBackend, ChatConfig, ChatEvent, ConfirmationAction, ConversationalAgent,
};
#[cfg(test)]
use kxai_core::tool::ChatMessage;
use kxai_core::tool::Tool;
use kxai_infrastructure::thinking::{ThinkingAnimation, ThinkingPattern};
use tokio::sync::mpsc;

use super::{
    AgentTurnResult, ChatEntry, ChatEntryKind, ChatModel, PreparedChatTurn, ToolActionState,
};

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
    #[cfg(test)]
    pub fn send(&mut self, input: String) {
        self.send_prepared(PreparedChatTurn::text(input));
    }

    #[cfg(test)]
    pub fn pending_model_messages(&self) -> &[ChatMessage] {
        self.pending_turn.as_deref().unwrap_or_default()
    }

    pub(crate) fn has_queued_turn(&self) -> bool {
        self.pending_input.is_some()
    }

    pub fn send_prepared(&mut self, turn: PreparedChatTurn) -> bool {
        if turn.visible_prompt.is_empty() || self.agent_busy {
            return false;
        }

        let input = turn.visible_prompt;

        self.push_prompt_separator(Local::now());

        self.entries.push(ChatEntry {
            kind: ChatEntryKind::UserMessage,
            text: input.clone(),
            action: None,
            render_key: None,
            cached_lines: Vec::new(),
            cached_width: 0,
        });
        self.scroll_to_end();
        self.clear_input();
        self.input_history.push(input.clone());
        self.history_index = None;
        self.history_saved_input.clear();

        self.failed_turn = None;
        self.pending_turn = Some(turn.messages);
        self.pending_input = Some(input);
        true
    }

    pub fn retry_last_input(&mut self) {
        if self.agent_busy {
            return;
        }
        if self.failed_turn.is_none() {
            self.notify_warn("Nothing to retry.");
            return;
        }
        self.pending_input = Some("retry".into());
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
        if let Some(mut failed) = self.active_failed_turn.take() {
            if self.active_turn_had_tool {
                failed.retry_allowed = false;
            }
            self.failed_turn = Some(failed);
        }
        self.fail_active_tool_actions();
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
        self.retry_status = None;
        self.stream_attempt_entry_start = None;
        self.interrupt_arm_at = None;
        self.pending_input = None;
        self.pending_turn = None;
        self.active_turn_had_tool = false;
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
            action: None,
            render_key: None,
            cached_lines: Vec::new(),
            cached_width: 0,
        });
        self.scroll_to_end();
    }

    pub fn elapsed_while_thinking(&self) -> Option<Duration> {
        self.thinking_started_at.map(|t| t.elapsed())
    }

    pub fn retry_status_text(&self) -> Option<String> {
        let (status, started_at) = self.retry_status.as_ref()?;
        let elapsed_ms = started_at
            .elapsed()
            .as_millis()
            .try_into()
            .unwrap_or(u64::MAX);
        let seconds = status.delay_ms.saturating_sub(elapsed_ms).div_ceil(1000);
        Some(format!(
            "retrying {}/{} in {seconds}s · {}",
            status.attempt, status.max_attempts, status.message
        ))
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
        let days = total_secs / 86_400;
        let hours = (total_secs % 86_400) / 3_600;
        let minutes = (total_secs % 3_600) / 60;
        let seconds = total_secs % 60;
        if days > 0 {
            format!("{days}:{hours:02}:{minutes:02}:{seconds:02}")
        } else if hours > 0 {
            format!("{hours}:{minutes:02}:{seconds:02}")
        } else {
            format!("{minutes:02}:{seconds:02}")
        }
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
        self.invalidate_context_token_estimate();
        self.context_window = self.config.context_window;
        self.model_name = model_name;
        self.last_chat_manifest = None;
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
            self.invalidate_context_token_estimate();
            self.model_name = model_name;
        }
    }

    fn finish_pending_response(&mut self) {
        let Some(footer) = self.pending_response_footer.take() else {
            return;
        };

        match self.result_rx.try_recv() {
            Ok(updated) => {
                self.messages = updated.messages;
                self.failed_turn = updated.failed_turn;
                self.invalidate_context_token_estimate();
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
        self.retry_status = None;
        self.stream_attempt_entry_start = None;
        self.interrupt_arm_at = None;
        self.task_handle = None;
        self.pending_input = None;
        self.pending_turn = None;
        self.active_failed_turn = None;
        self.active_turn_had_tool = false;
        self.pending_confirmation = None;
        self.entries.push(ChatEntry {
            kind: ChatEntryKind::ResponseFooter,
            text: footer,
            action: None,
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
                ChatEvent::Retry(status) => {
                    if status.reset_partial
                        && let Some(start) = self.stream_attempt_entry_start.take()
                    {
                        self.entries.truncate(start);
                    }
                    self.stream_attempt_entry_start = None;
                    self.retry_status = Some((status, Instant::now()));
                    self.scroll_to_end();
                }
                ChatEvent::Token(text) => {
                    self.retry_status = None;
                    self.stream_attempt_entry_start
                        .get_or_insert(self.entries.len());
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
                        action: None,
                        render_key: None,
                        cached_lines: Vec::new(),
                        cached_width: 0,
                    });
                    self.scroll_to_end();
                }
                ChatEvent::ThoughtDelta(text) => {
                    self.retry_status = None;
                    self.stream_attempt_entry_start
                        .get_or_insert(self.entries.len());
                    if let Some(last) = self.entries.last_mut()
                        && matches!(
                            last.kind,
                            ChatEntryKind::Thought {
                                duration: None,
                                ..
                            }
                        )
                    {
                        last.text.push_str(&text);
                        last.render_key = None;
                        last.cached_lines.clear();
                        continue;
                    }
                    if !text.is_empty() {
                        self.entries.push(ChatEntry {
                            kind: ChatEntryKind::Thought {
                                duration: None,
                                expanded: true,
                            },
                            text,
                            action: None,
                            render_key: None,
                            cached_lines: Vec::new(),
                            cached_width: 0,
                        });
                        self.scroll_to_end();
                    }
                }
                ChatEvent::ThoughtCompleted { text, duration } => {
                    if !text.trim().is_empty() {
                        if let Some(thought) = self.entries.iter_mut().rev().find(|entry| {
                            matches!(
                                entry.kind,
                                ChatEntryKind::Thought {
                                    duration: None,
                                    ..
                                }
                            )
                        }) {
                            thought.kind = ChatEntryKind::Thought {
                                duration: Some(duration),
                                expanded: false,
                            };
                            thought.text = text;
                            thought.render_key = None;
                            thought.cached_lines.clear();
                            continue;
                        }
                        self.entries.push(ChatEntry {
                            kind: ChatEntryKind::Thought {
                                duration: Some(duration),
                                expanded: false,
                            },
                            text,
                            action: None,
                            render_key: None,
                            cached_lines: Vec::new(),
                            cached_width: 0,
                        });
                        self.scroll_to_end();
                    }
                }
                ChatEvent::ToolCallMade { id, name, args } => {
                    self.retry_status = None;
                    self.stream_attempt_entry_start = None;
                    self.active_turn_had_tool = true;
                    let args_str = serde_json::to_string_pretty(&args).unwrap_or_default();
                    self.entries.push(ChatEntry {
                        kind: ChatEntryKind::ToolCall,
                        text: format!("[{name}] {args_str}"),
                        action: Some(ToolActionState::running(id)),
                        render_key: None,
                        cached_lines: Vec::new(),
                        cached_width: 0,
                    });
                }
                ChatEvent::ToolSuccess { id, output } => {
                    if !self.finish_tool_action(&id, true, output.clone()) {
                        self.entries.push(ChatEntry {
                            kind: ChatEntryKind::ToolSuccess,
                            text: output,
                            action: None,
                            render_key: None,
                            cached_lines: Vec::new(),
                            cached_width: 0,
                        });
                    }
                }
                ChatEvent::ToolError { id, name, error } => {
                    if !self.finish_tool_action(&id, false, error.clone()) {
                        self.entries.push(ChatEntry {
                            kind: ChatEntryKind::ToolError,
                            text: format!("{name}: {error}"),
                            action: None,
                            render_key: None,
                            cached_lines: Vec::new(),
                            cached_width: 0,
                        });
                    }
                }
                ChatEvent::TokenUsage(usage) => {
                    let delta = usage.saturating_sub(self.last_seen_token_usage);
                    self.token_usage = self.token_usage.saturating_add(delta);
                    self.last_seen_token_usage = usage;
                }
                ChatEvent::LlmCallCompleted(telemetry) => {
                    if telemetry.manifest.purpose != "compaction" {
                        self.last_chat_manifest = Some(telemetry.manifest.clone());
                    }
                    self.last_telemetry = Some(telemetry);
                }
                ChatEvent::ContextWarning {
                    estimated_tokens,
                    percent,
                } => self.notify_warn(format!(
                    "Context at {percent}% ({estimated_tokens} estimated tokens); finish or compact before continuing."
                )),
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
                    self.retry_status = None;
                    self.stream_attempt_entry_start = None;
                    self.fail_active_tool_actions();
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
                    self.retry_status = None;
                    self.stream_attempt_entry_start = None;
                    self.fail_active_tool_actions();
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
        let prepared = self.pending_turn.take().unwrap_or_default();
        let retry = self.failed_turn.take();
        let backend = self.backend.clone();
        let tools = self.tools.clone();
        let config = self.config.clone();
        let previous_manifest = self.last_chat_manifest.clone();
        let (tx, rx) = mpsc::unbounded_channel();
        let (done_tx, done_rx) = tokio::sync::oneshot::channel::<AgentTurnResult>();

        self.event_rx = rx;
        self.result_rx = done_rx;
        self.agent_busy = true;
        self.thinking_started_at = Some(Instant::now());
        self.retry_status = None;
        self.stream_attempt_entry_start = None;
        self.interrupt_arm_at = None;
        self.thinking_anim = Some(ThinkingAnimation::new(ThinkingPattern::ThinkingSpinner));
        self.last_seen_token_usage = 0;
        self.pending_response_footer = None;
        self.active_failed_turn = retry.clone().or_else(|| {
            Some(kxai_core::chat::FailedTurn::prepared(
                prepared.clone(),
                messages.len(),
            ))
        });
        self.active_turn_had_tool = false;

        let handle = tokio::spawn(async move {
            let mut agent = ConversationalAgent::new(backend, tools, config);
            agent.conversation.messages = messages;
            agent.conversation.request_context.previous_manifest = previous_manifest;
            let result = if let Some(failed) = retry {
                agent.restore_failed_turn(failed);
                agent.retry_failed_turn(tx.clone()).await
            } else {
                agent.process_prepared_turn(prepared, tx.clone()).await
            };
            if let Err(e) = result {
                let _ = tx.send(ChatEvent::Error(e));
            }
            let failed_turn = agent.take_failed_turn();
            let _ = done_tx.send(AgentTurnResult {
                messages: agent.conversation.messages,
                failed_turn,
            });
        });
        self.task_handle = Some(handle);
    }

    pub fn advance_thinking(&mut self) {
        if let Some(ref mut anim) = self.thinking_anim {
            anim.advance();
        }
        for entry in &mut self.entries {
            if let Some(ToolActionState::Running { animation, .. }) = &mut entry.action {
                animation.advance();
            }
        }
    }

    fn finish_tool_action(&mut self, id: &str, succeeded: bool, output: String) -> bool {
        let Some(entry) = self.entries.iter_mut().rev().find(|entry| {
            matches!(
                &entry.action,
                Some(ToolActionState::Running { id: action_id, .. }) if action_id == id
            )
        }) else {
            return false;
        };
        let Some(ToolActionState::Running { started_at, .. }) = &entry.action else {
            return false;
        };
        entry.action = Some(ToolActionState::Finished {
            duration: Some(started_at.elapsed()),
            succeeded,
            output,
            expanded: false,
        });
        entry.render_key = None;
        entry.cached_lines.clear();
        true
    }

    fn fail_active_tool_actions(&mut self) {
        for entry in &mut self.entries {
            let Some(ToolActionState::Running { started_at, .. }) = &entry.action else {
                continue;
            };
            entry.action = Some(ToolActionState::Finished {
                duration: Some(started_at.elapsed()),
                succeeded: false,
                output: String::new(),
                expanded: false,
            });
            entry.render_key = None;
            entry.cached_lines.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use kxai_core::chat::ChatResponse;
    use kxai_core::tool::ToolDef;
    use kxai_shared::error::ProviderErrorKind;
    use kxai_shared::protocol::ChatRetryStatus;
    use ratatui::text::Line;

    struct NoopBackend;

    #[async_trait]
    impl ChatBackend for NoopBackend {
        async fn chat(
            &self,
            _messages: &[ChatMessage],
            _system_prompt: Option<&str>,
            _tools: &[ToolDef],
        ) -> Result<ChatResponse, kxai_shared::protocol::ChatFailure> {
            Ok(ChatResponse {
                content: String::new(),
                reasoning: String::new(),
                reasoning_signature: None,
                provider_state: None,
                tool_calls: Vec::new(),
                token_usage: 0,
                telemetry: None,
            })
        }
    }

    #[test]
    fn short_elapsed_omits_empty_leading_units() {
        assert_eq!(
            ChatModel::format_elapsed_short(Duration::from_secs(4 * 60 + 5)),
            "04:05"
        );
        assert_eq!(
            ChatModel::format_elapsed_short(Duration::from_secs(3 * 3_600 + 4 * 60 + 5)),
            "3:04:05"
        );
        assert_eq!(
            ChatModel::format_elapsed_short(Duration::from_secs(
                2 * 86_400 + 3 * 3_600 + 4 * 60 + 5
            )),
            "2:03:04:05"
        );
    }

    #[test]
    fn streaming_entries_follow_only_when_view_is_at_bottom() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        let (tx, rx) = mpsc::unbounded_channel();
        chat.event_rx = rx;
        chat.agent_busy = true;
        chat.max_scroll = 12;
        chat.scroll = 4;
        chat.auto_scroll = false;

        tx.send(ChatEvent::Token("first streamed row".into()))
            .unwrap();
        chat.poll_events();

        assert_eq!(chat.scroll, 4);
        assert!(!chat.auto_scroll);

        chat.scroll = chat.max_scroll;
        tx.send(ChatEvent::ThoughtDelta("next streamed row".into()))
            .unwrap();
        chat.poll_events();

        assert!(chat.auto_scroll);
    }

    #[test]
    fn completed_thought_events_create_collapsed_rows_and_skip_empty_text() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        let (tx, rx) = mpsc::unbounded_channel();
        chat.event_rx = rx;

        tx.send(ChatEvent::ThoughtCompleted {
            text: "   ".into(),
            duration: Duration::from_secs(1),
        })
        .unwrap();
        tx.send(ChatEvent::ThoughtDelta("**Checking** ".into()))
            .unwrap();
        chat.poll_events();
        chat.auto_scroll = false;
        assert!(chat.toggle_details(0));
        tx.send(ChatEvent::ThoughtDelta("the code".into())).unwrap();
        chat.poll_events();
        assert!(!chat.auto_scroll);

        tx.send(ChatEvent::ThoughtCompleted {
            text: "**Checking** the code".into(),
            duration: Duration::from_secs(3),
        })
        .unwrap();
        tx.send(ChatEvent::Token("final answer".into())).unwrap();
        chat.poll_events();

        assert_eq!(chat.entries.len(), 2);
        assert!(matches!(
            chat.entries[0].kind,
            ChatEntryKind::Thought {
                duration: Some(duration),
                expanded: false,
            } if duration == Duration::from_secs(3)
        ));
        assert_eq!(chat.entries[0].text, "**Checking** the code");
        assert_eq!(chat.entries[1].kind, ChatEntryKind::AssistantToken);
        assert_eq!(chat.entries[1].text, "final answer");
    }

    #[test]
    fn retry_keeps_chat_busy_and_replaces_only_partial_stream_entries() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        let (tx, rx) = mpsc::unbounded_channel();
        chat.event_rx = rx;
        chat.agent_busy = true;

        tx.send(ChatEvent::Token("discarded".into())).unwrap();
        chat.poll_events();
        tx.send(ChatEvent::Retry(ChatRetryStatus {
            attempt: 2,
            max_attempts: 6,
            delay_ms: 2_000,
            kind: ProviderErrorKind::Network,
            message: "network error".into(),
            reset_partial: true,
        }))
        .unwrap();
        chat.poll_events();

        assert!(chat.agent_busy);
        assert!(chat.entries.is_empty());
        assert_eq!(
            chat.retry_status_text().as_deref(),
            Some("retrying 2/6 in 2s · network error")
        );

        tx.send(ChatEvent::Token("replacement".into())).unwrap();
        chat.poll_events();
        assert!(chat.retry_status_text().is_none());
        assert_eq!(chat.entries.len(), 1);
        assert_eq!(chat.entries[0].text, "replacement");
    }

    #[test]
    fn tool_actions_follow_events_and_cleanup_on_interrupt() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        let (tx, rx) = mpsc::unbounded_channel();
        chat.event_rx = rx;

        for (id, name) in [("call-a", "run_command"), ("call-b", "read_file")] {
            tx.send(ChatEvent::ToolCallMade {
                id: id.into(),
                name: name.into(),
                args: serde_json::json!({}),
            })
            .unwrap();
        }
        chat.poll_events();

        for entry in &mut chat.entries {
            if let Some(ToolActionState::Running {
                started_at,
                animation,
                ..
            }) = &mut entry.action
            {
                assert_eq!(animation.current(), "⠉");
                *started_at = Instant::now() - Duration::from_secs(3);
                entry.render_key = Some(1);
                entry.cached_lines.push(Line::from("cached"));
            }
        }
        chat.advance_thinking();
        assert!(chat.entries.iter().filter_map(|entry| entry.action.as_ref()).all(
            |action| matches!(action, ToolActionState::Running { animation, .. } if animation.current() == "⠛")
        ));
        assert!(
            chat.entries
                .iter()
                .filter(|entry| entry.action.is_some())
                .all(|entry| entry.render_key == Some(1) && entry.cached_lines.len() == 1)
        );

        for entry in &mut chat.entries {
            if entry.action.is_some() {
                entry.render_key = Some(2);
                entry.cached_lines.push(Line::from("cached again"));
            }
        }

        tx.send(ChatEvent::ToolSuccess {
            id: "call-b".into(),
            output: "read".into(),
        })
        .unwrap();
        tx.send(ChatEvent::ToolError {
            id: "call-a".into(),
            name: "run_command".into(),
            error: "failed".into(),
        })
        .unwrap();
        chat.poll_events();

        let actions: Vec<_> = chat
            .entries
            .iter()
            .filter_map(|entry| entry.action.as_ref())
            .collect();
        assert!(
            chat.entries
                .iter()
                .filter(|entry| entry.action.is_some())
                .all(|entry| entry.render_key.is_none() && entry.cached_lines.is_empty())
        );
        assert!(matches!(
            actions[0],
            ToolActionState::Finished {
                duration: Some(duration),
                succeeded: false,
                output,
                ..
            } if *duration >= Duration::from_secs(3) && output == "failed"
        ));
        assert!(matches!(
            actions[1],
            ToolActionState::Finished {
                duration: Some(duration),
                succeeded: true,
                output,
                ..
            } if *duration >= Duration::from_secs(3) && output == "read"
        ));
        assert_eq!(
            chat.entries
                .iter()
                .filter(|entry| entry.kind == ChatEntryKind::ToolSuccess)
                .count(),
            0
        );
        assert_eq!(
            chat.entries
                .iter()
                .filter(|entry| entry.kind == ChatEntryKind::ToolError)
                .count(),
            0
        );

        tx.send(ChatEvent::ToolCallMade {
            id: "call-c".into(),
            name: "write_file".into(),
            args: serde_json::json!({}),
        })
        .unwrap();
        chat.poll_events();
        chat.agent_busy = true;
        chat.interrupt();

        assert!(matches!(
            chat.entries
                .iter()
                .filter_map(|entry| entry.action.as_ref())
                .next_back(),
            Some(ToolActionState::Finished {
                succeeded: false,
                ..
            })
        ));
        assert!(!chat.agent_busy);
    }
}
