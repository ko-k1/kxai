use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Local;
use koteli_core::chat::{
    CHAT_EVENT_CHANNEL_CAPACITY, ChatConfig, ChatEvent, ConfirmationAction, FailedTurn,
};
use koteli_core::tool::{ChatMessage, ToolDef};
use tokio::sync::mpsc;

use crate::model::thinking::{ThinkingAnimation, ThinkingPattern};
use crate::session::StoredTurnLogEntry;

use super::{
    AgentTurnResult, ChatEntry, ChatEntryKind, ChatModel, PendingResponseFooter, PendingTurnFooter,
    PreparedChatTurn, ToolActionState, TurnFooterAnchor, TurnInput, TurnLauncher, TurnRequest,
    TurnStream,
};

pub struct PendingConfirmation {
    /// The question's id: a destructive call's own id, or a completion
    /// gate's.
    pub id: String,
    pub details: String,
    pub name: String,
    pub response_tx: tokio::sync::oneshot::Sender<ConfirmationAction>,
    pub selection: usize,
    pub ask_text: String,
    pub ask_mode: bool,
}

impl PendingConfirmation {
    /// A worker's question, answered in text rather than allowed or denied.
    ///
    /// WHY by name: the client bridge names every typed `WorkerQuestion`
    /// prompt `ask_human` (`chat_agent_event_to_core`), and an older daemon's
    /// `ConfirmRequest` uses the same name.
    pub fn is_question(&self) -> bool {
        self.name == koteli_core::human_question::ASK_HUMAN_TOOL
    }
}

/// How long a remote session observation stays detached after the user
/// interrupts it, so the TUI does not immediately re-reattach to the same
/// (still-live or freshly-cancelled) session and re-emit the
/// "Following this conversation's live turn from another client." notification.
const OBSERVATION_SUPPRESS_WINDOW: Duration = Duration::from_secs(4);

impl ChatModel {
    /// Close the open approval prompt, folding its wait out of its call's
    /// running time.
    pub(crate) fn take_confirmation(&mut self) -> Option<PendingConfirmation> {
        let prompt = self.pending_confirmation.take()?;
        self.set_waiting(&prompt.id, false);
        Some(prompt)
    }

    /// Start or stop the wait on the user for the running call `id`; a
    /// prompt with no running call (a completion gate) changes nothing.
    pub(crate) fn set_waiting(&mut self, id: &str, waiting: bool) {
        let running = self
            .entries
            .iter_mut()
            .rev()
            .find_map(|entry| match &mut entry.action {
                Some(ToolActionState::Running {
                    id: action_id,
                    waited,
                    waiting_since,
                    ..
                }) if action_id == id => Some((waited, waiting_since)),
                _ => None,
            });
        let Some((waited, waiting_since)) = running else {
            return;
        };
        match (waiting, waiting_since.take()) {
            (true, since) => *waiting_since = Some(since.unwrap_or_else(Instant::now)),
            (false, Some(since)) => *waited += since.elapsed(),
            (false, None) => {}
        }
    }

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

        let sent_at = chrono::Utc::now();
        self.push_prompt_separator(sent_at.with_timezone(&Local));
        // The re-rendered transcript keys a prompt by the request it renders.
        if let Some(request) = turn
            .messages
            .iter()
            .rev()
            .find(|message| message.is_direct_user_request())
        {
            self.prompt_times
                .push((super::session::prompt_hash(&request.content), sent_at));
        }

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
        self.terminate_active_turn(Some(super::INTERRUPTED_STATUS.to_string()));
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

    /// Agent, model and elapsed time identifying the turn being closed.
    fn turn_outcome(&self, status: Option<String>) -> PendingResponseFooter {
        let elapsed = self
            .thinking_started_at
            .map(|t| Self::format_elapsed(t.elapsed()))
            .unwrap_or_else(|| "0s".to_string());
        let model = match self.model_display() {
            model if model.is_empty() => "unknown".to_string(),
            model => model,
        };
        PendingResponseFooter {
            agent: self.current_agent.name().to_string(),
            model,
            elapsed,
            status,
        }
    }

    /// End the active turn now (user interrupt, dead connection).
    fn terminate_active_turn(&mut self, status: Option<String>) {
        self.fail_active_tool_actions();
        let outcome = self.turn_outcome(status);
        let was_remote = self.remote_observation;
        self.detach_turn_stream(was_remote);
        // A terminated observation pauses auto re-observation so the monitor
        // doesn't re-attach to the dying session and replay its death.
        // The next send clears the flags; local-only turns never suppress.
        if was_remote {
            self.live_observation_stopped = true;
            self.live_observation_suppressed_until =
                Some(Instant::now() + OBSERVATION_SUPPRESS_WINDOW);
        }
        self.close_turn(outcome);
    }

    /// Cut the ended turn's channels. The aborted worker or observation may
    /// still have events queued (or send some before it dies): tokens would
    /// land below the marker, and a late `Done`/`Error` would close the same
    /// turn a second time — a duplicate footer, staged to footers.jsonl and
    /// duplicated on every reopen. Late sends land in dropped buffers.
    ///
    /// A detached observation first adopts an already-queued result so its
    /// transcript stays current (rebasing the retry onto the adopted tail);
    /// the locally staged retry is deliberately kept. An interrupted local
    /// worker's result is dropped: the interrupt wins.
    fn detach_turn_stream(&mut self, adopt_observed_result: bool) {
        if adopt_observed_result && let Ok(received) = self.result_rx.try_recv() {
            self.messages = received.messages;
            self.invalidate_context_token_estimate();
            self.rebase_failed_turn_onto_observed();
        }
        let (_, fresh_events) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        self.event_rx = fresh_events;
        let (_, fresh_result) = tokio::sync::oneshot::channel();
        self.result_rx = fresh_result;
    }

    /// Close the active turn with its single footer. Every turn end —
    /// completion, failure, interrupt, disconnect, local or observed — goes
    /// through here, so busy state, retry staging and footer recording can
    /// never diverge between paths.
    fn close_turn(&mut self, outcome: PendingResponseFooter) {
        let was_remote = self.remote_observation;
        self.agent_busy = false;
        self.thinking_anim = None;
        self.thinking_started_at = None;
        self.thought_started_at = None;
        self.retry_status = None;
        self.stream_attempt_entry_start = None;
        self.interrupt_arm_at = None;
        self.task_handle = None;
        self.pending_input = None;
        self.pending_turn = None;
        self.pending_response_footer = None;
        self.active_failed_turn = None;
        self.active_turn_had_tool = false;
        self.pending_confirmation = None;
        if was_remote {
            // The observed turn's owner persists its history: an observer
            // must never write it a second time.
            self.mark_session_messages_synced();
            self.mark_session_token_synced();
            self.mark_session_telemetry_synced();
            self.remote_observation = false;
        } else {
            // Stage the sidecar BEFORE merging: merging converts the failed
            // turn to checkpoint form, after which there is nothing to stage.
            self.stage_retry_sidecar();
            self.merge_failed_prompt();
        }
        let log = if was_remote {
            Vec::new()
        } else {
            self.discarded_turn_log()
        };
        self.record_turn_footer(outcome, log, !was_remote);
        self.scroll_to_end();
    }

