use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Local;
use kxai_core::chat::{
    CHAT_EVENT_CHANNEL_CAPACITY, ChatBackend, ChatConfig, ChatEvent, ConfirmationAction,
    ConversationalAgent, FailedTurn,
};
use kxai_core::tool::{AgentToolRuntime, ChatMessage};
use tokio::sync::mpsc;

use crate::model::thinking::{ThinkingAnimation, ThinkingPattern};

use super::{
    AgentTurnResult, ChatEntry, ChatEntryKind, ChatModel, PendingResponseFooter, PendingTurnFooter,
    PreparedChatTurn, ToolActionState,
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

        // An abandoned prepared retry joins `messages` exactly once (a prompt
        // already closing history is simply dropped), shifting pending
        // footer anchors past the insertion point along with it.
        if let Some(abandoned) = self.failed_turn.take()
            && !abandoned.prepared.is_empty()
            && abandoned.checkpoint_len == abandoned.turn_start
            && !super::message_tail_matches(&self.messages, &abandoned.prepared)
        {
            let insertion = self.messages.len();
            let merged = abandoned.prepared.len();
            self.messages.extend(abandoned.prepared.iter().cloned());
            self.invalidate_context_token_estimate();
            for footer in &mut self.pending_turn_footers {
                if footer.after_local_count >= insertion {
                    footer.after_local_count = footer.after_local_count.saturating_add(merged);
                }
            }
        }
        // Write-ahead staging: quitting mid-turn still reopens retryable.
        // Completions clear it; interrupt/error re-stage it.
        self.set_pending_retry_turn(Some(turn.messages.clone()), true);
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
        self.pending_input = Some(super::RETRY_QUEUED_INPUT.into());
    }

    pub fn arm_interrupt(&mut self) {
        if self.agent_busy {
            self.interrupt_arm_at = Some(Instant::now());
            if self.remote_observation {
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
        self.abort_active_turn();
        self.terminate_active_turn(Some("interrupted".to_string()));
    }

    /// Fail the active turn because the daemon connection died, keeping the
    /// error marker plus the retryable prompt. Remote observations resolve
    /// through their own attach stream and are left alone.
    pub fn fail_active_turn(&mut self, reason: impl Into<String>) {
        if !self.agent_busy || self.remote_observation {
            return;
        }
        self.abort_active_turn();
        self.terminate_active_turn(Some(format!("error: {}", reason.into())));
    }

    /// Abort the running worker and adopt its pre-turn snapshot as the
    /// staged retry, marking the retry unsafe when tools may already
    /// have run.
    fn abort_active_turn(&mut self) {
        if let Some(handle) = self.task_handle.take() {
            handle.abort();
        }
        if let Some(mut failed) = self.active_failed_turn.take() {
            if self.active_turn_had_tool {
                failed.retry_allowed = false;
            }
            self.failed_turn = Some(failed);
        }
    }

    /// Agent, model and elapsed text identifying the turn just ended.
    fn current_turn_identity(&self) -> (String, String, String) {
        let elapsed = self
            .thinking_started_at
            .map(|t| Self::format_elapsed(t.elapsed()))
            .unwrap_or_else(|| "0s".to_string());
        let model = if self.model_name.is_empty() {
            "unknown".to_string()
        } else {
            self.model_name.clone()
        };
        (self.current_agent.name().to_string(), model, elapsed)
    }

    fn terminate_active_turn(&mut self, status: Option<String>) {
        self.fail_active_tool_actions();
        let (agent, model, elapsed) = self.current_turn_identity();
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
        let was_remote = self.remote_observation;
        if self.remote_observation {
            self.mark_session_messages_synced();
            self.mark_session_token_synced();
            self.mark_session_telemetry_synced();
            self.remote_observation = false;
            self.sever_remote_observation_stream();
        }
        // A terminated observation pauses auto re-observation so the monitor
        // doesn't re-attach to the dying session and replay its death.
        // The next send clears the flags; local-only turns never suppress.
        if was_remote {
            self.live_observation_stopped = true;
            self.live_observation_suppressed_until =
                Some(Instant::now() + OBSERVATION_SUPPRESS_WINDOW);
        }
        // Stage the sidecar BEFORE merging: merging converts the failed turn
        // to checkpoint form, after which there is nothing left to stage.
        if !was_remote {
            self.stage_retry_sidecar();
            self.merge_failed_prompt();
        }
        let text = super::format_turn_footer(&agent, &model, &elapsed, status.as_deref());
        self.entries.push(ChatEntry {
            kind: ChatEntryKind::ResponseFooter,
            text,
            action: None,
        });
        if !was_remote {
            self.pending_turn_footers.push(PendingTurnFooter {
                after_local_count: self.messages.len(),
                agent,
                model,
                elapsed,
                status,
            });
        }
        self.scroll_to_end();
    }

    /// Cut a detached observation's channels. The aborted task may still have
    /// a terminal queued (or send one before it dies); anything arriving
    /// later would be misattributed to a local turn, stacking a
    /// daemon-wrapped duplicate marker — staged to footers.jsonl and
    /// duplicated on every reopen — for the failure just recorded. Queued
    /// messages are adopted first so the prompt persists in order (rebasing
    /// the retry onto the adopted tail); late sends land in dropped buffers.
    /// The locally staged retry is deliberately kept.
    fn sever_remote_observation_stream(&mut self) {
        if let Ok(received) = self.result_rx.try_recv() {
            self.messages = received.messages;
            self.invalidate_context_token_estimate();
            self.rebase_failed_turn_onto_observed();
        }
        let (_, fresh_events) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        self.event_rx = fresh_events;
        let (_, fresh_result) = tokio::sync::oneshot::channel();
        self.result_rx = fresh_result;
    }

    /// Stage the failed turn for the retry sidecar so any number of
    /// close/reopen cycles can still offer the retry.
    /// Prepared-form failures stage their prompt (absent from `messages`);
    /// checkpoint-form failures stage the uncompleted tail (already in
    /// `messages`, re-offered from it on load). Completions have nothing
    /// pending and clear any stale staging.
    pub(super) fn stage_retry_sidecar(&mut self) {
        let (retry, retry_allowed) = match &self.failed_turn {
            Some(failed)
                if !failed.prepared.is_empty()
                    && failed.checkpoint_len == failed.turn_start
                    && self.messages.len() <= failed.turn_start =>
            {
                (Some(failed.prepared.clone()), failed.retry_allowed)
            }
            Some(failed)
                if failed.prepared.is_empty()
                    && failed.turn_start < failed.checkpoint_len
                    && failed.checkpoint_len <= self.messages.len() =>
            {
                (
                    Some(self.messages[failed.turn_start..failed.checkpoint_len].to_vec()),
                    failed.retry_allowed,
                )
            }
            _ => (None, true),
        };
        self.set_pending_retry_turn(retry, retry_allowed);
    }

    /// Merge a failed (interrupted or errored) prepared prompt into
    /// `messages` as plain history, converting the failed turn to checkpoint
    /// form so a retry continues from the existing tail instead of sending
    /// it twice.
    ///
    /// Anchors stay put: this runs before the current turn's footer is
    /// staged, so every earlier footer already sits at or before the
    /// insertion point, and the new footer anchors after the prompt. Left
    /// unmerged, the footer would anchor before its prompt and reopen (or a
    /// later send merging the abandoned prompt) would render it above it.
    fn merge_failed_prompt(&mut self) {
        let Some(mut failed) = self.failed_turn.take() else {
            return;
        };
        if failed.prepared.is_empty()
            || failed.checkpoint_len != failed.turn_start
            || self.messages.len() > failed.turn_start
        {
            self.failed_turn = Some(failed);
            return;
        }
        let prepared = std::mem::take(&mut failed.prepared);
        self.messages.truncate(failed.turn_start);
        let insertion = self.messages.len();
        self.messages.extend(prepared.iter().cloned());
        self.invalidate_context_token_estimate();
        failed.turn_start = insertion.min(failed.turn_start);
        failed.checkpoint_len = self.messages.len();
        self.failed_turn = Some(failed);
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
        // Captured before `remote_observation` is cleared below: observed
        // completions must not disturb locally owned retry/sync state.
        let was_remote = self.remote_observation;

        match self.result_rx.try_recv() {
            Ok(updated) => {
                self.messages = updated.messages;
                // The observer doesn't own retry state: a replayed completion
                // must not clobber a locally staged retry.
                if !(was_remote && updated.failed_turn.is_none() && self.failed_turn.is_some()) {
                    self.failed_turn = updated.failed_turn;
                }
                self.invalidate_context_token_estimate();
            }
            Err(tokio::sync::oneshot::error::TryRecvError::Empty) => {
                self.pending_response_footer = Some(footer);
                return false;
            }
            Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                // The worker died without reporting back: fall back to the
                // pre-turn snapshot so the prompt stays retryable.
                if self.failed_turn.is_none() {
                    if self.active_turn_had_tool
                        && let Some(failed) = self.active_failed_turn.as_mut()
                    {
                        failed.retry_allowed = false;
                    }
                    if let Some(failed) = self.active_failed_turn.take() {
                        self.failed_turn = Some(failed);
                    }
                }
            }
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
        if self.remote_observation {
            self.mark_session_messages_synced();
            self.mark_session_token_synced();
            self.mark_session_telemetry_synced();
            self.remote_observation = false;
        }
        self.entries.push(ChatEntry {
            kind: ChatEntryKind::ResponseFooter,
            text: super::format_turn_footer(
                &footer.agent,
                &footer.model,
                &footer.elapsed,
                footer.status.as_deref(),
            ),
            action: None,
        });
        if !was_remote {
            // Stage before merging, as `terminate_active_turn` does.
            self.stage_retry_sidecar();
            self.merge_failed_prompt();
            self.pending_turn_footers.push(PendingTurnFooter {
                after_local_count: self.messages.len(),
                agent: footer.agent,
                model: footer.model,
                elapsed: footer.elapsed,
                status: footer.status,
            });
        }
        self.scroll_to_end();
        true
    }

    /// Drain a trailing retryable-prompt rendering (separator + user message)
    /// with no message behind it, for re-append after a transcript rebuild.
    /// Trailing footers stay put: the caller's footer keep owns them.
    fn take_trailing_retry_prompt(&mut self) -> Vec<ChatEntry> {
        let prompt = match &self.failed_turn {
            Some(failed)
                if !failed.prepared.is_empty() && failed.checkpoint_len == failed.turn_start =>
            {
                failed
                    .prepared
                    .iter()
                    .find(|message| message.is_direct_user_request())
                    .map(|message| message.content.clone())
            }
            _ => None,
        };
        let Some(prompt) = prompt else {
            return Vec::new();
        };
        let mut end = self.entries.len();
        while end > 0 && self.entries[end - 1].kind == ChatEntryKind::ResponseFooter {
            end -= 1;
        }
        if end == 0
            || self.entries[end - 1].kind != ChatEntryKind::UserMessage
            || self.entries[end - 1].text != prompt
        {
            return Vec::new();
        }
        let mut start = end - 1;
        if start > 0 && self.entries[start - 1].kind == ChatEntryKind::Separator {
            start -= 1;
        }
        self.entries.drain(start..end).collect()
    }

    /// Rebase a prepared retry onto observed messages ending with the same
    /// prompt, so a retry continues from the tail instead of sending it
    /// twice. Returns whether the retry converted (its moved-aside rendering
    /// is then stale).
    fn rebase_failed_turn_onto_observed(&mut self) -> bool {
        let Some(failed) = self.failed_turn.take() else {
            return false;
        };
        let convert = !failed.prepared.is_empty()
            && failed.checkpoint_len == failed.turn_start
            && super::message_tail_matches(&self.messages, &failed.prepared);
        if convert {
            let turn_start = self.messages.len() - failed.prepared.len();
            self.failed_turn = Some(FailedTurn {
                prepared: Vec::new(),
                turn_start,
                checkpoint_len: self.messages.len(),
                retry_allowed: failed.retry_allowed,
            });
            true
        } else {
            self.failed_turn = Some(failed);
            false
        }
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
        // Keep completed-turn footers across the rebuild below so attaching
        // doesn't flash the transcript footerless.
        let kept_footers: Vec<String> = self
            .entries
            .iter()
            .filter(|entry| entry.kind == ChatEntryKind::ResponseFooter)
            .map(|entry| entry.text.clone())
            .collect();
        // A restored retryable prompt has no message behind it, so the
        // rebuild cannot reproduce it: move it aside and re-append it after.
        let kept_prompt = self.take_trailing_retry_prompt();
        let replaced_len = self.messages.len();
        self.messages = initial_messages;
        self.invalidate_context_token_estimate();
        // A converted retry lives on as the observed tail, which the rebuild
        // renders: re-appending the moved-aside prompt would show it twice.
        let prompt_already_observed = self.rebase_failed_turn_onto_observed();
        let kept_prompt = if prompt_already_observed {
            Vec::new()
        } else {
            kept_prompt
        };
        // Pending (unsynced) footers anchor against the replaced transcript:
        // rebase them by the length delta so they keep their relative
        // position instead of pointing at stale indices.
        let delta = self.messages.len() as i64 - replaced_len as i64;
        if delta != 0 {
            for footer in &mut self.pending_turn_footers {
                let rebased = footer.after_local_count as i64 + delta;
                footer.after_local_count = rebased.max(0) as usize;
            }
        }
        self.rebuild_entries_from_messages();
        for text in kept_footers {
            self.entries.push(ChatEntry {
                kind: ChatEntryKind::ResponseFooter,
                text,
                action: None,
            });
        }
        self.entries.extend(kept_prompt);
        self.scroll_to_end();
        self.mark_session_messages_synced();
        self.event_rx = event_rx;
        self.result_rx = result_rx;
        self.agent_busy = true;
        self.remote_observation = true;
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
                    let (agent, model, elapsed) = self.current_turn_identity();
                    self.pending_response_footer = Some(PendingResponseFooter {
                        agent,
                        model,
                        elapsed,
                        status: None,
                    });
                    self.finish_pending_response();
                }
                ChatEvent::Error(ref e) => {
                    self.retry_status = None;
                    self.stream_attempt_entry_start = None;
                    self.fail_active_tool_actions();
                    let (agent, model, elapsed) = self.current_turn_identity();
                    // Canonical interrupted status: a cancelled daemon
                    // observation surfaces as `Error("chat session
                    // interrupted")` but is a clean detach, not a provider
                    // failure. Keep the error channel (callers match on it)
                    // while rendering the same `|interrupted` marker as a
                    // local interrupt so UI grouping/filters stay stable.
                    let status = if e.to_string().contains("chat session interrupted") {
                        "interrupted".to_string()
                    } else {
                        format!("error: {e}")
                    };
                    self.pending_response_footer = Some(PendingResponseFooter {
                        agent,
                        model,
                        elapsed,
                        status: Some(status),
                    });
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
        if retry.is_none() && prepared.is_empty() {
            // Stale queued input with nothing to run (e.g. "/retry" queued
            // while the retryable turn was resolved elsewhere): firing an
            // empty turn would send a content-free request and strand the
            // transcript, so drop it with a notice instead.
            self.notify_warn("Nothing to retry.");
            return;
        }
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
    async fn interrupt_detaches_remote_observation_and_pauses_reattach() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        let (_event_tx, event_rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        let (_result_tx, result_rx) = tokio::sync::oneshot::channel();
        let task = tokio::task::spawn(async {});
        chat.observe_remote_turn(vec![], event_rx, result_rx, task);
        chat.agent_busy = true;

        chat.interrupt();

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
    }

    #[tokio::test]
    async fn observe_remote_turn_preserves_persisted_footers() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.messages.push(ChatMessage::user("q"));
        chat.messages.push(ChatMessage::assistant("a"));
        chat.entries.push(ChatEntry {
            kind: ChatEntryKind::UserMessage,
            text: "q".into(),
            action: None,
        });
        chat.entries.push(ChatEntry {
            kind: ChatEntryKind::AssistantToken,
            text: "a".into(),
            action: None,
        });
        chat.entries.push(ChatEntry {
            kind: ChatEntryKind::ResponseFooter,
            text: "Plan|qwen-1|3s|interrupted".into(),
            action: None,
        });
        let (_event_tx, event_rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        let (_result_tx, result_rx) = tokio::sync::oneshot::channel();
        let task = tokio::task::spawn(async {});

        // Attaching to a live session rebuilds the transcript: completed
        // turns must keep their footers instead of flashing footerless.
        chat.observe_remote_turn(
            vec![ChatMessage::user("q"), ChatMessage::assistant("a")],
            event_rx,
            result_rx,
            task,
        );

        let footers: Vec<&str> = chat
            .entries
            .iter()
            .filter(|entry| entry.kind == ChatEntryKind::ResponseFooter)
            .map(|entry| entry.text.as_str())
            .collect();
        assert_eq!(footers, vec!["Plan|qwen-1|3s|interrupted"]);
        assert!(chat.agent_busy);
        assert!(chat.remote_observation);
    }

    #[tokio::test]
    async fn observe_remote_turn_with_prompt_already_observed_renders_each_once() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        // State as after a local provider error on a single "hello": prompt
        // visible, error marker after it, prepared retry staged behind it.
        chat.entries.push(ChatEntry {
            kind: ChatEntryKind::Separator,
            text: "12:00".into(),
            action: None,
        });
        chat.entries.push(ChatEntry {
            kind: ChatEntryKind::UserMessage,
            text: "hello".into(),
            action: None,
        });
        chat.entries.push(ChatEntry {
            kind: ChatEntryKind::ResponseFooter,
            text: "Ask|big-pickle|0s|error: boom".into(),
            action: None,
        });
        chat.failed_turn = Some(kxai_core::chat::FailedTurn::prepared(
            vec![ChatMessage::user("hello")],
            0,
        ));
        let (_event_tx, event_rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        let (_result_tx, result_rx) = tokio::sync::oneshot::channel();
        let task = tokio::task::spawn(async {});

        // The daemon already holds the prompt, so the rebuild renders it:
        // the moved-aside prompt must not come back a second time, and the
        // trailing error marker must survive exactly once.
        chat.observe_remote_turn(vec![ChatMessage::user("hello")], event_rx, result_rx, task);

        let kinds: Vec<String> = chat
            .entries
            .iter()
            .map(|entry| format!("{:?}|{}", entry.kind, entry.text))
            .collect();
        assert_eq!(
            kinds
                .iter()
                .filter(|line| *line == "UserMessage|hello")
                .count(),
            1,
            "prompt rendered twice: {kinds:?}"
        );
        assert_eq!(
            kinds
                .iter()
                .filter(|line| line.contains("error: boom"))
                .count(),
            1,
            "error marker rendered twice: {kinds:?}"
        );
        let prompt_pos = kinds
            .iter()
            .position(|line| line == "UserMessage|hello")
            .unwrap();
        let footer_pos = kinds
            .iter()
            .position(|line| line.contains("error: boom"))
            .unwrap();
        assert!(
            prompt_pos < footer_pos,
            "marker stays after its prompt: {kinds:?}"
        );
    }

    #[tokio::test]
    async fn observe_remote_turn_keeps_retry_prompt_entry() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        // State as after reopen with a staged retry: prompt entry visible,
        // prepared failed turn behind it, footer above.
        chat.entries.push(ChatEntry {
            kind: ChatEntryKind::Separator,
            text: "12:00".into(),
            action: None,
        });
        chat.entries.push(ChatEntry {
            kind: ChatEntryKind::UserMessage,
            text: "retry me".into(),
            action: None,
        });
        chat.entries.push(ChatEntry {
            kind: ChatEntryKind::ResponseFooter,
            text: "Plan|qwen-1|3s|interrupted".into(),
            action: None,
        });
        chat.failed_turn = Some(kxai_core::chat::FailedTurn::prepared(
            vec![ChatMessage::user("retry me")],
            0,
        ));
        let (_event_tx, event_rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        let (_result_tx, result_rx) = tokio::sync::oneshot::channel();
        let task = tokio::task::spawn(async {});

        // The daemon view does not contain the prompt yet.
        chat.observe_remote_turn(vec![], event_rx, result_rx, task);

        let kinds: Vec<String> = chat
            .entries
            .iter()
            .map(|entry| format!("{:?}|{}", entry.kind, entry.text))
            .collect();
        // Rebuilt transcript keeps the footer, then the retryable prompt.
        let footer_pos = kinds
            .iter()
            .position(|line| line.contains("interrupted"))
            .unwrap();
        let prompt_pos = kinds
            .iter()
            .position(|line| line == "UserMessage|retry me")
            .unwrap();
        assert!(
            footer_pos < prompt_pos,
            "footer stays before the retryable prompt: {kinds:?}"
        );
    }

    #[tokio::test]
    async fn observe_remote_turn_rebases_pending_footer_anchors() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.messages.push(ChatMessage::user("q"));
        // A footer staged but not yet synced, anchored at local len 1.
        chat.pending_turn_footers.push(PendingTurnFooter {
            after_local_count: 1,
            agent: "Plan".into(),
            model: "qwen-1".into(),
            elapsed: "3s".into(),
            status: Some("interrupted".into()),
        });
        let (_event_tx, event_rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        let (_result_tx, result_rx) = tokio::sync::oneshot::channel();
        let task = tokio::task::spawn(async {});

        // The daemon view carries 2 extra messages: the anchor must follow.
        chat.observe_remote_turn(
            vec![
                ChatMessage::user("q"),
                ChatMessage::user("new prompt"),
                ChatMessage::assistant("partial"),
            ],
            event_rx,
            result_rx,
            task,
        );

        assert_eq!(chat.messages.len(), 3);
        assert_eq!(chat.pending_turn_footers().len(), 1);
        assert_eq!(chat.pending_turn_footers()[0].after_local_count, 3);
    }

    #[tokio::test]
    async fn observe_matching_prompt_continues_without_duplicating() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.failed_turn = Some(kxai_core::chat::FailedTurn::prepared(
            vec![ChatMessage::user("retry me")],
            0,
        ));
        let (_event_tx, event_rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        let (_result_tx, result_rx) = tokio::sync::oneshot::channel();
        let task = tokio::task::spawn(async {});

        // The observed transcript already ends with the prepared prompt.
        chat.observe_remote_turn(
            vec![ChatMessage::user("retry me")],
            event_rx,
            result_rx,
            task,
        );

        // End the observation first, as a user stopping the live view would.
        chat.interrupt();
        assert!(!chat.agent_busy);
        chat.retry_last_input();
        for _ in 0..100 {
            tokio::task::yield_now().await;
            chat.poll_events();
            if !chat.agent_busy {
                break;
            }
        }

        assert!(!chat.agent_busy);
        let prompts = chat
            .messages
            .iter()
            .filter(|message| message.content == "retry me")
            .count();
        assert_eq!(prompts, 1, "observed prompt must not be sent twice");
    }

    #[tokio::test]
    async fn observe_missing_prompt_still_sends_it_once() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.failed_turn = Some(kxai_core::chat::FailedTurn::prepared(
            vec![ChatMessage::user("retry me")],
            0,
        ));
        let (_event_tx, event_rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        let (_result_tx, result_rx) = tokio::sync::oneshot::channel();
        let task = tokio::task::spawn(async {});

        // The observed transcript does not contain the prompt.
        chat.observe_remote_turn(
            vec![ChatMessage::assistant("other")],
            event_rx,
            result_rx,
            task,
        );

        // End the observation first, as a user stopping the live view would.
        chat.interrupt();
        assert!(!chat.agent_busy);
        chat.retry_last_input();
        for _ in 0..100 {
            tokio::task::yield_now().await;
            chat.poll_events();
            if !chat.agent_busy {
                break;
            }
        }

        assert!(!chat.agent_busy);
        let prompts = chat
            .messages
            .iter()
            .filter(|message| message.content == "retry me")
            .count();
        assert_eq!(prompts, 1, "missing prompt is sent exactly once");
    }

    #[tokio::test]
    async fn observed_completion_preserves_locally_staged_retry() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.messages.push(ChatMessage::assistant("prior"));
        // State as after reopen with a staged retry: prepared failed turn.
        chat.failed_turn = Some(kxai_core::chat::FailedTurn::prepared(
            vec![ChatMessage::user("retry me")],
            1,
        ));
        chat.set_pending_retry_turn(Some(vec![ChatMessage::user("retry me")]), true);
        chat.mark_retry_turn_synced();
        let (event_tx, event_rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        let (result_tx, result_rx) = tokio::sync::oneshot::channel();
        let task = tokio::task::spawn(async {});
        chat.observe_remote_turn(
            vec![ChatMessage::assistant("prior")],
            event_rx,
            result_rx,
            task,
        );

        // The observed turn completes with no failure of its own.
        let _ = result_tx.send(AgentTurnResult {
            messages: vec![
                ChatMessage::assistant("prior"),
                ChatMessage::assistant("observed answer"),
            ],
            failed_turn: None,
        });
        event_tx.send(ChatEvent::Done).await.unwrap();
        assert!(chat.poll_events());
        for _ in 0..10 {
            tokio::task::yield_now().await;
            chat.poll_events();
            if !chat.agent_busy {
                break;
            }
        }

        // The local retry survives the replayed completion instead of being
        // wiped: still offered in-memory and still staged on disk.
        assert!(!chat.agent_busy);
        chat.retry_last_input();
        assert!(chat.has_queued_turn());
        assert_eq!(
            chat.pending_retry_turn(),
            Some([ChatMessage::user("retry me")].as_slice())
        );
    }

    #[test]
    fn restore_retryable_turn_mirrors_staged_retry_without_dirtying_sync() {
        use crate::session::StagedRetry;

        // Prepared branch: the prompt is absent from history, renders once,
        // and mirrors to the in-memory sidecar as already-synced.
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.restore_retryable_turn(StagedRetry {
            messages: vec![ChatMessage::user("hi")],
            retry_allowed: false,
        });
        assert_eq!(
            chat.pending_retry_turn(),
            Some([ChatMessage::user("hi")].as_slice())
        );
        assert!(!chat.pending_retry_allowed());
        assert!(!chat.retry_turn_needs_sync());
        assert_eq!(
            chat.entries
                .iter()
                .filter(|entry| entry.kind == ChatEntryKind::UserMessage)
                .count(),
            1
        );

        // Checkpoint branch: the prompt is already visible, renders nothing,
        // and still mirrors the staged tail as already-synced.
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.messages.push(ChatMessage::user("hi"));
        chat.restore_retryable_turn(StagedRetry {
            messages: vec![ChatMessage::user("hi")],
            retry_allowed: true,
        });
        assert_eq!(
            chat.pending_retry_turn(),
            Some([ChatMessage::user("hi")].as_slice())
        );
        assert!(chat.pending_retry_allowed());
        assert!(!chat.retry_turn_needs_sync());
        assert!(chat.entries.is_empty());
    }

    #[test]
    fn outputless_restore_renders_prompt_before_its_marker() {
        use crate::session::{StagedRetry, StoredMessage, StoredTurnFooter};

        // No persisted messages: the error marker belongs to the recovered
        // prompt and must read below it, not stranded above it.
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.restore_session(
            Vec::new(),
            0,
            None,
            None,
            vec![StoredTurnFooter {
                after_message_count: 0,
                agent: "Ask".into(),
                model: "big-pickle".into(),
                elapsed: "0s".into(),
                status: Some("error: boom".into()),
            }],
            0,
        );
        chat.restore_retryable_turn(StagedRetry {
            messages: vec![ChatMessage::user("hi")],
            retry_allowed: true,
        });

        let kinds: Vec<String> = chat
            .entries
            .iter()
            .map(|entry| format!("{:?}|{}", entry.kind, entry.text))
            .collect();
        let prompt_pos = kinds
            .iter()
            .position(|line| line == "UserMessage|hi")
            .unwrap();
        let footer_pos = kinds
            .iter()
            .position(|line| line.contains("error: boom"))
            .unwrap();
        assert!(
            prompt_pos < footer_pos,
            "marker stranded above its prompt: {kinds:?}"
        );

        // With real history the recovered prompt is the newest turn and
        // still renders last, below the earlier marker.
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.restore_session(
            vec![StoredMessage {
                timestamp: chrono::Utc::now(),
                message: ChatMessage::user("hi"),
                agent: "Ask".into(),
                model: "big-pickle".into(),
                token_usage: 0,
            }],
            0,
            None,
            None,
            vec![StoredTurnFooter {
                after_message_count: 1,
                agent: "Ask".into(),
                model: "big-pickle".into(),
                elapsed: "0s".into(),
                status: Some("error: boom".into()),
            }],
            0,
        );
        chat.restore_retryable_turn(StagedRetry {
            messages: vec![ChatMessage::user("bye")],
            retry_allowed: true,
        });

        let kinds: Vec<String> = chat
            .entries
            .iter()
            .map(|entry| format!("{:?}|{}", entry.kind, entry.text))
            .collect();
        assert_eq!(kinds.last().unwrap(), "UserMessage|bye");
        assert!(kinds.iter().any(|line| line.contains("error: boom")));
    }

    #[test]
    fn legacy_error_footer_after_completed_turn_moves_below_recovered_prompt() {
        use crate::session::{StagedRetry, StoredMessage, StoredTurnFooter};

        // Sessions written before errors merged their prompt: the error
        // footer shares the completed turn's anchor, ahead of its prompt.
        let stored = |message: ChatMessage| StoredMessage {
            timestamp: chrono::Utc::now(),
            message,
            agent: "Ask".into(),
            model: "big-pickle".into(),
            token_usage: 0,
        };
        let footer = |status: Option<&str>| StoredTurnFooter {
            after_message_count: 2,
            agent: "Ask".into(),
            model: "big-pickle".into(),
            elapsed: "1s".into(),
            status: status.map(Into::into),
        };
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.restore_session(
            vec![
                stored(ChatMessage::user("first")),
                stored(ChatMessage::assistant("answer")),
            ],
            0,
            None,
            None,
            vec![footer(None), footer(Some("error: boom"))],
            0,
        );
        chat.restore_retryable_turn(StagedRetry {
            messages: vec![ChatMessage::user("second")],
            retry_allowed: true,
        });

        let order: Vec<String> = chat
            .entries
            .iter()
            .filter(|entry| {
                matches!(
                    entry.kind,
                    ChatEntryKind::UserMessage | ChatEntryKind::ResponseFooter
                )
            })
            .map(|entry| entry.text.clone())
            .collect();
        assert_eq!(
            order,
            vec![
                "first".to_string(),
                "Ask|big-pickle|1s".into(),
                "second".into(),
                "Ask|big-pickle|1s|error: boom".into(),
            ]
        );
    }

    #[tokio::test]
    async fn detached_observation_terminal_is_adopted_quietly_not_recorded_twice() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        // State as after a local provider error on "hi": prompt visible,
        // error marker after it, prepared retry staged, footer pending sync.
        chat.entries.push(ChatEntry {
            kind: ChatEntryKind::Separator,
            text: "12:00".into(),
            action: None,
        });
        chat.entries.push(ChatEntry {
            kind: ChatEntryKind::UserMessage,
            text: "hi".into(),
            action: None,
        });
        chat.entries.push(ChatEntry {
            kind: ChatEntryKind::ResponseFooter,
            text: "Ask|big-pickle|0s|error: boom".into(),
            action: None,
        });
        chat.failed_turn = Some(kxai_core::chat::FailedTurn::prepared(
            vec![ChatMessage::user("hi")],
            0,
        ));
        chat.set_pending_retry_turn(Some(vec![ChatMessage::user("hi")]), true);
        chat.pending_turn_footers.push(PendingTurnFooter {
            after_local_count: 0,
            agent: "Ask".into(),
            model: "big-pickle".into(),
            elapsed: "0s".into(),
            status: Some("error: boom".into()),
        });
        // A daemon observation of the same failed turn attaches...
        let (event_tx, event_rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        let (result_tx, result_rx) = tokio::sync::oneshot::channel();
        let task = tokio::task::spawn(async {});
        chat.observe_remote_turn(vec![], event_rx, result_rx, task);
        // ...then the user detaches (Esc) while the daemon failure is still
        // in flight, queued behind the abort.
        event_tx
            .try_send(ChatEvent::Error(kxai_core::chat::ChatFailure::invalid(
                "daemon chat error: boom",
            )))
            .unwrap();
        let _ = result_tx.send(AgentTurnResult {
            messages: vec![ChatMessage::user("hi")],
            failed_turn: None,
        });
        chat.interrupt();

        // Detach severs the stream: the queued daemon failure must not stack
        // a second marker under the recorded one...
        let markers = chat
            .entries
            .iter()
            .filter(|entry| {
                entry.kind == ChatEntryKind::ResponseFooter && entry.text.contains("boom")
            })
            .count();
        assert_eq!(markers, 1, "detached failure recorded twice");
        assert_eq!(
            chat.pending_turn_footers.len(),
            1,
            "detached failure staged for persistence"
        );
        // ...but its messages are adopted so the prompt persists in order,
        // and the retry continues from the adopted tail instead of resending.
        assert_eq!(chat.messages, vec![ChatMessage::user("hi")]);
        let failed = chat.failed_turn.as_ref().expect("retry preserved");
        assert!(failed.prepared.is_empty());
        assert_eq!(failed.turn_start, 0);
        assert_eq!(failed.checkpoint_len, 1);
        assert!(failed.retry_allowed);
        // Polling surfaces nothing further from the severed channels.
        assert!(!chat.poll_events());
        assert_eq!(
            chat.entries
                .iter()
                .filter(|entry| {
                    entry.kind == ChatEntryKind::ResponseFooter && entry.text.contains("boom")
                })
                .count(),
            1
        );
    }

    #[test]
    fn stale_queued_retry_drops_instead_of_firing_empty_turn() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        // "/retry" queued, but the retryable turn was resolved elsewhere and
        // no prepared turn exists: there is nothing to run.
        chat.pending_input = Some("retry".into());
        chat.pending_turn = None;
        chat.failed_turn = None;

        chat.poll_events();

        assert!(!chat.agent_busy);
        assert!(chat.pending_input.is_none());
        assert!(
            chat.notifications
                .iter()
                .any(|notice| notice.text.contains("Nothing to retry"))
        );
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

    #[test]
    fn done_event_stages_durable_turn_footer() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        chat.event_rx = rx;
        chat.model_name = "qwen-3".into();
        chat.current_agent = crate::model::chat::AgentType::Plan;
        chat.thinking_started_at = Some(Instant::now());

        tx.try_send(ChatEvent::Done).unwrap();
        assert!(chat.poll_events());

        assert_eq!(
            chat.entries
                .iter()
                .filter(|entry| entry.kind == ChatEntryKind::ResponseFooter)
                .count(),
            1
        );
        assert_eq!(chat.pending_turn_footers().len(), 1);
        let footer = &chat.pending_turn_footers()[0];
        assert_eq!(footer.agent, "Plan");
        assert_eq!(footer.model, "qwen-3");
        assert!(footer.status.is_none());
        assert_eq!(footer.after_local_count, chat.messages.len());
        assert_eq!(footer.footer_text(), chat.entries.last().unwrap().text);
    }

    #[test]
    fn error_event_stages_durable_turn_footer_with_status() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        chat.event_rx = rx;
        chat.model_name = "qwen-3".into();
        chat.thinking_started_at = Some(Instant::now());

        tx.try_send(ChatEvent::Error(kxai_core::chat::ChatFailure::invalid(
            "boom",
        )))
        .unwrap();
        assert!(chat.poll_events());

        assert_eq!(chat.pending_turn_footers().len(), 1);
        let footer = &chat.pending_turn_footers()[0];
        assert!(footer.status.as_deref().unwrap().starts_with("error:"));
        assert!(chat.entries.last().unwrap().text.contains("error:"));
    }

    #[test]
    fn interrupted_error_maps_to_canonical_interrupted_status() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        chat.event_rx = rx;
        chat.model_name = "qwen-3".into();
        chat.thinking_started_at = Some(Instant::now());

        tx.try_send(ChatEvent::Error(kxai_core::chat::ChatFailure::invalid(
            "chat session interrupted",
        )))
        .unwrap();
        assert!(chat.poll_events());

        assert_eq!(chat.pending_turn_footers().len(), 1);
        let footer = &chat.pending_turn_footers()[0];
        assert_eq!(footer.status.as_deref(), Some("interrupted"));
        assert!(chat.entries.last().unwrap().text.ends_with("interrupted"));
    }

    #[test]
    fn interrupt_stages_durable_turn_footer() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.agent_busy = true;
        chat.model_name = "qwen-3".into();
        chat.thinking_started_at = Some(Instant::now());

        chat.interrupt();

        assert_eq!(chat.pending_turn_footers().len(), 1);
        let footer = &chat.pending_turn_footers()[0];
        assert_eq!(footer.status.as_deref(), Some("interrupted"));
        assert!(chat.entries.last().unwrap().text.ends_with("interrupted"));
        // Local-only turns never had a remote session: no suppression.
        assert!(!chat.live_observation_stopped);
        assert!(chat.live_observation_suppressed_until.is_none());
    }

    #[test]
    fn remote_interrupt_pauses_auto_reobservation() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.agent_busy = true;
        chat.remote_observation = true;
        chat.model_name = "qwen-3".into();
        chat.thinking_started_at = Some(Instant::now());

        chat.interrupt();

        // Pauses auto re-observation so the monitor doesn't re-attach to the
        // dying daemon session (transcript flash + replayed footer).
        assert!(chat.live_observation_stopped);
        assert!(chat.live_observation_suppressed_until.is_some());
    }

    #[test]
    fn interrupt_merges_prompt_into_history_and_stages_retry() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.messages.push(ChatMessage::assistant("prior answer"));
        chat.model_name = "qwen-3".into();
        chat.agent_busy = true;
        chat.active_turn_had_tool = false;
        chat.active_failed_turn = Some(kxai_core::chat::FailedTurn::prepared(
            vec![ChatMessage::user("interrupted prompt")],
            1,
        ));
        chat.thinking_started_at = Some(Instant::now());

        chat.interrupt();

        // The prompt joins history immediately so later turns complete
        // around it and reopen renders it; the sidecar still offers retry.
        assert_eq!(chat.messages.len(), 2);
        assert_eq!(chat.messages[1].content, "interrupted prompt");
        assert_eq!(
            chat.pending_retry_turn(),
            Some([ChatMessage::user("interrupted prompt")].as_slice())
        );
        assert!(chat.retry_turn_needs_sync());
        // The interruption footer anchors after the merged prompt.
        assert_eq!(chat.pending_turn_footers().len(), 1);
        assert_eq!(chat.pending_turn_footers()[0].after_local_count, 2);
        assert_eq!(
            chat.pending_turn_footers()[0].status.as_deref(),
            Some("interrupted")
        );
        // Retry stays available in-session, continuing from the tail.
        chat.retry_last_input();
        assert!(chat.has_queued_turn());
    }

    #[test]
    fn second_interrupt_keeps_staged_retry_without_rewriting_it() {
        use kxai_core::chat::FailedTurn;

        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        // State after a merged interrupt + sync: prompt in history,
        // checkpoint retry, sidecar already on disk.
        chat.messages.push(ChatMessage::user("first prompt"));
        chat.failed_turn = Some(FailedTurn {
            prepared: Vec::new(),
            turn_start: 0,
            checkpoint_len: 1,
            retry_allowed: false,
        });
        chat.set_pending_retry_turn(Some(vec![ChatMessage::user("first prompt")]), false);
        chat.mark_retry_turn_synced();
        // Its retry starts and is interrupted again before any output.
        chat.agent_busy = true;
        chat.active_failed_turn = Some(FailedTurn {
            prepared: Vec::new(),
            turn_start: 0,
            checkpoint_len: 1,
            retry_allowed: false,
        });
        chat.thinking_started_at = Some(Instant::now());

        chat.interrupt();

        // The staged retry (including its safety flag) survives instead of
        // being cleared, with no redundant rewrite queued.
        assert_eq!(
            chat.pending_retry_turn(),
            Some([ChatMessage::user("first prompt")].as_slice())
        );
        assert!(!chat.pending_retry_allowed());
        assert!(!chat.retry_turn_needs_sync());
        // A second interrupted marker is still recorded.
        assert_eq!(chat.pending_turn_footers().len(), 1);
        assert_eq!(
            chat.pending_turn_footers()[0].status.as_deref(),
            Some("interrupted")
        );
        // And the retry still works from the existing tail.
        chat.retry_last_input();
        assert!(chat.has_queued_turn());
    }

    #[test]
    fn repeated_interrupts_keep_each_footer_after_its_prompt() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.model_name = "qwen-3".into();
        // First interrupted turn merges its prompt; footer anchors after it.
        chat.agent_busy = true;
        chat.active_failed_turn = Some(kxai_core::chat::FailedTurn::prepared(
            vec![ChatMessage::user("h")],
            0,
        ));
        chat.thinking_started_at = Some(Instant::now());
        chat.interrupt();
        assert_eq!(chat.messages.len(), 1);
        assert_eq!(chat.pending_turn_footers()[0].after_local_count, 1);

        // Second interrupted turn: the earlier footer must NOT shift.
        chat.agent_busy = true;
        chat.active_failed_turn = Some(kxai_core::chat::FailedTurn::prepared(
            vec![ChatMessage::user("e")],
            1,
        ));
        chat.thinking_started_at = Some(Instant::now());
        chat.interrupt();

        assert_eq!(chat.messages.len(), 2);
        let anchors: Vec<usize> = chat
            .pending_turn_footers()
            .iter()
            .map(|footer| footer.after_local_count)
            .collect();
        assert_eq!(anchors, vec![1, 2]);
    }

    #[test]
    fn interrupt_after_tool_merges_prompt_but_marks_retry_uncertain() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.agent_busy = true;
        chat.active_turn_had_tool = true;
        chat.active_failed_turn = Some(kxai_core::chat::FailedTurn::prepared(
            vec![ChatMessage::user("risky prompt")],
            0,
        ));
        chat.thinking_started_at = Some(Instant::now());

        chat.interrupt();

        assert_eq!(chat.messages.len(), 1);
        assert_eq!(chat.messages[0].content, "risky prompt");
        assert_eq!(
            chat.pending_retry_turn(),
            Some([ChatMessage::user("risky prompt")].as_slice())
        );
        assert_eq!(
            chat.pending_turn_footers()[0].status.as_deref(),
            Some("interrupted")
        );
    }

    // Local copy of the shared failing backend: `update::chat::test_support`
    // is not visible from this module.
    struct FailBackend;

    #[async_trait]
    impl ChatBackend for FailBackend {
        async fn chat(
            &self,
            _messages: &[ChatMessage],
            _system_prompt: Option<&str>,
            _tools: &[ToolDef],
        ) -> Result<ChatResponse, kxai_core::chat::ChatFailure> {
            Err(kxai_core::chat::ChatFailure::invalid("boom"))
        }
    }

    #[tokio::test]
    async fn error_truncated_turn_stages_retry_sidecar_for_reopen() {
        let mut chat = ChatModel::new(Arc::new(FailBackend), Vec::new(), ChatConfig::default());
        chat.model_name = "qwen-3".into();
        chat.send("failing prompt".into());

        for _ in 0..100 {
            tokio::task::yield_now().await;
            chat.poll_events();
            if !chat.agent_busy {
                break;
            }
        }

        assert!(!chat.agent_busy);
        // The agent truncated back to the turn start; the prompt then joins
        // history (as on interrupt) and is still staged for the sidecar.
        assert_eq!(chat.messages, vec![ChatMessage::user("failing prompt")]);
        assert_eq!(
            chat.pending_retry_turn(),
            Some([ChatMessage::user("failing prompt")].as_slice())
        );
        assert!(chat.retry_turn_needs_sync());
        assert_eq!(chat.pending_turn_footers().len(), 1);
        let footer = &chat.pending_turn_footers()[0];
        assert!(footer.status.as_deref().unwrap().starts_with("error:"));
        // The error footer anchors after its prompt, never before it.
        assert_eq!(footer.after_local_count, 1);
        // Retry stays available without duplicating the prompt.
        chat.retry_last_input();
        assert!(chat.has_queued_turn());
        for _ in 0..100 {
            tokio::task::yield_now().await;
            chat.poll_events();
            if !chat.agent_busy && !chat.has_queued_turn() {
                break;
            }
        }
        assert_eq!(
            chat.messages
                .iter()
                .filter(|message| message.content == "failing prompt")
                .count(),
            1,
            "retry must not resend the merged prompt"
        );
    }

    #[test]
    fn send_stages_write_ahead_retry_before_worker_starts() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());

        // No poll: the worker never starts and no output exists, yet the
        // prompt is already staged for the sidecar.
        chat.send("queued prompt".into());

        assert!(chat.has_queued_turn());
        assert!(!chat.agent_busy);
        assert_eq!(
            chat.pending_retry_turn(),
            Some([ChatMessage::user("queued prompt")].as_slice())
        );
        assert!(chat.retry_turn_needs_sync());
    }

    #[test]
    fn disconnect_failure_keeps_error_marker_and_retry() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.model_name = "qwen-3".into();
        chat.agent_busy = true;
        chat.active_failed_turn = Some(kxai_core::chat::FailedTurn::prepared(
            vec![ChatMessage::user("doomed prompt")],
            0,
        ));
        chat.thinking_started_at = Some(Instant::now());

        chat.fail_active_turn("daemon disconnected");

        assert!(!chat.agent_busy);
        let footer = chat.entries.last().unwrap();
        assert_eq!(footer.kind, ChatEntryKind::ResponseFooter);
        assert!(footer.text.contains("error: daemon disconnected"));
        assert_eq!(footer.text, chat.pending_turn_footers()[0].footer_text());
        assert_eq!(
            chat.pending_retry_turn(),
            Some([ChatMessage::user("doomed prompt")].as_slice())
        );
        chat.retry_last_input();
        assert!(chat.has_queued_turn());
    }

    #[test]
    fn sending_new_turn_replaces_staged_retry_with_write_ahead() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.agent_busy = true;
        chat.active_failed_turn = Some(kxai_core::chat::FailedTurn::prepared(
            vec![ChatMessage::user("old prompt")],
            0,
        ));
        chat.thinking_started_at = Some(Instant::now());

        chat.interrupt();
        assert_eq!(
            chat.pending_retry_turn(),
            Some([ChatMessage::user("old prompt")].as_slice())
        );

        // A fresh turn abandons the old retry and write-ahead stages the new
        // prompt, so even quitting before the worker starts reopens retryable.
        chat.send("new prompt".into());
        assert!(chat.has_queued_turn());
        assert_eq!(
            chat.pending_retry_turn(),
            Some([ChatMessage::user("new prompt")].as_slice())
        );
        assert!(chat.retry_turn_needs_sync());
    }

    #[test]
    fn send_after_diverged_history_merges_abandoned_prompt() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        // Observation grew history past an abandoned prepared retry whose
        // prompt is absent: sending must still preserve it.
        chat.messages.push(ChatMessage::assistant("foreign answer"));
        chat.failed_turn = Some(kxai_core::chat::FailedTurn::prepared(
            vec![ChatMessage::user("lost prompt")],
            0,
        ));

        chat.send("next".into());

        assert_eq!(chat.messages.len(), 2);
        assert_eq!(chat.messages[1].content, "lost prompt");
    }

    #[test]
    fn send_after_observed_prompt_drops_duplicate_abandon() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        // Observation already picked the prompt up: abandoning must not
        // append it a second time.
        chat.messages.push(ChatMessage::user("same prompt"));
        chat.failed_turn = Some(kxai_core::chat::FailedTurn::prepared(
            vec![ChatMessage::user("same prompt")],
            0,
        ));

        chat.send("next".into());

        assert_eq!(chat.messages.len(), 1);
        assert_eq!(chat.messages[0].content, "same prompt");
    }

    #[test]
    fn interrupt_merges_prompt_before_any_new_send() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.agent_busy = true;
        chat.active_failed_turn = Some(kxai_core::chat::FailedTurn::prepared(
            vec![ChatMessage::user("first prompt")],
            0,
        ));
        chat.thinking_started_at = Some(Instant::now());

        chat.interrupt();

        // The prompt joins history at interrupt time, and the interrupted
        // footer anchors after it — never stranded at position zero.
        assert_eq!(chat.messages.len(), 1);
        assert_eq!(chat.messages[0].content, "first prompt");
        assert_eq!(chat.pending_turn_footers()[0].after_local_count, 1);
        assert_eq!(
            chat.pending_turn_footers()[0].status.as_deref(),
            Some("interrupted")
        );

        // Sending a new turn instead of retrying keeps history intact and
        // stages only the new prompt for the sidecar.
        chat.send("second prompt".into());

        assert_eq!(chat.messages.len(), 1);
        assert_eq!(chat.messages[0].content, "first prompt");
        assert_eq!(chat.pending_turn_footers()[0].after_local_count, 1);
        assert_eq!(
            chat.pending_retry_turn(),
            Some([ChatMessage::user("second prompt")].as_slice())
        );
    }

    #[tokio::test]
    async fn retry_after_interrupt_sends_prompt_once() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.agent_busy = true;
        chat.active_failed_turn = Some(kxai_core::chat::FailedTurn::prepared(
            vec![ChatMessage::user("retry me")],
            0,
        ));
        chat.thinking_started_at = Some(Instant::now());

        chat.interrupt();
        // Prompt merged into history at interrupt time, sidecar staged.
        assert_eq!(chat.messages.len(), 1);
        assert_eq!(
            chat.pending_retry_turn(),
            Some([ChatMessage::user("retry me")].as_slice())
        );

        chat.retry_last_input();
        for _ in 0..100 {
            tokio::task::yield_now().await;
            chat.poll_events();
            if !chat.agent_busy {
                break;
            }
        }

        assert!(!chat.agent_busy);
        let prompts = chat
            .messages
            .iter()
            .filter(|message| message.content == "retry me")
            .count();
        assert_eq!(prompts, 1, "retried prompt must not be duplicated");
        // The completed retry clears the staged sidecar.
        assert_eq!(chat.pending_retry_turn(), None);
        assert!(chat.retry_turn_needs_sync());
    }
}
