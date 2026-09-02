use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Local;
use kxai_core::chat::{
    CHAT_EVENT_CHANNEL_CAPACITY, ChatBackend, ChatConfig, ChatEvent, ConfirmationAction,
    ConversationalAgent,
};
use kxai_core::tool::{AgentToolRuntime, ChatMessage};
use tokio::sync::mpsc;

use crate::model::thinking::{ThinkingAnimation, ThinkingPattern};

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
}

/// How long a remote session observation stays detached after the user
/// interrupts it, so the TUI does not immediately re-reattach to the same
/// (still-live or freshly-cancelled) session and re-emit the
/// "Attached to live session from another TUI." notification.
const OBSERVATION_SUPPRESS_WINDOW: Duration = Duration::from_secs(4);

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

    pub(crate) fn queued_turn_prompt(&self) -> Option<&str> {
        self.pending_input.as_deref()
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
        });
        self.scroll_to_end();
        self.clear_input();
        self.input_history.push(input.clone());
        self.history_index = None;
        self.history_saved_input.clear();

        self.failed_turn = None;
        self.pending_turn = Some(turn.messages);
        self.pending_input = Some(input);
        self.live_observation_stopped = false;
        self.live_observation_suppressed_until = None;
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
            if self.remote_observation {
                self.live_observation_interrupted = true;
                self.live_observation_suppressed_until =
                    Some(Instant::now() + OBSERVATION_SUPPRESS_WINDOW);
            }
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
            "unknown".to_string()
        } else {
            self.model_name.clone()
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
        if self.remote_observation {
            self.mark_session_messages_synced();
            self.mark_session_token_synced();
            self.mark_session_telemetry_synced();
            self.remote_observation = false;
            self.live_observation_interrupted = true;
            self.live_observation_stopped = true;
            self.live_observation_suppressed_until =
                Some(Instant::now() + OBSERVATION_SUPPRESS_WINDOW);
        }
        self.entries.push(ChatEntry {
            kind: ChatEntryKind::ResponseFooter,
            text: format!(
                "{}|{}|{}|interrupted",
                self.current_agent.name(),
                model,
                elapsed,
            ),
            action: None,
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
        tools: impl Into<AgentToolRuntime>,
        config: ChatConfig,
        model_name: String,
    ) {
        self.backend = backend;
        self.tools = tools.into();
        self.config = config;
        self.invalidate_context_token_estimate();
        self.context_window = self.config.context_window;
        self.model_name = model_name;
        self.last_chat_manifest = None;
        self.thinking_started_at = None;
        self.interrupt_arm_at = None;
        self.live_observation_interrupted = false;
        if let Some(handle) = self.task_handle.take() {
            handle.abort();
        }
        self.notify_info(format!(
            "Switched to {} agent ({})",
            self.current_agent.name(),
            self.model_name
        ));
    }

    pub fn replace_runtime(&mut self, tools: AgentToolRuntime, model_name: String) {
        if !self.agent_busy {
            self.tools = tools;
            self.invalidate_context_token_estimate();
            self.model_name = model_name;
        }
    }

    fn finish_pending_response(&mut self) -> bool {
        let Some(footer) = self.pending_response_footer.take() else {
            return false;
        };

        match self.result_rx.try_recv() {
            Ok(updated) => {
                self.messages = updated.messages;
                self.failed_turn = updated.failed_turn;
                self.invalidate_context_token_estimate();
            }
            Err(tokio::sync::oneshot::error::TryRecvError::Empty) => {
                self.pending_response_footer = Some(footer);
                return false;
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
        self.live_observation_interrupted = false;
        if self.remote_observation {
            self.mark_session_messages_synced();
            self.mark_session_token_synced();
            self.mark_session_telemetry_synced();
            self.remote_observation = false;
        }
        self.entries.push(ChatEntry {
            kind: ChatEntryKind::ResponseFooter,
            text: footer,
            action: None,
        });
        self.scroll_to_end();
        true
    }

    pub(crate) fn observe_remote_turn(
        &mut self,
        initial_messages: Vec<ChatMessage>,
        event_rx: mpsc::Receiver<ChatEvent>,
        result_rx: tokio::sync::oneshot::Receiver<AgentTurnResult>,
        task_handle: tokio::task::JoinHandle<()>,
    ) {
        if self.agent_busy {
            task_handle.abort();
            return;
        }
        self.messages = initial_messages;
        self.invalidate_context_token_estimate();
        self.rebuild_entries_from_messages();
        self.mark_session_messages_synced();
        self.event_rx = event_rx;
        self.result_rx = result_rx;
        self.agent_busy = true;
        self.remote_observation = true;
        self.live_observation_interrupted = false;
        self.live_observation_stopped = false;
        self.live_observation_suppressed_until = None;
        self.thinking_started_at = Some(Instant::now());
        self.retry_status = None;
        self.stream_attempt_entry_start = None;
        self.interrupt_arm_at = None;
        self.thinking_anim = Some(ThinkingAnimation::new(ThinkingPattern::ThinkingSpinner));
        self.last_seen_token_usage = 0;
        self.pending_response_footer = None;
        self.active_failed_turn = None;
        self.active_turn_had_tool = false;
        self.task_handle = Some(task_handle);
    }

    pub fn poll_events(&mut self) -> bool {
        let mut changed = false;
        if self.pending_input.is_some() && !self.agent_busy {
            self.start_processing();
            changed = true;
        }
        changed |= self.finish_pending_response();

        while let Ok(event) = self.event_rx.try_recv() {
            changed = true;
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
                        continue;
                    }
                    self.entries.push(ChatEntry {
                        kind: ChatEntryKind::AssistantToken,
                        text,
                        action: None,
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
                            continue;
                        }
                        self.entries.push(ChatEntry {
                            kind: ChatEntryKind::Thought {
                                duration: Some(duration),
                                expanded: false,
                            },
                            text,
                            action: None,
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
                    });
                }
                ChatEvent::ToolSuccess { id, output } => {
                    if !self.finish_tool_action(&id, true, output.clone()) {
                        self.entries.push(ChatEntry {
                            kind: ChatEntryKind::ToolSuccess,
                            text: output,
                            action: None,
                        });
                    }
                }
                ChatEvent::ToolError { id, name, error } => {
                    if !self.finish_tool_action(&id, false, error.clone()) {
                        self.entries.push(ChatEntry {
                            kind: ChatEntryKind::ToolError,
                            text: format!("{name}: {error}"),
                            action: None,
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
                    self.pending_confirmation = Some(PendingConfirmation {
                        details,
                        name,
                        response_tx: response,
                        selection: 0,
                        ask_text: String::new(),
                        ask_mode: false,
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
        changed |= self.finish_pending_response();
        changed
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
        let conversation_id = self.conversation_id.clone();
        let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        let (done_tx, done_rx) = tokio::sync::oneshot::channel::<AgentTurnResult>();

        self.event_rx = rx;
        self.result_rx = done_rx;
        self.agent_busy = true;
        self.thinking_started_at = Some(Instant::now());
        self.retry_status = None;
        self.stream_attempt_entry_start = None;
        self.interrupt_arm_at = None;
        self.live_observation_interrupted = false;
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
            let mut agent = ConversationalAgent::with_runtime(backend, tools, config);
            agent.conversation.messages = messages;
            agent.conversation.request_context.previous_manifest = previous_manifest;
            agent.conversation.request_context.conversation_id = conversation_id;
            let result = if let Some(failed) = retry {
                agent.restore_failed_turn(failed);
                agent.retry_failed_turn(tx.clone()).await
            } else {
                agent.process_prepared_turn(prepared, tx.clone()).await
            };
            if let Err(e) = result {
                let _ = tx.send(ChatEvent::Error(e)).await;
            }
            let failed_turn = agent.take_failed_turn();
            let _ = done_tx.send(AgentTurnResult {
                messages: agent.conversation.messages,
                failed_turn,
            });
        });
        self.task_handle = Some(handle);
    }

    pub fn advance_thinking(&mut self, elapsed: Duration) -> bool {
        let mut changed = false;
        if let Some(ref mut anim) = self.thinking_anim {
            changed |= anim.advance_elapsed(elapsed);
        }
        for entry in &mut self.entries {
            if let Some(ToolActionState::Running { animation, .. }) = &mut entry.action {
                changed |= animation.advance_elapsed(elapsed);
            }
        }
        changed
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
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use kxai_core::chat::ChatResponse;
    use kxai_core::chat::ChatRetryStatus;
    use kxai_core::chat::LlmRequestContext;
    use kxai_core::tool::ToolDef;
    use kxai_shared::error::ProviderErrorKind;

    struct NoopBackend;

    #[async_trait]
    impl ChatBackend for NoopBackend {
        async fn chat(
            &self,
            _messages: &[ChatMessage],
            _system_prompt: Option<&str>,
            _tools: &[ToolDef],
        ) -> Result<ChatResponse, kxai_core::chat::ChatFailure> {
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

    struct ContextBackend {
        conversation_id: Arc<std::sync::Mutex<Option<String>>>,
    }

    #[async_trait]
    impl ChatBackend for ContextBackend {
        async fn chat(
            &self,
            _messages: &[ChatMessage],
            _system_prompt: Option<&str>,
            _tools: &[ToolDef],
        ) -> Result<ChatResponse, kxai_core::chat::ChatFailure> {
            Ok(ChatResponse {
                content: "ok".into(),
                reasoning: String::new(),
                reasoning_signature: None,
                provider_state: None,
                tool_calls: Vec::new(),
                token_usage: 1,
                telemetry: None,
            })
        }

        async fn chat_with_context(
            &self,
            messages: &[ChatMessage],
            system_prompt: Option<&str>,
            tools: &[ToolDef],
            request_context: &LlmRequestContext,
        ) -> Result<ChatResponse, kxai_core::chat::ChatFailure> {
            *self.conversation_id.lock().unwrap() = request_context.conversation_id.clone();
            self.chat(messages, system_prompt, tools).await
        }
    }

    #[tokio::test]
    async fn bound_persisted_session_reaches_daemon_request_context() {
        let seen = Arc::new(std::sync::Mutex::new(None));
        let mut chat = ChatModel::new(
            Arc::new(ContextBackend {
                conversation_id: seen.clone(),
            }),
            Vec::new(),
            ChatConfig::default(),
        );
        let session_id = uuid::Uuid::now_v7();
        chat.bind_conversation(Some(session_id));
        chat.send("question".into());
        chat.poll_events();

        for _ in 0..20 {
            tokio::task::yield_now().await;
            chat.poll_events();
            if !chat.agent_busy {
                break;
            }
        }

        let expected = session_id.to_string();
        assert_eq!(seen.lock().unwrap().as_deref(), Some(expected.as_str()));
    }

    #[tokio::test]
    async fn remote_observation_updates_loaded_chat_without_rewriting_session() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.messages.push(ChatMessage::user("question"));
        chat.mark_session_messages_synced();
        let (event_tx, event_rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        let (result_tx, result_rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async {});
        chat.observe_remote_turn(
            vec![ChatMessage::user("question")],
            event_rx,
            result_rx,
            task,
        );

        event_tx
            .send(ChatEvent::Token("live answer".into()))
            .await
            .unwrap();
        let _ = result_tx.send(AgentTurnResult {
            messages: vec![
                ChatMessage::user("question"),
                ChatMessage::assistant("live answer"),
            ],
            failed_turn: None,
        });
        event_tx.send(ChatEvent::Done).await.unwrap();
        chat.poll_events();

        assert!(!chat.agent_busy);
        assert_eq!(chat.messages.len(), 2);
        assert_eq!(chat.messages[1].content, "live answer");
        assert!(chat.entries.iter().any(|entry| entry.text == "live answer"));
        assert!(chat.pending_session_messages().is_empty());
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
        let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        chat.event_rx = rx;
        chat.agent_busy = true;
        chat.max_scroll = 12;
        chat.scroll = 4;
        chat.auto_scroll = false;
        assert!(!chat.poll_events());

        tx.try_send(ChatEvent::Token("first streamed row".into()))
            .unwrap();
        assert!(chat.poll_events());

        assert_eq!(chat.scroll, 4);
        assert!(!chat.auto_scroll);

        chat.scroll = chat.max_scroll;
        tx.try_send(ChatEvent::ThoughtDelta("next streamed row".into()))
            .unwrap();
        chat.poll_events();

        assert!(chat.auto_scroll);
    }

    #[test]
    fn completed_thought_events_create_collapsed_rows_and_skip_empty_text() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        chat.event_rx = rx;

        tx.try_send(ChatEvent::ThoughtCompleted {
            text: "   ".into(),
            duration: Duration::from_secs(1),
        })
        .unwrap();
        tx.try_send(ChatEvent::ThoughtDelta("**Checking** ".into()))
            .unwrap();
        chat.poll_events();
        chat.auto_scroll = false;
        assert!(chat.toggle_details(0));
        tx.try_send(ChatEvent::ThoughtDelta("the code".into()))
            .unwrap();
        chat.poll_events();
        assert!(!chat.auto_scroll);

        tx.try_send(ChatEvent::ThoughtCompleted {
            text: "**Checking** the code".into(),
            duration: Duration::from_secs(3),
        })
        .unwrap();
        tx.try_send(ChatEvent::Token("final answer".into()))
            .unwrap();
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
        let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        chat.event_rx = rx;
        chat.agent_busy = true;

        tx.try_send(ChatEvent::Token("discarded".into())).unwrap();
        chat.poll_events();
        tx.try_send(ChatEvent::Retry(ChatRetryStatus {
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

        tx.try_send(ChatEvent::Token("replacement".into())).unwrap();
        chat.poll_events();
        assert!(chat.retry_status_text().is_none());
        assert_eq!(chat.entries.len(), 1);
        assert_eq!(chat.entries[0].text, "replacement");
    }

    #[test]
    fn tool_actions_follow_events_and_cleanup_on_interrupt() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        chat.event_rx = rx;

        for (id, name) in [("call-a", "run_command"), ("call-b", "read_file")] {
            tx.try_send(ChatEvent::ToolCallMade {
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
            }
        }
        chat.advance_thinking(Duration::from_millis(100));
        assert!(chat.entries.iter().filter_map(|entry| entry.action.as_ref()).all(
            |action| matches!(action, ToolActionState::Running { animation, .. } if animation.current() == "⠛")
        ));
        tx.try_send(ChatEvent::ToolSuccess {
            id: "call-b".into(),
            output: "read".into(),
        })
        .unwrap();
        tx.try_send(ChatEvent::ToolError {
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

        tx.try_send(ChatEvent::ToolCallMade {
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

    #[tokio::test]
    async fn interrupt_sets_live_observation_interrupted_for_remote_observation() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        let (event_tx, event_rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        let (result_tx, result_rx) = tokio::sync::oneshot::channel();
        let task = tokio::task::spawn(async {});
        chat.observe_remote_turn(
            vec![],
            event_rx,
            result_rx,
            task,
        );
        chat.agent_busy = true;

        chat.interrupt();

        assert!(chat.live_observation_interrupted);
        assert!(chat.live_observation_stopped);
        assert!(!chat.remote_observation);
        assert!(
            chat.live_observation_suppressed_until
                .is_some_and(|deadline| deadline > Instant::now())
        );
    }

    #[tokio::test]
    async fn arm_interrupt_on_remote_observation_arms_suppression_window() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        let (_event_tx, event_rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        let (_result_tx, result_rx) = tokio::sync::oneshot::channel();
        let task = tokio::task::spawn(async {});
        chat.observe_remote_turn(vec![], event_rx, result_rx, task);
        chat.agent_busy = true;

        chat.arm_interrupt();

        assert!(chat.live_observation_interrupted);
        assert!(
            chat.live_observation_suppressed_until
                .is_some_and(|deadline| deadline > Instant::now())
        );
    }

    #[tokio::test]
    async fn new_observation_clears_previous_suppression_window() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.live_observation_suppressed_until = Some(Instant::now() + Duration::from_secs(4));
        let (_event_tx, event_rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        let (_result_tx, result_rx) = tokio::sync::oneshot::channel();
        let task = tokio::task::spawn(async {});
        chat.observe_remote_turn(vec![], event_rx, result_rx, task);

        assert_eq!(chat.live_observation_suppressed_until, None);
        assert!(!chat.live_observation_interrupted);
    }

    #[test]
    fn sending_local_turn_resumes_stopped_observation() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.live_observation_stopped = true;
        chat.live_observation_suppressed_until = Some(Instant::now() + Duration::from_secs(4));

        assert!(chat.send_prepared(PreparedChatTurn::text("resume".into())));

        assert!(!chat.live_observation_stopped);
        assert_eq!(chat.live_observation_suppressed_until, None);
    }
}