    /// Render one turn-end footer, anchor it (with the work log of a turn
    /// whose messages were discarded) for transcript rebuilds and, for
    /// locally owned turns, stage it for persistence. The anchor is taken
    /// after any failed-prompt merge, so the footer follows its prompt.
    fn record_turn_footer(
        &mut self,
        outcome: PendingResponseFooter,
        log: Vec<StoredTurnLogEntry>,
        persist: bool,
    ) {
        let text = super::format_turn_footer(
            &outcome.agent,
            &outcome.model,
            &outcome.elapsed,
            outcome.status.as_deref(),
        );
        let after_message_count = self.messages.len();
        let tool_durations_ms = std::mem::take(&mut self.turn_tool_durations_ms);
        self.entries.push(ChatEntry {
            kind: ChatEntryKind::ResponseFooter,
            text: text.clone(),
            action: None,
        });
        self.turn_footers.push(TurnFooterAnchor {
            after_message_count,
            text,
            log: log.clone(),
            tool_durations_ms: tool_durations_ms.clone(),
        });
        if persist {
            self.pending_turn_footers.push(PendingTurnFooter {
                after_local_count: after_message_count,
                agent: outcome.agent,
                model: outcome.model,
                elapsed: outcome.elapsed,
                status: outcome.status,
                log,
                tool_durations_ms,
            });
        }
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

    pub(crate) fn switch_agent(
        &mut self,
        launcher: Arc<dyn TurnLauncher>,
        tool_defs: Vec<ToolDef>,
        config: ChatConfig,
        model_name: String,
    ) {
        self.launcher = launcher;
        self.tool_defs = tool_defs;
        self.config = config;
        self.invalidate_context_token_estimate();
        self.context_window = self.config.context_window;
        self.unhelpful_auto_compaction_reported = false;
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

    /// Swap where turns run and what they are offered, as one unit so the two
    /// always describe the same workspace. A busy tab keeps its current turn's.
    pub(crate) fn replace_turn_runtime(
        &mut self,
        launcher: Arc<dyn TurnLauncher>,
        tool_defs: Vec<ToolDef>,
        model_name: String,
    ) {
        if !self.agent_busy {
            self.launcher = launcher;
            self.tool_defs = tool_defs;
            self.invalidate_context_token_estimate();
            self.model_name = model_name;
        }
    }

    /// Take the daemon's context window and auto-compaction defaults for this
    /// tab's agent. A tab's own `/compact auto` choice still wins.
    ///
    /// WHY: a tab built before the first connection knows no window, and
    /// without one neither the context gauge nor automatic compaction works.
    pub(crate) fn apply_daemon_limits(
        &mut self,
        context_window: Option<u64>,
        auto_compact: bool,
        auto_compact_threshold: u8,
    ) {
        self.config.context_window = context_window;
        self.config.auto_compact = auto_compact;
        self.config.auto_compact_threshold = auto_compact_threshold;
        self.context_window = context_window;
        self.unhelpful_auto_compaction_reported = false;
        self.invalidate_context_token_estimate();
    }

    /// A terminal event arrived: record the outcome, then close the turn as
    /// soon as the worker's result lands. Only an open turn can close, and
    /// only once: anything else would render a second footer for it.
    fn begin_turn_close(&mut self, status: Option<String>) {
        if !self.agent_busy || self.pending_response_footer.is_some() {
            return;
        }
        self.retry_status = None;
        self.stream_attempt_entry_start = None;
        self.fail_active_tool_actions();
        self.pending_response_footer = Some(self.turn_outcome(status));
        self.finish_pending_response();
    }

    fn finish_pending_response(&mut self) -> bool {
        let Some(outcome) = self.pending_response_footer.take() else {
            return false;
        };
        // Captured before `remote_observation` is cleared below: observed
        // completions must not disturb locally owned retry/sync state.
        let was_remote = self.remote_observation;

        match self.result_rx.try_recv() {
            Ok(updated) => {
                self.messages = updated.messages;
                if updated.failed_turn.is_none()
                    && let Some(session_id) = updated.session_id
                {
                    self.remember_undoable_turn(session_id);
                }
                // The observer doesn't own retry state: a replayed completion
                // must not clobber a locally staged retry.
                if !(was_remote && updated.failed_turn.is_none() && self.failed_turn.is_some()) {
                    self.failed_turn = updated.failed_turn;
                }
                self.invalidate_context_token_estimate();
            }
            Err(tokio::sync::oneshot::error::TryRecvError::Empty) => {
                self.pending_response_footer = Some(outcome);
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

        self.close_turn(outcome);
        true
    }

    /// Rebase a prepared retry onto observed messages ending with the same
    /// prompt, so a retry continues from the tail instead of sending it
    /// twice.
    fn rebase_failed_turn_onto_observed(&mut self) {
        let Some(failed) = self.failed_turn.take() else {
            return;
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
        } else {
            self.failed_turn = Some(failed);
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
        let replaced_len = self.messages.len();
        self.messages = initial_messages;
        self.invalidate_context_token_estimate();
        // A converted retry lives on as the observed tail, which the
        // rebuild renders as history instead of as an unsent prompt.
        self.rebase_failed_turn_onto_observed();
        self.reanchor_unsent_prompt_footers(replaced_len);
        // Pending (unsynced) footers keep their anchors: they count messages
        // in the persisted transcript, which the daemon view replaces only
        // in memory (it is marked synced below, never written).
        self.render_transcript();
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
            // WHY: the turn waits while it asks, so a later step of the turn
            // means the question was settled elsewhere — another attached
            // client, or the daemon's expiry. A prompt left open would answer
            // nobody. Delegations running beside the question still report
            // progress and finish; only the asked call's own result settles
            // it then.
            let settles = match &event {
                ChatEvent::ConfirmRequest { .. }
                | ChatEvent::ToolProgress { .. }
                | ChatEvent::ToolOutput { .. }
                | ChatEvent::UserMessage { .. } => false,
                ChatEvent::ToolSuccess { id, .. }
                | ChatEvent::ToolError { id, .. }
                | ChatEvent::PromptResolved { id, .. } => self
                    .pending_confirmation
                    .as_ref()
                    .is_some_and(|pending| pending.id == *id),
                _ => true,
            };
            // WHY told: the prompt closes under the user's eyes; they should
            // know it was answered elsewhere, and how, rather than ignored.
            if settles
                && let ChatEvent::PromptResolved {
                    name, answer, by, ..
                } = &event
            {
                self.notify_info(prompt_resolved_notice(name, answer.as_ref(), by.as_deref()));
            }
            if settles {
                self.pending_confirmation = None;
            }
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
                        self.thought_started_at = Some(Instant::now());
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
                        let details_expanded = self.details_expanded;
                        if let Some(thought) = self.entries.iter_mut().rev().find(|entry| {
                            matches!(
                                entry.kind,
                                ChatEntryKind::Thought {
                                    duration: None,
                                    ..
                                }
                            )
                        }) {
                            // A streamed thought starts expanded; if the user
                            // collapsed it while it ran, keep that choice.
                            // Otherwise a finished thought follows `/details`
                            // and collapses by default.
                            let expanded = matches!(
                                thought.kind,
                                ChatEntryKind::Thought {
                                    expanded: true,
                                    ..
                                }
                            ) && details_expanded;
                            thought.kind = ChatEntryKind::Thought {
                                duration: Some(duration),
                                expanded,
                            };
                            thought.text = text;
                            continue;
                        }
                        self.entries.push(ChatEntry {
                            kind: ChatEntryKind::Thought {
                                duration: Some(duration),
                                expanded: details_expanded,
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
                    let interactive = args
                        .get("interactive")
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(false);
                    let call_id = id.clone();
                    let mut action = ToolActionState::running(id);
                    if let ToolActionState::Running {
                        expanded,
                        interactive: flag,
                        ..
                    } = &mut action
                    {
                        *expanded = self.details_expanded;
                        // Host-mode bash always runs in a real PTY, so any bash
                        // call can prompt for input (sudo, passwd, read -p, y/n).
                        // Route keyboard input to the command's terminal for
                        // every bash call; the `interactive` flag only controls
                        // auto-focus and secret masking. Only set it when no
                        // call is already being answered, so an in-progress
                        // answer is not stolen.
                        if name == "bash" || interactive {
                            *flag = true;
                            if self.interactive_call_id.is_none() {
                                self.interactive_call_id = Some(call_id);
                            }
                        }
                    }
                    self.entries.push(ChatEntry {
                        kind: ChatEntryKind::ToolCall,
                        text: super::tool_call_entry_text(&name, &args),
                        action: Some(action),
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
                ChatEvent::ToolOutput {
                    id,
                    text,
                    total_lines,
                } => {
                    // Snapshots replace the live tail: a replay after a gap
                    // still lands on the newest state, not a stitched one.
                    if let Some(entry) = self.entries.iter_mut().rev().find(|entry| {
                        matches!(
                            &entry.action,
                            Some(ToolActionState::Running { id: action_id, .. })
                                if action_id == &id
                        )
                    }) {
                        let was_interactive = matches!(
                            &entry.action,
                            Some(ToolActionState::Running { interactive: true, .. })
                        );
                        let mask_text = text.clone();
                        if let Some(ToolActionState::Running {
                            output,
                            total_lines: live_lines,
                            ..
                        }) = &mut entry.action
                        {
                            *output = text;
                            *live_lines = total_lines;
                        }
                        if was_interactive {
                            self.refresh_interactive_mask(&mask_text);
                        }
                        self.scroll_to_end();
                    }
                }
                ChatEvent::ToolProgress { text, call_id, .. } => {
                    // Attach to the running tool call so progress collapses
                    // with it once the call finishes. Without one — the turn
                    // ended first — the line is dropped, not orphaned. By id
                    // when the daemon sends one: delegations may run at once.
                    if let Some(entry) = self.entries.iter_mut().rev().find(|entry| {
                        matches!(
                            &entry.action,
                            Some(ToolActionState::Running { id, .. })
                                if call_id.as_ref().is_none_or(|call| call == id)
                        )
                    }) {
                        entry.text.push_str("\n  … ");
                        entry.text.push_str(&text);
                        Self::trim_progress_lines(&mut entry.text);
                        self.scroll_to_end();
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
                    id,
                    name,
                    details,
                    response,
                } => {
                    let mut prompt = PendingConfirmation {
                        id,
                        details,
                        name,
                        response_tx: response,
                        selection: 0,
                        ask_text: String::new(),
                        ask_mode: false,
                    };
                    // WHY straight to the text box: a question wants an
                    // answer, not an allow (ADR-0015 Decision 6).
                    prompt.ask_mode = prompt.is_question();
                    self.set_waiting(&prompt.id, true);
                    self.pending_confirmation = Some(prompt);
                }
                // Settled above: the notice and the closed prompt are all it does.
                ChatEvent::PromptResolved { .. } => {}
                // WHY a notice: the transcript is rebuilt from messages, so
                // who sent another client's turn is told, not stored.
                ChatEvent::UserMessage { by, .. } => {
                    self.notify_info(format!("Message from `{by}`"));
                }
                ChatEvent::Done => {
                    self.clear_interactive_input();
                    self.begin_turn_close(None);
                }
                // Cancellations arrive on the error channel (callers match
                // on it) but render the canonical `interrupted` marker.
                ChatEvent::Error(error) => {
                    self.clear_interactive_input();
                    self.begin_turn_close(Some(super::turn_failure_status(&error.to_string())));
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
        // WHY: the conversation id is how an interrupt cancels the turn where
        // it runs. It is normally the session id, bound by the sync that follows
        // a send; minting one here keeps a turn cancellable when that write
        // failed.
        let conversation_id = self
            .conversation_id
            .get_or_insert_with(|| uuid::Uuid::now_v7().to_string())
            .clone();
        let input = match retry.clone() {
            Some(failed) => TurnInput::Retry(failed),
            None => TurnInput::Fresh(prepared.clone()),
        };
        let TurnStream {
            events,
            result,
            task,
        } = self.launcher.launch(TurnRequest {
            history: messages.clone(),
            input,
            // WHY from the choice: the config is rebuilt on an agent switch,
            // the choice is not.
            config: ChatConfig {
                reasoning_effort: self.model_choice.effort,
                ..self.config.clone()
            },
            previous_manifest: self.last_chat_manifest.clone(),
            conversation_id,
            model_profile: self.model_choice.profile.clone(),
            model: self.model_choice.model_id.clone(),
            // WHY taken: sent once, so a later switch by another client is
            // not overwritten by this tab's older choice.
            unattended: self.unattended_next.take(),
        });

        self.event_rx = events;
        self.result_rx = result;
        self.agent_busy = true;
        self.thinking_started_at = Some(Instant::now());
        self.retry_status = None;
        self.stream_attempt_entry_start = None;
        self.interrupt_arm_at = None;
        self.thinking_anim = Some(ThinkingAnimation::new(ThinkingPattern::ThinkingSpinner));
        self.last_seen_token_usage = 0;
        self.pending_response_footer = None;
        self.active_failed_turn = retry.clone().or_else(|| {
            Some(koteli_core::chat::FailedTurn::prepared(
                prepared.clone(),
                messages.len(),
            ))
        });
        self.active_turn_had_tool = false;
        self.task_handle = Some(task);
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
        let Some(ToolActionState::Running {
            started_at,
            expanded,
            waited,
            waiting_since,
            ..
        }) = &entry.action
        else {
            return false;
        };
        let duration = super::entry::running_elapsed(*started_at, *waited, *waiting_since);
        entry.action = Some(ToolActionState::Finished {
            duration: Some(duration),
            succeeded,
            output,
            // A block the user expanded while it ran stays open when it
            // settles; file mutations keep their existing default.
            expanded: *expanded || super::tool_expanded_by_default(&entry.text),
        });
        self.turn_tool_durations_ms
            .insert(id.to_string(), super::duration_to_millis(duration));
        // A call the user was answering is done: drop the ephemeral input
        // state so the composer returns to the chat draft.
        if self.interactive_call_id.as_deref() == Some(id) {
            self.clear_interactive_input();
        }
        true
    }

    /// Words that, at the end of a prompt line, mean the command is asking for a
    /// secret. The composer masks its buffer while one of these is on screen.
    const SECRET_PROMPT_VOCAB: &[&str] = &[
        "password",
        "passphrase",
        "passwd",
        "secret",
        "token",
        "api key",
        "pin",
        "[sudo]",
    ];

    /// Clear the ephemeral bash input state without sending anything. The
    /// command keeps running; the user detached with Ctrl+X.
    pub(crate) fn clear_interactive_input(&mut self) {
        self.interactive_call_id = None;
        self.interactive_buffer.clear();
        self.interactive_masked = false;
    }

    /// Refresh whether the composer should mask the typed buffer based on the
    /// last non-empty live output line of the active interactive call.
    fn refresh_interactive_mask(&mut self, output: &str) {
        let last = output
            .lines()
            .rev()
            .find(|line| !line.trim().is_empty())
            .map(|line| line.trim().to_ascii_lowercase())
            .unwrap_or_default();
        self.interactive_masked = Self::SECRET_PROMPT_VOCAB
            .iter()
            .any(|word| last.contains(word));
    }

    /// Most lines kept on a running tool-call entry: its heading plus progress.
    ///
    /// WHY: a ten-minute delegation sampled at 1 Hz appends hundreds of lines.
    /// The entry is a status hint; the full story arrives with the tool result.
    /// The heading (first line) always survives the trim.
    const MAX_TOOL_ENTRY_LINES: usize = 21;

    /// Keep a running tool-call entry's heading plus its newest progress lines.
    fn trim_progress_lines(text: &mut String) {
        if text.lines().count() <= Self::MAX_TOOL_ENTRY_LINES {
            return;
        }
        let mut lines = text.lines();
        let heading = lines.next().unwrap_or_default().to_owned();
        let tail: Vec<&str> = lines.collect();
        let keep = &tail[tail.len().saturating_sub(Self::MAX_TOOL_ENTRY_LINES - 1)..];
        *text = std::iter::once(heading.as_str())
            .chain(keep.iter().copied())
            .collect::<Vec<_>>()
            .join("\n");
    }

    fn fail_active_tool_actions(&mut self) {
        for entry in &mut self.entries {
            let Some(ToolActionState::Running {
                id,
                started_at,
                expanded,
                ..
            }) = &entry.action
            else {
                continue;
            };
            let duration = started_at.elapsed();
            self.turn_tool_durations_ms
                .insert(id.clone(), super::duration_to_millis(duration));
            entry.action = Some(ToolActionState::Finished {
                duration: Some(duration),
                succeeded: false,
                output: String::new(),
                expanded: *expanded || super::tool_expanded_by_default(&entry.text),
            });
        }
    }
}

/// What the user is told when a prompt closes because it was settled
/// outside this tab.
fn prompt_resolved_notice(
    name: &str,
    answer: Option<&ConfirmationAction>,
    by: Option<&str>,
) -> String {
    let decision = answer.map(|answer| match answer {
        ConfirmationAction::AllowOnce
        | ConfirmationAction::AllowSession
        | ConfirmationAction::AllowDir => koteli_protocol::PromptDecision::Allowed,
        ConfirmationAction::AskAgent(_) => koteli_protocol::PromptDecision::Answered,
        ConfirmationAction::Deny => koteli_protocol::PromptDecision::Denied,
    });
    // WHY the shared sentence: every client words a settled prompt alike.
    koteli_protocol::prompt_settled_text(name, decision, by)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// F15: a call's running time leaves out the time its approval prompt
    /// waited on the user, and the composer and heading say it waits.
    #[test]
    fn an_approval_wait_is_left_out_of_the_calls_running_time() {
        use std::time::{Duration, Instant};
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        let mut action = ToolActionState::running("call-1".into());
        if let ToolActionState::Running { started_at, .. } = &mut action {
            *started_at = Instant::now() - Duration::from_secs(10);
        }
        chat.entries.push(ChatEntry {
            kind: ChatEntryKind::ToolCall,
            text: r#"[run_coding_task] {"description":"add sub"}"#.into(),
            action: Some(action),
        });
        let (response_tx, _rx) = tokio::sync::oneshot::channel();
        chat.set_waiting("call-1", true);
        chat.pending_confirmation = Some(PendingConfirmation {
            id: "call-1".into(),
            details: String::new(),
            name: "run_coding_task".into(),
            response_tx,
            selection: 0,
            ask_text: String::new(),
            ask_mode: false,
        });
        // Six seconds of the ten went to the prompt.
        let Some(ToolActionState::Running { waiting_since, .. }) = &mut chat.entries[0].action
        else {
            panic!("expected a running call");
        };
        *waiting_since = Some(Instant::now() - Duration::from_secs(6));

        let prompt = chat.take_confirmation().unwrap();

        assert_eq!(prompt.id, "call-1");
        let Some(ToolActionState::Running {
            started_at,
            waited,
            waiting_since,
            ..
        }) = &chat.entries[0].action
        else {
            panic!("expected a running call");
        };
        assert_eq!(*waiting_since, None);
        let ran = super::super::entry::running_elapsed(*started_at, *waited, None);
        assert!(
            (Duration::from_millis(3_900)..Duration::from_millis(4_500)).contains(&ran),
            "ran {ran:?}, waited {waited:?}"
        );
    }
    use async_trait::async_trait;
    use koteli_core::chat::ChatBackend;
    use koteli_core::chat::ChatResponse;
    use koteli_core::chat::ChatRetryStatus;
    use koteli_core::chat::LlmRequestContext;
    use koteli_core::tool::ToolDef;
    use koteli_shared::error::ProviderErrorKind;

    /// Render a footer together with its anchor, as a closed turn does.
    fn push_footer(chat: &mut ChatModel, after_message_count: usize, text: &str) {
        chat.entries.push(ChatEntry {
            kind: ChatEntryKind::ResponseFooter,
            text: text.into(),
            action: None,
        });
        chat.turn_footers.push(TurnFooterAnchor {
            after_message_count,
            text: text.into(),
            log: Vec::new(),
            tool_durations_ms: Default::default(),
        });
    }

    /// A worker's question opens in its answer box; a tool's prompt opens
    /// on its buttons.
    #[test]
    fn a_workers_question_opens_ready_for_a_text_answer() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        chat.event_rx = rx;
        for (name, question) in [("ask_human", true), ("write_file", false)] {
            let (response, _answer) = tokio::sync::oneshot::channel();
            tx.try_send(ChatEvent::ConfirmRequest {
                id: format!("{name}-1"),
                name: name.into(),
                details: "Which marker?".into(),
                response,
            })
            .unwrap();
            chat.poll_events();

            let prompt = chat.pending_confirmation.take().unwrap();
            assert_eq!(prompt.is_question(), question, "{name}");
            assert_eq!(prompt.ask_mode, question, "{name}");
        }
    }

    #[test]
    fn a_later_step_closes_a_confirmation_answered_elsewhere() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        chat.event_rx = rx;
        let (response, _answer) = tokio::sync::oneshot::channel();
        tx.try_send(ChatEvent::ConfirmRequest {
            id: "c1".into(),
            name: "write_file".into(),
            details: "notes.txt".into(),
            response,
        })
        .unwrap();
        chat.poll_events();
        assert!(chat.pending_confirmation.is_some());

        // Another client answered (or the daemon expired it): the turn moved on.
        tx.try_send(ChatEvent::ToolError {
            id: "c1".into(),
            name: "write_file".into(),
            error: "denied".into(),
        })
        .unwrap();
        chat.poll_events();

        assert!(chat.pending_confirmation.is_none());
    }

    #[test]
    fn details_before_a_tool_call_expands_the_new_call_through_settlement() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        chat.event_rx = rx;

        // Nothing exists yet: the first `/details` must still become the
        // preference the next call starts with.
        assert!(chat.toggle_all_details());

        tx.try_send(ChatEvent::ToolCallMade {
            id: "call-1".into(),
            name: "bash".into(),
            args: serde_json::json!({"command": "make"}),
        })
        .unwrap();
        tx.try_send(ChatEvent::ToolOutput {
            id: "call-1".into(),
            text: "one\ntwo\nthree\nfour\nfive\n".into(),
            total_lines: 5,
        })
        .unwrap();
        chat.poll_events();
        assert!(
            matches!(
                chat.entries[0].action,
                Some(ToolActionState::Running { expanded: true, .. })
            ),
            "a running call started after /details must show its whole tail"
        );

        tx.try_send(ChatEvent::ToolSuccess {
            id: "call-1".into(),
            output: "exit code: 0\n\nstdout:\none\ntwo\nthree\nfour\nfive\n".into(),
        })
        .unwrap();
        chat.poll_events();
        assert!(
            matches!(
                chat.entries[0].action,
                Some(ToolActionState::Finished { expanded: true, .. })
            ),
            "the call must stay expanded when it settles"
        );
    }

    #[test]
    fn details_before_a_completed_thought_keeps_it_expanded() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        chat.event_rx = rx;

        assert!(chat.toggle_all_details());
        tx.try_send(ChatEvent::ThoughtCompleted {
            text: "checking the parser".into(),
            duration: Duration::from_secs(1),
        })
        .unwrap();
        chat.poll_events();

        assert!(
            matches!(
                chat.entries[0].kind,
                ChatEntryKind::Thought {
                    duration: Some(_),
                    expanded: true
                }
            ),
            "a completed thought started after /details must stay expanded"
        );
    }

    #[test]
    fn details_off_before_a_tool_call_keeps_the_new_call_folded() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        chat.event_rx = rx;

        assert!(chat.toggle_all_details());
        assert!(chat.toggle_all_details());
        tx.try_send(ChatEvent::ToolCallMade {
            id: "call-1".into(),
            name: "bash".into(),
            args: serde_json::json!({"command": "make"}),
        })
        .unwrap();
        chat.poll_events();

        assert!(
            matches!(
                chat.entries[0].action,
                Some(ToolActionState::Running {
                    expanded: false,
                    ..
                })
            ),
            "turning /details off must fold later calls again"
        );
    }

    #[test]
    fn details_between_a_call_start_and_its_first_output_expands_it() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        chat.event_rx = rx;

        tx.try_send(ChatEvent::ToolCallMade {
            id: "call-1".into(),
            name: "bash".into(),
            args: serde_json::json!({"command": "make"}),
        })
        .unwrap();
        chat.poll_events();
        assert!(
            matches!(
                chat.entries[0].action,
                Some(ToolActionState::Running {
                    expanded: false,
                    ..
                })
            ),
            "a call starts folded by default"
        );

        assert!(chat.toggle_all_details());
        assert!(
            matches!(
                chat.entries[0].action,
                Some(ToolActionState::Running { expanded: true, .. })
            ),
            "an outputless running call must follow /details"
        );

        tx.try_send(ChatEvent::ToolOutput {
            id: "call-1".into(),
            text: "one\ntwo\n".into(),
            total_lines: 2,
        })
        .unwrap();
        chat.poll_events();
        assert!(
            matches!(
                chat.entries[0].action,
                Some(ToolActionState::Running { expanded: true, .. })
            ),
            "the first output must arrive expanded"
        );

        tx.try_send(ChatEvent::ToolSuccess {
            id: "call-1".into(),
            output: "exit code: 0\n\nstdout:\none\ntwo\n".into(),
        })
        .unwrap();
        chat.poll_events();
        assert!(
            matches!(
                chat.entries[0].action,
                Some(ToolActionState::Finished { expanded: true, .. })
            ),
            "the call must stay expanded when it settles"
        );
    }

    #[test]
    fn details_off_between_a_call_start_and_its_first_output_folds_it() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        chat.event_rx = rx;

        assert!(chat.toggle_all_details());
        tx.try_send(ChatEvent::ToolCallMade {
            id: "call-1".into(),
            name: "bash".into(),
            args: serde_json::json!({"command": "make"}),
        })
        .unwrap();
        chat.poll_events();
        assert!(
            matches!(
                chat.entries[0].action,
                Some(ToolActionState::Running { expanded: true, .. })
            ),
            "the call follows the enabled preference"
        );

        assert!(chat.toggle_all_details());
        assert!(
            matches!(
                chat.entries[0].action,
                Some(ToolActionState::Running {
                    expanded: false,
                    ..
                })
            ),
            "turning /details off must fold an outputless running call"
        );

        tx.try_send(ChatEvent::ToolOutput {
            id: "call-1".into(),
            text: "one\ntwo\n".into(),
            total_lines: 2,
        })
        .unwrap();
        chat.poll_events();
        assert!(
            matches!(
                chat.entries[0].action,
                Some(ToolActionState::Running {
                    expanded: false,
                    ..
                })
            ),
            "the first output must arrive folded"
        );

        tx.try_send(ChatEvent::ToolSuccess {
            id: "call-1".into(),
            output: "exit code: 0\n\nstdout:\none\ntwo\n".into(),
        })
        .unwrap();
        chat.poll_events();
        assert!(
            matches!(
                chat.entries[0].action,
                Some(ToolActionState::Finished {
                    expanded: false,
                    ..
                })
            ),
            "the call must stay folded when it settles"
        );
    }

    #[test]
    fn completing_a_streamed_thought_keeps_a_manual_collapse() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        chat.event_rx = rx;

        assert!(chat.toggle_all_details());
        tx.try_send(ChatEvent::ThoughtDelta("checking".into()))
            .unwrap();
        chat.poll_events();
        assert!(chat.toggle_details(0));

        tx.try_send(ChatEvent::ThoughtCompleted {
            text: "checking".into(),
            duration: Duration::from_secs(1),
        })
        .unwrap();
        chat.poll_events();

        assert!(
            matches!(
                chat.entries[0].kind,
                ChatEntryKind::Thought {
                    duration: Some(_),
                    expanded: false
                }
            ),
            "a manually collapsed stream must stay collapsed"
        );
    }

    #[test]
    fn completing_a_streamed_thought_collapses_it_when_details_are_off() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        chat.event_rx = rx;

        tx.try_send(ChatEvent::ThoughtDelta("checking".into()))
            .unwrap();
        chat.poll_events();
        assert!(matches!(
            chat.entries[0].kind,
            ChatEntryKind::Thought {
                duration: None,
                expanded: true
            }
        ));

        tx.try_send(ChatEvent::ThoughtCompleted {
            text: "checking".into(),
            duration: Duration::from_secs(1),
        })
        .unwrap();
        chat.poll_events();

        assert!(
            matches!(
                chat.entries[0].kind,
                ChatEntryKind::Thought {
                    duration: Some(_),
                    expanded: false
                }
            ),
            "a finished thought collapses when /details is off"
        );
    }

    #[tokio::test]
    async fn a_launched_turn_always_has_a_conversation_to_cancel_by() {
        let mut unbound = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        assert!(unbound.conversation_id().is_none());
        unbound.send("hello".into());
        unbound.poll_events();

        let mut bound = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        let session_id = uuid::Uuid::now_v7();
        bound.bind_conversation(Some(session_id));
        bound.send("hello".into());
        bound.poll_events();

        assert!(
            unbound.conversation_id().is_some(),
            "an interrupt needs an id to cancel the daemon turn by"
        );
        assert_eq!(
            bound.conversation_id(),
            Some(session_id.to_string().as_str()),
            "a bound session keeps its own id"
        );
    }

    struct NoopBackend;

    #[async_trait]
    impl ChatBackend for NoopBackend {
        async fn chat(
            &self,
            _messages: &[ChatMessage],
            _system_prompt: Option<&str>,
            _tools: &[ToolDef],
        ) -> Result<ChatResponse, koteli_core::chat::ChatFailure> {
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
        ) -> Result<ChatResponse, koteli_core::chat::ChatFailure> {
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
        ) -> Result<ChatResponse, koteli_core::chat::ChatFailure> {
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
            session_id: None,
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
                assert_eq!(animation.current(), "⠋");
                *started_at = Instant::now() - Duration::from_secs(3);
            }
        }
        chat.advance_thinking(Duration::from_millis(100));
        assert!(chat.entries.iter().filter_map(|entry| entry.action.as_ref()).all(
            |action| matches!(action, ToolActionState::Running { animation, .. } if animation.current() == "⠙")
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

        // Every call the turn ran, finished or cut off, is timed on the footer
        // that gets persisted, so a reopened session can show the durations.
        let footer = chat
            .pending_turn_footers
            .last()
            .expect("interrupt stages a footer");
        let timed: Vec<_> = footer
            .tool_durations_ms
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(timed, ["call-a", "call-b", "call-c"]);
        assert!(footer.tool_durations_ms["call-b"] >= 3_000);
        assert!(chat.turn_tool_durations_ms.is_empty());
    }

    #[test]
    fn interactive_bash_call_auto_focuses_the_composer() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        chat.event_rx = rx;

        tx.try_send(ChatEvent::ToolCallMade {
            id: "call-1".into(),
            name: "bash".into(),
            args: serde_json::json!({ "command": "sudo -v", "interactive": true }),
        })
        .unwrap();
        chat.poll_events();

        // Auto-focused: any key types into the buffer, no Ctrl+X needed.
        assert_eq!(chat.interactive_call_id.as_deref(), Some("call-1"));

        // A non-interactive call does not steal the focus.
        tx.try_send(ChatEvent::ToolCallMade {
            id: "call-2".into(),
            name: "read_file".into(),
            args: serde_json::json!({}),
        })
        .unwrap();
        chat.poll_events();
        assert_eq!(chat.interactive_call_id.as_deref(), Some("call-1"));

        // Finishing the call clears the ephemeral input state.
        tx.try_send(ChatEvent::ToolSuccess {
            id: "call-1".into(),
            output: "exit code: 0\n".into(),
        })
        .unwrap();
        chat.poll_events();
        assert_eq!(chat.interactive_call_id, None);
    }

    #[test]
    fn live_output_replaces_the_running_tail_and_settles_into_the_result() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        chat.event_rx = rx;

        tx.try_send(ChatEvent::ToolCallMade {
            id: "call-1".into(),
            name: "bash".into(),
            args: serde_json::json!({ "command": "make" }),
        })
        .unwrap();
        chat.poll_events();

        tx.try_send(ChatEvent::ToolOutput {
            id: "call-1".into(),
            text: "one\ntwo\n".into(),
            total_lines: 2,
        })
        .unwrap();
        chat.poll_events();
        assert!(matches!(
            &chat.entries[0].action,
            Some(ToolActionState::Running {
                output,
                total_lines: 2,
                ..
            }) if output == "one\ntwo\n"
        ));

        // A snapshot replaces the previous tail rather than stacking frames.
        tx.try_send(ChatEvent::ToolOutput {
            id: "call-1".into(),
            text: "one\ntwo\nthree\n".into(),
            total_lines: 3,
        })
        .unwrap();
        chat.poll_events();
        assert!(matches!(
            &chat.entries[0].action,
            Some(ToolActionState::Running {
                output,
                total_lines: 3,
                ..
            }) if output == "one\ntwo\nthree\n"
        ));

        // A stale snapshot for another call does not touch this one.
        tx.try_send(ChatEvent::ToolOutput {
            id: "call-2".into(),
            text: "other\n".into(),
            total_lines: 1,
        })
        .unwrap();
        chat.poll_events();
        assert!(matches!(
            &chat.entries[0].action,
            Some(ToolActionState::Running { output, .. }) if output == "one\ntwo\nthree\n"
        ));

        tx.try_send(ChatEvent::ToolSuccess {
            id: "call-1".into(),
            output: "exit code: 0\nstdout:\none\ntwo\nthree".into(),
        })
        .unwrap();
        chat.poll_events();
        assert!(matches!(
            &chat.entries[0].action,
            Some(ToolActionState::Finished { output, .. })
                if output == "exit code: 0\nstdout:\none\ntwo\nthree"
        ));
    }

    #[test]
    fn delegation_progress_attaches_to_the_running_tool_call() {
        use koteli_shared::id::TaskId;

        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        chat.event_rx = rx;

        tx.try_send(ChatEvent::ToolCallMade {
            id: "call-1".into(),
            name: "run_coding_task".into(),
            args: serde_json::json!({}),
        })
        .unwrap();
        chat.poll_events();
        assert_eq!(chat.entries.len(), 1);

        tx.try_send(ChatEvent::ToolProgress {
            task_id: TaskId::new(),
            text: "worker thinking".into(),
            call_id: None,
        })
        .unwrap();
        chat.poll_events();

        assert_eq!(chat.entries.len(), 1, "progress never opens its own entry");
        assert!(chat.entries[0].text.contains("worker thinking"));
        assert!(
            matches!(
                &chat.entries[0].action,
                Some(ToolActionState::Running { .. })
            ),
            "the call still runs"
        );

        tx.try_send(ChatEvent::ToolSuccess {
            id: "call-1".into(),
            output: "merged".into(),
        })
        .unwrap();
        chat.poll_events();

        assert!(
            chat.entries[0].text.contains("worker thinking"),
            "finishing keeps the streamed trace"
        );
    }

    #[test]
    fn concurrent_delegations_each_get_their_own_progress() {
        use koteli_shared::id::TaskId;

        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        chat.event_rx = rx;
        for id in ["call-a", "call-b"] {
            tx.try_send(ChatEvent::ToolCallMade {
                id: id.into(),
                name: "run_coding_task".into(),
                args: serde_json::json!({}),
            })
            .unwrap();
        }
        tx.try_send(ChatEvent::ToolProgress {
            task_id: TaskId::new(),
            text: "first task".into(),
            call_id: Some("call-a".into()),
        })
        .unwrap();
        chat.poll_events();

        assert!(chat.entries[0].text.contains("first task"));
        assert!(!chat.entries[1].text.contains("first task"));
    }

    #[test]
    fn a_question_outlives_what_other_delegations_report() {
        use koteli_shared::id::TaskId;

        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        chat.event_rx = rx;
        let (response, _answer) = tokio::sync::oneshot::channel();
        tx.try_send(ChatEvent::ConfirmRequest {
            id: "gate-1".into(),
            name: "completion_gate".into(),
            details: "commit?".into(),
            response,
        })
        .unwrap();
        tx.try_send(ChatEvent::ToolProgress {
            task_id: TaskId::new(),
            text: "other task".into(),
            call_id: Some("call-b".into()),
        })
        .unwrap();
        tx.try_send(ChatEvent::ToolSuccess {
            id: "call-b".into(),
            output: "merged".into(),
        })
        .unwrap();
        chat.poll_events();
        assert!(chat.pending_confirmation.is_some(), "still asking");

        tx.try_send(ChatEvent::Token("next".into())).unwrap();
        chat.poll_events();
        assert!(chat.pending_confirmation.is_none(), "the turn moved on");
    }

    /// A prompt settled in another client, by automation, or by its expiry
    /// closes at once and says so; a resolution of some other prompt leaves
    /// this one open (ADR-0015 Decision 5).
    #[test]
    fn a_prompt_settled_elsewhere_closes_and_says_how() {
        let allow = || Some(ConfirmationAction::AllowOnce);
        let deny = || Some(ConfirmationAction::Deny);
        let none = || None;
        /// How a prompt was settled: the answer, who gave it, what is told.
        type Case<'a> = (fn() -> Option<ConfirmationAction>, Option<&'a str>, &'a str);
        let cases: [Case; 5] = [
            (allow, Some("client-4"), "write_file allowed by client-4"),
            (deny, Some("client-4"), "write_file denied by client-4"),
            // A client token's name (ADR-0016 Decision 5).
            (allow, Some("laptop"), "write_file allowed by laptop"),
            (
                allow,
                Some(koteli_protocol::BY_AUTOMATION),
                "write_file allowed by automation",
            ),
            (
                none,
                None,
                "the write_file prompt expired unanswered; the call was denied",
            ),
        ];
        for (answer, by, told) in cases {
            let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
            let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
            chat.event_rx = rx;
            let (response, _answer) = tokio::sync::oneshot::channel();
            tx.try_send(ChatEvent::ConfirmRequest {
                id: "call-1".into(),
                name: "write_file".into(),
                details: "notes.txt".into(),
                response,
            })
            .unwrap();
            let resolved = |id: &str| ChatEvent::PromptResolved {
                id: id.into(),
                name: "write_file".into(),
                answer: answer(),
                by: by.map(str::to_owned),
            };
            tx.try_send(resolved("call-other")).unwrap();
            chat.poll_events();
            assert!(
                chat.pending_confirmation.is_some(),
                "another prompt's answer"
            );

            tx.try_send(resolved("call-1")).unwrap();
            chat.poll_events();

            assert!(chat.pending_confirmation.is_none(), "{told}");
            assert_eq!(
                chat.notifications.last().map(|n| n.text.as_str()),
                Some(told)
            );
        }
    }

    /// A followed turn names the client that sent it, and that leaves an
    /// open prompt open (ADR-0016 Decision 5).
    #[test]
    fn a_followed_turn_says_which_client_sent_it() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        chat.event_rx = rx;
        let (response, _answer) = tokio::sync::oneshot::channel();
        tx.try_send(ChatEvent::ConfirmRequest {
            id: "call-1".into(),
            name: "write_file".into(),
            details: "notes.txt".into(),
            response,
        })
        .unwrap();
        tx.try_send(ChatEvent::UserMessage {
            messages: vec![ChatMessage::user("hello")],
            by: "laptop".into(),
        })
        .unwrap();

        chat.poll_events();

        assert_eq!(
            chat.notifications.last().map(|n| n.text.as_str()),
            Some("Message from `laptop`")
        );
        assert!(chat.pending_confirmation.is_some(), "not an answer");
    }

    #[test]
    fn orphaned_progress_is_dropped_not_shown() {
        use koteli_shared::id::TaskId;

        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        chat.event_rx = rx;

        tx.try_send(ChatEvent::ToolProgress {
            task_id: TaskId::new(),
            text: "nobody runs".into(),
            call_id: None,
        })
        .unwrap();
        chat.poll_events();

        assert!(
            chat.entries.is_empty(),
            "progress without a running call is dropped, not orphaned"
        );
    }

    #[test]
    fn running_entries_keep_their_heading_and_newest_progress() {
        let mut text = "[run_coding_task] {}".to_owned();
        for line in 0..30 {
            text.push_str(&format!("\n  … line {line}"));
        }
        ChatModel::trim_progress_lines(&mut text);

        let lines: Vec<_> = text.lines().collect();
        assert_eq!(lines.len(), 21);
        assert!(lines[0].starts_with("[run_coding_task]"));
        assert!(lines.last().unwrap().ends_with("line 29"));

        let mut short = "[run_coding_task] {}".to_owned();
        ChatModel::trim_progress_lines(&mut short);
        assert_eq!(short, "[run_coding_task] {}");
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
        push_footer(&mut chat, 2, "Plan|qwen-1|3s|interrupted");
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
        push_footer(&mut chat, 1, "Ask|big-pickle|0s|error: boom");
        chat.failed_turn = Some(koteli_core::chat::FailedTurn::prepared(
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
        push_footer(&mut chat, 0, "Plan|qwen-1|3s|interrupted");
        chat.failed_turn = Some(koteli_core::chat::FailedTurn::prepared(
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
    async fn observe_remote_turn_keeps_pending_footer_anchors() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.messages.push(ChatMessage::user("q"));
        // A footer staged but not yet synced, anchored at local len 1.
        chat.pending_turn_footers.push(PendingTurnFooter {
            after_local_count: 1,
            agent: "Plan".into(),
            model: "qwen-1".into(),
            elapsed: "3s".into(),
            status: Some("interrupted".into()),
            log: Vec::new(),
            tool_durations_ms: Default::default(),
        });
        let (_event_tx, event_rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        let (_result_tx, result_rx) = tokio::sync::oneshot::channel();
        let task = tokio::task::spawn(async {});

        // The daemon view carries 2 extra messages from another client's new
        // turn. The anchor counts persisted messages ("after q"), which the
        // in-memory view does not rewrite: shifting it would persist the
        // marker after the other turn's partial answer instead.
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
        assert_eq!(chat.pending_turn_footers()[0].after_local_count, 1);
    }

    #[tokio::test]
    async fn observe_matching_prompt_continues_without_duplicating() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.failed_turn = Some(koteli_core::chat::FailedTurn::prepared(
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
        chat.failed_turn = Some(koteli_core::chat::FailedTurn::prepared(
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
        chat.failed_turn = Some(koteli_core::chat::FailedTurn::prepared(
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
            session_id: None,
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

    /// A tool call's row reads the same live and restored: `[name]` and its
    /// arguments as pretty JSON, the text the turn log stores and the view
    /// parses back.
    #[test]
    fn a_tool_call_row_reads_the_same_live_and_restored() {
        use crate::session::StoredMessage;
        use koteli_core::tool::ToolCall;

        let args = serde_json::json!({ "path": "src/main.rs" });
        let mut live = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        live.event_rx = rx;
        tx.try_send(ChatEvent::ToolCallMade {
            id: "call-1".into(),
            name: "read_file".into(),
            args: args.clone(),
        })
        .unwrap();
        live.poll_events();

        let stored = |message: ChatMessage| StoredMessage {
            timestamp: chrono::Utc::now(),
            message,
            agent: "Ask".into(),
            model: "mock".into(),
            token_usage: 0,
        };
        let mut restored = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        restored.restore_session(
            vec![
                stored(ChatMessage::user("read it")),
                stored(ChatMessage::assistant_with_tool_calls(
                    String::new(),
                    vec![ToolCall {
                        id: "call-1".into(),
                        name: "read_file".into(),
                        args,
                    }],
                )),
            ],
            0,
            None,
            None,
            Vec::new(),
            0,
        );

        let row = |chat: &ChatModel| {
            chat.entries
                .iter()
                .find(|entry| entry.kind == ChatEntryKind::ToolCall)
                .map(|entry| entry.text.clone())
        };
        let expected = "[read_file] {\n  \"path\": \"src/main.rs\"\n}";
        assert_eq!(row(&live).as_deref(), Some(expected));
        assert_eq!(row(&restored).as_deref(), Some(expected));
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
                log: Vec::new(),
                tool_durations_ms: Default::default(),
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
                log: Vec::new(),
                tool_durations_ms: Default::default(),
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
            log: Vec::new(),
            tool_durations_ms: Default::default(),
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

    #[test]
    fn legacy_interrupted_footer_moves_below_recovered_prompt_with_its_work_log() {
        use crate::session::{StagedRetry, StoredMessage, StoredTurnFooter, StoredTurnLogEntry};

        // An interrupted turn that did work persists its rows as the footer's
        // log, rendered just above it. The log must travel with its footer:
        // left behind, it splits the marker from the trailing scan and the
        // recovered prompt renders below the `interrupted` marker.
        let stored = |message: ChatMessage| StoredMessage {
            timestamp: chrono::Utc::now(),
            message,
            agent: "Build".into(),
            model: "big-pickle".into(),
            token_usage: 0,
        };
        let footer = |after_message_count, status: Option<&str>, log| StoredTurnFooter {
            after_message_count,
            agent: "Build".into(),
            model: "big-pickle".into(),
            elapsed: "1s".into(),
            status: status.map(Into::into),
            log,
            tool_durations_ms: Default::default(),
        };
        let log = || {
            vec![
                StoredTurnLogEntry::Thought {
                    text: "planning".into(),
                },
                StoredTurnLogEntry::ToolCall {
                    text: "read_file {}".into(),
                    succeeded: false,
                    output: String::new(),
                    duration_ms: Some(5),
                },
            ]
        };
        let rows = |chat: &ChatModel| -> Vec<String> {
            chat.entries
                .iter()
                .filter(|entry| entry.kind != ChatEntryKind::Separator)
                .map(|entry| entry.text.clone())
                .collect()
        };
        let retry = || StagedRetry {
            messages: vec![ChatMessage::user("second")],
            retry_allowed: false,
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
            vec![
                footer(2, None, Vec::new()),
                footer(2, Some("interrupted"), log()),
            ],
            0,
        );
        chat.restore_retryable_turn(retry());
        assert_eq!(
            rows(&chat),
            vec![
                "first",
                "answer",
                "Build|big-pickle|1s",
                "second",
                "planning",
                "read_file {}",
                "Build|big-pickle|1s|interrupted",
            ]
        );
        // The moved anchor follows the prompt, so a rebuild keeps the order.
        assert_eq!(
            chat.turn_footers
                .iter()
                .map(|footer| footer.after_message_count)
                .collect::<Vec<_>>(),
            vec![2, 3]
        );

        // Outputless session: the logged marker is all there is, and it
        // still belongs below the recovered prompt.
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.restore_session(
            Vec::new(),
            0,
            None,
            None,
            vec![footer(0, Some("interrupted"), log())],
            0,
        );
        chat.restore_retryable_turn(retry());
        assert_eq!(
            rows(&chat),
            vec![
                "second",
                "planning",
                "read_file {}",
                "Build|big-pickle|1s|interrupted",
            ]
        );
    }

    #[test]
    fn logged_failure_marker_without_completed_turn_stays_above_recovered_prompt() {
        use crate::session::{StagedRetry, StoredMessage, StoredTurnFooter, StoredTurnLogEntry};

        // No success marker shares the anchor, so the logged failure may close
        // the merged prompt already in history: it must not move.
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.restore_session(
            vec![StoredMessage {
                timestamp: chrono::Utc::now(),
                message: ChatMessage::user("first"),
                agent: "Build".into(),
                model: "big-pickle".into(),
                token_usage: 0,
            }],
            0,
            None,
            None,
            vec![StoredTurnFooter {
                after_message_count: 1,
                agent: "Build".into(),
                model: "big-pickle".into(),
                elapsed: "1s".into(),
                status: Some("interrupted".into()),
                log: vec![StoredTurnLogEntry::Thought {
                    text: "planning".into(),
                }],
                tool_durations_ms: Default::default(),
            }],
            0,
        );
        chat.restore_retryable_turn(StagedRetry {
            messages: vec![ChatMessage::user("second")],
            retry_allowed: true,
        });

        let rows: Vec<String> = chat
            .entries
            .iter()
            .filter(|entry| entry.kind != ChatEntryKind::Separator)
            .map(|entry| entry.text.clone())
            .collect();
        assert_eq!(
            rows,
            vec![
                "first",
                "planning",
                "Build|big-pickle|1s|interrupted",
                "second",
            ]
        );
        assert_eq!(chat.turn_footers[0].after_message_count, 1);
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
        push_footer(&mut chat, 1, "Ask|big-pickle|0s|error: boom");
        chat.failed_turn = Some(koteli_core::chat::FailedTurn::prepared(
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
            log: Vec::new(),
            tool_durations_ms: Default::default(),
        });
        // A daemon observation of the same failed turn attaches...
        let (event_tx, event_rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        let (result_tx, result_rx) = tokio::sync::oneshot::channel();
        let task = tokio::task::spawn(async {});
        chat.observe_remote_turn(vec![], event_rx, result_rx, task);
        // ...then the user detaches (esc) while the daemon failure is still
        // in flight, queued behind the abort.
        event_tx
            .try_send(ChatEvent::Error(koteli_core::chat::ChatFailure::invalid(
                "daemon chat error: boom",
            )))
            .unwrap();
        let _ = result_tx.send(AgentTurnResult {
            session_id: None,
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

    /// Records what each turn asked for; the turn itself never answers.
    #[derive(Default)]
    struct RecordsTurnChoice(
        std::sync::Mutex<
            Vec<(
                Option<String>,
                Option<koteli_shared::reasoning::ReasoningEffort>,
            )>,
        >,
    );

    impl crate::model::chat::TurnLauncher for RecordsTurnChoice {
        fn launch(
            &self,
            request: crate::model::chat::TurnRequest,
        ) -> crate::model::chat::TurnStream {
            self.0
                .lock()
                .unwrap()
                .push((request.model_profile, request.config.reasoning_effort));
            let (_events_tx, events) = mpsc::channel(1);
            let (_result_tx, result) = tokio::sync::oneshot::channel();
            crate::model::chat::TurnStream {
                events,
                result,
                task: tokio::spawn(async {}),
            }
        }
    }

    /// Records each turn's unattended mode, as the daemon's launcher would
    /// send it; turns it starts outlive the client.
    #[derive(Default)]
    struct RecordsUnattended(std::sync::Mutex<Vec<Option<koteli_protocol::UnattendedMode>>>);

    impl crate::model::chat::TurnLauncher for RecordsUnattended {
        fn launch(
            &self,
            request: crate::model::chat::TurnRequest,
        ) -> crate::model::chat::TurnStream {
            self.0.lock().unwrap().push(request.unattended);
            let (_events_tx, events) = mpsc::channel(1);
            let (_result_tx, result) = tokio::sync::oneshot::channel();
            crate::model::chat::TurnStream {
                events,
                result,
                task: tokio::spawn(async {}),
            }
        }

        fn outlives_client(&self) -> bool {
            true
        }
    }

    /// `/unattended automate` is sent with the next turn only, and shown;
    /// an unknown mode and an in-process tab are refused.
    #[tokio::test]
    async fn unattended_is_sent_once_with_the_next_turn() {
        use koteli_protocol::UnattendedMode;
        let launcher = Arc::new(RecordsUnattended::default());
        let mut chat =
            ChatModel::with_launcher(launcher.clone(), Vec::new(), ChatConfig::default());
        assert_eq!(chat.unattended_label(), "the daemon's default");

        chat.unattended_command(" automate");
        assert_eq!(chat.unattended_label(), "automate from the next turn");
        assert!(chat.send_prepared(PreparedChatTurn::text("first".into())));
        chat.poll_events();
        chat.agent_busy = false;
        assert!(chat.send_prepared(PreparedChatTurn::text("second".into())));
        chat.poll_events();

        assert_eq!(
            *launcher.0.lock().unwrap(),
            [Some(UnattendedMode::Automate), None]
        );
        assert_eq!(chat.unattended_label(), "automate");

        chat.unattended_command("never");
        assert_eq!(chat.unattended, Some(UnattendedMode::Automate));
        assert!(
            chat.notifications
                .last()
                .is_some_and(|notice| notice.text.contains("Usage: /unattended"))
        );

        let mut local = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        local.unattended_command("wait");
        assert_eq!(local.unattended_next, None);
        assert!(
            local
                .notifications
                .last()
                .is_some_and(|notice| notice.text.contains("needs the daemon"))
        );
    }

    #[tokio::test]
    async fn a_turn_carries_the_chats_model_choice_across_an_agent_switch() {
        use crate::model::chat::ModelChoice;
        use koteli_shared::reasoning::ReasoningEffort;

        let launcher = Arc::new(RecordsTurnChoice::default());
        let mut chat =
            ChatModel::with_launcher(launcher.clone(), Vec::new(), ChatConfig::default());
        chat.model_choice = ModelChoice {
            profile: Some("powerful".into()),
            model: Some("large".into()),
            model_id: None,
            effort: Some(ReasoningEffort::High),
        };
        // An agent switch rebuilds the config; the choice must survive it.
        chat.switch_agent(
            launcher.clone(),
            Vec::new(),
            ChatConfig::default(),
            "small".into(),
        );

        assert!(chat.send_prepared(PreparedChatTurn::text("hello".into())));
        chat.poll_events();

        assert_eq!(
            *launcher.0.lock().unwrap(),
            [(Some("powerful".to_string()), Some(ReasoningEffort::High))]
        );
        assert_eq!(chat.model_display(), "large · high");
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
        chat.agent_busy = true;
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
        chat.agent_busy = true;
        chat.thinking_started_at = Some(Instant::now());

        tx.try_send(ChatEvent::Error(koteli_core::chat::ChatFailure::invalid(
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
        chat.agent_busy = true;
        chat.thinking_started_at = Some(Instant::now());

        tx.try_send(ChatEvent::Error(koteli_core::chat::ChatFailure::invalid(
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
        chat.active_failed_turn = Some(koteli_core::chat::FailedTurn::prepared(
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
        use koteli_core::chat::FailedTurn;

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
        chat.active_failed_turn = Some(koteli_core::chat::FailedTurn::prepared(
            vec![ChatMessage::user("h")],
            0,
        ));
        chat.thinking_started_at = Some(Instant::now());
        chat.interrupt();
        assert_eq!(chat.messages.len(), 1);
        assert_eq!(chat.pending_turn_footers()[0].after_local_count, 1);

        // Second interrupted turn: the earlier footer must NOT shift.
        chat.agent_busy = true;
        chat.active_failed_turn = Some(koteli_core::chat::FailedTurn::prepared(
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
        chat.active_failed_turn = Some(koteli_core::chat::FailedTurn::prepared(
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
        ) -> Result<ChatResponse, koteli_core::chat::ChatFailure> {
            Err(koteli_core::chat::ChatFailure::invalid("boom"))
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
    fn sending_new_turn_replaces_staged_retry_with_write_ahead() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.agent_busy = true;
        chat.active_failed_turn = Some(koteli_core::chat::FailedTurn::prepared(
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
        chat.failed_turn = Some(koteli_core::chat::FailedTurn::prepared(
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
        chat.failed_turn = Some(koteli_core::chat::FailedTurn::prepared(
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
        chat.active_failed_turn = Some(koteli_core::chat::FailedTurn::prepared(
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

    /// Drive one turn to completion through the event channel, as a worker
    /// would: user entry, streamed events, then `Done` with its result.
    fn close_scripted_turn(
        chat: &mut ChatModel,
        prompt: &str,
        events: Vec<ChatEvent>,
        messages: Vec<ChatMessage>,
    ) {
        chat.entries.push(ChatEntry {
            kind: ChatEntryKind::UserMessage,
            text: prompt.into(),
            action: None,
        });
        let (event_tx, event_rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        let (result_tx, result_rx) = tokio::sync::oneshot::channel();
        chat.event_rx = event_rx;
        chat.result_rx = result_rx;
        chat.agent_busy = true;
        for event in events {
            event_tx.try_send(event).unwrap();
        }
        event_tx.try_send(ChatEvent::Done).unwrap();
        let _ = result_tx.send(AgentTurnResult {
            session_id: None,
            messages,
            failed_turn: None,
        });
        chat.poll_events();
        assert!(!chat.agent_busy, "scripted turn must close: {prompt}");
    }

    fn prompts_and_footers(chat: &ChatModel) -> Vec<String> {
        chat.entries
            .iter()
            .filter_map(|entry| match entry.kind {
                ChatEntryKind::UserMessage => Some(format!("user:{}", entry.text)),
                ChatEntryKind::ResponseFooter => Some("footer".to_string()),
                _ => None,
            })
            .collect()
    }

    fn footer_count(chat: &ChatModel) -> usize {
        chat.entries
            .iter()
            .filter(|entry| entry.kind == ChatEntryKind::ResponseFooter)
            .count()
    }

    #[test]
    fn late_worker_terminal_after_interrupt_does_not_close_the_turn_twice() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.model_name = "qwen-3".into();
        let (event_tx, event_rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        let (result_tx, result_rx) = tokio::sync::oneshot::channel();
        chat.event_rx = event_rx;
        chat.result_rx = result_rx;
        chat.agent_busy = true;
        chat.active_failed_turn = Some(FailedTurn::prepared(vec![ChatMessage::user("q")], 0));
        chat.thinking_started_at = Some(Instant::now());
        // The worker finished (or streamed more) between the last poll and
        // the interrupt: its events are still queued behind the abort.
        event_tx.try_send(ChatEvent::Token("late".into())).unwrap();
        event_tx.try_send(ChatEvent::Done).unwrap();
        let _ = result_tx.send(AgentTurnResult {
            session_id: None,
            messages: vec![ChatMessage::user("q"), ChatMessage::assistant("late")],
            failed_turn: None,
        });

        chat.interrupt();
        chat.poll_events();

        assert_eq!(footer_count(&chat), 1, "{:?}", prompts_and_footers(&chat));
        assert_eq!(chat.pending_turn_footers().len(), 1);
        assert_eq!(
            chat.pending_turn_footers()[0].status.as_deref(),
            Some("interrupted")
        );
        assert!(
            chat.entries.iter().all(|entry| entry.text != "late"),
            "queued tokens must not land below the marker"
        );
        assert_eq!(
            chat.entries.last().unwrap().kind,
            ChatEntryKind::ResponseFooter
        );
    }

    #[test]
    fn terminal_events_close_only_an_open_turn_and_only_once() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        let (event_tx, event_rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        chat.event_rx = event_rx;
        // No open turn: nothing to close.
        event_tx.try_send(ChatEvent::Done).unwrap();
        chat.poll_events();
        assert_eq!(footer_count(&chat), 0);

        // Error and Done for the same turn (result not landed yet): the
        // first terminal wins, the second must not stack another footer.
        let (result_tx, result_rx) = tokio::sync::oneshot::channel();
        chat.result_rx = result_rx;
        chat.agent_busy = true;
        event_tx
            .try_send(ChatEvent::Error(koteli_core::chat::ChatFailure::invalid(
                "boom",
            )))
            .unwrap();
        event_tx.try_send(ChatEvent::Done).unwrap();
        chat.poll_events();
        assert!(chat.agent_busy, "waits for the worker result");
        let _ = result_tx.send(AgentTurnResult {
            session_id: None,
            messages: Vec::new(),
            failed_turn: None,
        });
        chat.poll_events();

        assert!(!chat.agent_busy);
        assert_eq!(footer_count(&chat), 1);
        let footer = &chat.entries.last().unwrap().text;
        assert!(
            footer.contains("|error: ") && footer.contains("boom"),
            "{footer}"
        );
    }

    #[test]
    fn refused_continuation_after_remote_cancel_renders_interrupted() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        let (event_tx, event_rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        let (result_tx, result_rx) = tokio::sync::oneshot::channel();
        chat.event_rx = event_rx;
        chat.result_rx = result_rx;
        chat.agent_busy = true;
        // Another client cancelled while this TUI ran tools: the tool loop's
        // next provider call is refused at the daemon session boundary.
        event_tx
            .try_send(ChatEvent::Error(koteli_core::chat::ChatFailure::invalid(
                "conversation interrupted",
            )))
            .unwrap();
        let _ = result_tx.send(AgentTurnResult {
            session_id: None,
            messages: Vec::new(),
            failed_turn: None,
        });
        chat.poll_events();

        assert_eq!(
            chat.pending_turn_footers()[0].status.as_deref(),
            Some("interrupted")
        );
    }

    #[tokio::test]
    async fn attach_after_live_tool_turns_keeps_each_footer_after_its_turn() {
        use koteli_core::tool::ToolCall;

        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        let mut with_tools = ChatMessage::assistant_with_tool_calls(
            "checking",
            vec![ToolCall {
                id: "call-1".into(),
                name: "read_file".into(),
                args: serde_json::json!({}),
            }],
        );
        with_tools.reasoning = "plan".into();
        let first_turn = vec![
            ChatMessage::user("first"),
            with_tools,
            ChatMessage::tool("call-1", "ok"),
            ChatMessage::assistant("answer one"),
        ];
        // Live rendering differs from a rebuild (streamed reasoning and
        // pre-tool content are separate rows live, one thought rebuilt), so
        // any entry-count placement drifts the footer into the next turn.
        close_scripted_turn(
            &mut chat,
            "first",
            vec![
                ChatEvent::ThoughtDelta("plan".into()),
                ChatEvent::Token("checking".into()),
                ChatEvent::ToolCallMade {
                    id: "call-1".into(),
                    name: "read_file".into(),
                    args: serde_json::json!({}),
                },
                ChatEvent::ToolSuccess {
                    id: "call-1".into(),
                    output: "ok".into(),
                },
                ChatEvent::Token("answer one".into()),
            ],
            first_turn.clone(),
        );
        let mut both_turns = first_turn;
        both_turns.push(ChatMessage::user("second"));
        both_turns.push(ChatMessage::assistant("answer two"));
        close_scripted_turn(
            &mut chat,
            "second",
            vec![ChatEvent::Token("answer two".into())],
            both_turns.clone(),
        );

        // Another client starts a third turn on the same conversation.
        let mut observed = both_turns;
        observed.push(ChatMessage::user("third"));
        let (_event_tx, event_rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        let (_result_tx, result_rx) = tokio::sync::oneshot::channel();
        chat.observe_remote_turn(observed, event_rx, result_rx, tokio::spawn(async {}));

        assert_eq!(
            prompts_and_footers(&chat),
            vec![
                "user:first".to_string(),
                "footer".into(),
                "user:second".into(),
                "footer".into(),
                "user:third".into(),
            ]
        );
    }

    #[tokio::test]
    async fn observe_remote_turn_keeps_existing_footers_after_their_turns() {
        use crate::session::{StoredMessage, StoredTurnFooter};

        let timestamp = chrono::Utc::now();
        let stored_message = |message: ChatMessage| StoredMessage {
            timestamp,
            message,
            agent: "Ask".into(),
            model: "qwen-3".into(),
            token_usage: 0,
        };
        let stored_footer = |after_message_count: usize| StoredTurnFooter {
            after_message_count,
            agent: "Ask".into(),
            model: "qwen-3".into(),
            elapsed: "1s".into(),
            status: None,
            log: Vec::new(),
            tool_durations_ms: Default::default(),
        };
        let live_messages = vec![
            ChatMessage::user("first"),
            ChatMessage::assistant("answer one"),
            ChatMessage::user("second"),
            ChatMessage::assistant("answer two"),
        ];
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.restore_session(
            live_messages
                .clone()
                .into_iter()
                .map(stored_message)
                .collect(),
            0,
            None,
            None,
            vec![stored_footer(2), stored_footer(4)],
            0,
        );
        let order_before: Vec<String> = chat
            .entries
            .iter()
            .filter_map(|entry| match entry.kind {
                ChatEntryKind::UserMessage => Some(format!("user:{}", entry.text)),
                ChatEntryKind::ResponseFooter => Some("footer".to_string()),
                _ => None,
            })
            .collect();
        assert_eq!(
            order_before,
            vec![
                "user:first".to_string(),
                "footer".to_string(),
                "user:second".to_string(),
                "footer".to_string(),
            ],
            "precondition: restored footers interleave"
        );

        // Attach to the same live transcript: the already-placed markers
        // must not be ripped out and stacked at the session bottom.
        let (_event_tx, event_rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        let (_result_tx, result_rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async {});
        chat.observe_remote_turn(live_messages, event_rx, result_rx, task);

        let order_after: Vec<String> = chat
            .entries
            .iter()
            .filter_map(|entry| match entry.kind {
                ChatEntryKind::UserMessage => Some(format!("user:{}", entry.text)),
                ChatEntryKind::ResponseFooter => Some("footer".to_string()),
                _ => None,
            })
            .collect();
        assert_eq!(
            order_after, order_before,
            "attaching must preserve footer placement: {order_after:?}"
        );
    }

    #[tokio::test]
    async fn retry_after_interrupt_sends_prompt_once() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.agent_busy = true;
        chat.active_failed_turn = Some(koteli_core::chat::FailedTurn::prepared(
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

    #[tokio::test]
    async fn consecutive_completed_turns_keep_each_footer_after_its_own_turn() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.model_name = "qwen-3".into();

        for prompt in ["first prompt", "second prompt"] {
            chat.send(prompt.into());
            for _ in 0..100 {
                tokio::task::yield_now().await;
                chat.poll_events();
                if !chat.agent_busy {
                    break;
                }
            }
            assert!(!chat.agent_busy, "turn must complete: {prompt}");
        }

        let order: Vec<String> = chat
            .entries
            .iter()
            .filter_map(|entry| match entry.kind {
                ChatEntryKind::UserMessage => Some(format!("user:{}", entry.text)),
                ChatEntryKind::ResponseFooter => Some(format!("footer:{}", entry.text)),
                _ => None,
            })
            .collect();
        // Each agent end-turn marks exactly one meta footer, inline after
        // its own turn — never stacked at the session bottom.
        assert_eq!(order.len(), 4, "two prompts plus two footers: {order:?}");
        assert_eq!(order[0], "user:first prompt");
        assert!(
            order[1].starts_with("footer:"),
            "first footer follows its turn: {order:?}"
        );
        assert_eq!(order[2], "user:second prompt");
        assert!(
            order[3].starts_with("footer:"),
            "second footer follows its turn: {order:?}"
        );
        assert_eq!(chat.pending_turn_footers().len(), 2);
    }
}
