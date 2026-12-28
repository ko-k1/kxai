use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Local;
use koteli_core::chat::{
    CHAT_EVENT_CHANNEL_CAPACITY, ChatConfig, ChatEvent, ChatRetryStatus, ConfirmationAction,
    FailedTurn,
};
use koteli_core::tool::{ChatMessage, ToolDef};
use tokio::sync::mpsc;

use crate::model::thinking::{ThinkingAnimation, ThinkingPattern};
use crate::session::StoredTurnLogEntry;

use super::{
    AgentTurnResult, ChatEntry, ChatEntryKind, ChatModel, ChatMoment, PendingResponseFooter,
    PendingTurnFooter, PreparedChatTurn, ToolActionState, TurnFooterAnchor, TurnInput,
    TurnLauncher, TurnMark, TurnRequest, TurnStream,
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
        self.skill_next = turn.skill;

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
        self.record_arrival();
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
        let run = self.active_run.get().cloned();
        self.abort_active_turn();
        self.terminate_active_turn(Some(super::INTERRUPTED_STATUS.to_string()));
        if let Some(run) = run {
            self.remember_undoable_turn(run);
        }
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
            .unwrap_or_default();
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
        self.turn_context_tokens = None;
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
        self.active_run = Default::default();
        self.pending_confirmation = None;
        // WHY here too: a stopped turn's command ends without settling, and
        // the composer would go on taking lines for it.
        self.clear_interactive_input();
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
        let mark = match outcome.status {
            None => TurnMark::Completed,
            Some(_) => TurnMark::Failed,
        };
        match mark {
            TurnMark::Failed => self.return_queue_to_composer(),
            TurnMark::Completed => self.wait_for_next_turn(),
        }
        self.record_turn_footer(outcome, log, !was_remote);
        self.moments.record(ChatMoment::TurnEnded {
            footer: self.entries.len().saturating_sub(1),
            mark,
        });
        self.unseen_turn = Some(mark);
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
    pub(crate) fn merge_failed_prompt(&mut self) {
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

    /// The retry the turn waits for, counted down, and once it has been sent
    /// that its answer is waited for: a slow server can take minutes to it.
    pub fn retry_status_text(&self) -> Option<String> {
        let (status, started_at) = self.retry_status.as_ref()?;
        let elapsed_ms = started_at
            .elapsed()
            .as_millis()
            .try_into()
            .unwrap_or(u64::MAX);
        let seconds = status.delay_ms.saturating_sub(elapsed_ms).div_ceil(1000);
        if seconds == 0 {
            return Some(format!(
                "waiting for the answer, attempt {} of {}",
                status.attempt, status.max_attempts
            ));
        }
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
        // `sent_request` stays: another agent's or model's requests are nearer
        // to it than to what this client knows, until the next call says.
        self.turn_context_tokens = None;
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

        let run = match self.result_rx.try_recv() {
            Ok(updated) => {
                self.messages = updated.messages;
                // The observer doesn't own retry state: a replayed completion
                // must not clobber a locally staged retry.
                if !(was_remote && updated.failed_turn.is_none() && self.failed_turn.is_some()) {
                    self.failed_turn = updated.failed_turn;
                }
                self.invalidate_context_token_estimate();
                updated.session_id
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
                self.active_run.get().cloned()
            }
        };

        self.close_turn(outcome);
        // WHY after closing: a failed turn's prompt joins the history there,
        // and the turn is remembered by its prompt.
        if let Some(run) = run {
            self.remember_undoable_turn(run);
        }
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

    /// Time the turn [`Self::observe_remote_turn`] just took on as the daemon
    /// does: it began when it was sent, not when this tab joined it (T-515).
    /// From a daemon that does not say, a turn that runs is timed from here,
    /// and one that has ended has no time to show.
    pub(crate) fn time_observed_turn(&mut self, running: bool, elapsed: Option<Duration>) {
        let began = elapsed.and_then(|elapsed| Instant::now().checked_sub(elapsed));
        if began.is_some() || !running {
            self.thinking_started_at = began;
        }
    }

    pub fn poll_events(&mut self) -> bool {
        let mut changed = false;
        if self.pending_input.is_some() && !self.agent_busy {
            self.start_processing();
            changed = true;
        }
        changed |= self.finish_pending_response();
        changed |= self.poll_steer_replies();

        while let Ok(event) = self.event_rx.try_recv() {
            changed = true;
            self.settle_prompt_for(&event);
            match event {
                ChatEvent::Retry(status) => self.on_retry(status),
                ChatEvent::Token(text) => self.on_token(text),
                ChatEvent::ThoughtDelta(text) => self.on_thought_delta(text),
                ChatEvent::ThoughtCompleted { text, duration } => {
                    self.on_thought_completed(text, duration)
                }
                ChatEvent::ToolCallMade { id, name, args } => {
                    self.on_tool_call_made(id, name, args)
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
                } => self.on_tool_output(id, text, total_lines),
                ChatEvent::ToolProgress { text, call_id, .. } => {
                    self.on_tool_progress(text, call_id)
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
                    if telemetry.manifest.purpose == "chat" {
                        self.note_sent_request(&telemetry);
                        self.turn_context_tokens =
                            Some(super::context_size::context_after(&telemetry));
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
                } => self.on_confirm_request(id, name, details, response),
                // Settled above: the notice and the closed prompt are all it does.
                ChatEvent::PromptResolved { .. } => {}
                // WHY a notice: the transcript is rebuilt from messages, so
                // who sent another client's turn is told, not stored.
                ChatEvent::UserMessage { by, .. } => {
                    self.notify_info(format!("Message from `{by}`"));
                }
                ChatEvent::MessageJoined { id, messages, by } => {
                    self.on_message_joined(&id, messages, &by)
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

    /// Closes an open prompt that `event` shows was settled elsewhere.
    fn settle_prompt_for(&mut self, event: &ChatEvent) {
        // WHY: the turn waits while it asks, so a later step of the turn
        // means the question was settled elsewhere — another attached
        // client, or the daemon's expiry. A prompt left open would answer
        // nobody. Delegations running beside the question still report
        // progress and finish; only the asked call's own result settles
        // it then.
        let settles = match event {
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
            } = event
        {
            self.notify_info(prompt_resolved_notice(name, answer.as_ref(), by.as_deref()));
        }
        if settles {
            self.pending_confirmation = None;
        }
    }

    /// A provider retry: drops the partial stream it replaces and shows the
    /// retry status.
    fn on_retry(&mut self, status: ChatRetryStatus) {
        if status.reset_partial
            && let Some(start) = self.stream_attempt_entry_start.take()
        {
            self.entries.truncate(start);
        }
        self.stream_attempt_entry_start = None;
        self.retry_status = Some((status, Instant::now()));
        self.scroll_to_end();
    }

    /// An answer token: appended to the answer streaming in, or a new row.
    fn on_token(&mut self, text: String) {
        self.retry_status = None;
        self.stream_attempt_entry_start
            .get_or_insert(self.entries.len());
        if let Some(last) = self.entries.last_mut()
            && matches!(last.kind, ChatEntryKind::AssistantToken)
        {
            last.text.push_str(&text);
            return;
        }
        self.entries.push(ChatEntry {
            kind: ChatEntryKind::AssistantToken,
            text,
            action: None,
        });
        self.record_arrival();
        self.scroll_to_end();
    }

    /// The entry just pushed arrived live, so its rows fade in.
    pub(super) fn record_arrival(&mut self) {
        let entry = self.entries.len().saturating_sub(1);
        self.moments.record(ChatMoment::EntryArrived { entry });
    }

    /// A thinking token: appended to the thought streaming in, or a new
    /// thought row.
    fn on_thought_delta(&mut self, text: String) {
        self.retry_status = None;
        self.stream_attempt_entry_start
            .get_or_insert(self.entries.len());
        if let Some(last) = self.entries.last_mut()
            && matches!(last.kind, ChatEntryKind::Thought { duration: None, .. })
        {
            last.text.push_str(&text);
            return;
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
            self.record_arrival();
            self.scroll_to_end();
        }
    }

    /// A finished thought: settles the streamed row with its duration, or adds
    /// one.
    fn on_thought_completed(&mut self, text: String, duration: Duration) {
        if !text.trim().is_empty() {
            let details_expanded = self.details_expanded;
            if let Some(index) = self.entries.iter().rposition(|entry| {
                matches!(entry.kind, ChatEntryKind::Thought { duration: None, .. })
            }) {
                let thought = &mut self.entries[index];
                // A streamed thought starts expanded; if the user
                // collapsed it while it ran, keep that choice.
                // Otherwise a finished thought follows `/details`
                // and collapses by default.
                let was_expanded =
                    matches!(thought.kind, ChatEntryKind::Thought { expanded: true, .. });
                let expanded = was_expanded && details_expanded;
                thought.kind = ChatEntryKind::Thought {
                    duration: Some(duration),
                    expanded,
                };
                thought.text = text;
                if was_expanded && !expanded {
                    self.moments
                        .record(ChatMoment::ThoughtFolded { entry: index });
                }
                return;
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

    /// A tool call: a running action row, which takes keyboard input when the
    /// call may prompt.
    fn on_tool_call_made(&mut self, id: String, name: String, args: serde_json::Value) {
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
        self.record_arrival();
    }

    /// A running call's live output: the newest snapshot of its tail.
    fn on_tool_output(&mut self, id: String, text: String, total_lines: u64) {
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
                Some(ToolActionState::Running {
                    interactive: true,
                    ..
                })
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

    /// A delegation's progress line, kept under its running call.
    fn on_tool_progress(&mut self, text: String, call_id: Option<String>) {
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
            entry.text.push_str(super::PROGRESS_MARK);
            entry.text.push_str(&text);
            Self::trim_progress_lines(&mut entry.text);
            self.scroll_to_end();
        }
    }

    /// A destructive call or a worker's question: opens the prompt.
    fn on_confirm_request(
        &mut self,
        id: String,
        name: String,
        details: String,
        response: tokio::sync::oneshot::Sender<ConfirmationAction>,
    ) {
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
        self.moments.record(ChatMoment::PromptOpened);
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
            run,
        } = self.launcher.launch(TurnRequest {
            // WHY taken: a skill runs with the turn it was typed for.
            skill: self.skill_next.take(),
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
        self.active_run = run;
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
        let Some(index) = self.entries.iter().rposition(|entry| {
            matches!(
                &entry.action,
                Some(ToolActionState::Running { id: action_id, .. }) if action_id == id
            )
        }) else {
            return false;
        };
        let entry = &mut self.entries[index];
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
        self.moments.record(ChatMoment::CallSettled {
            entry: index,
            succeeded,
        });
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
    const MAX_PROGRESS_LINES: usize = 20;

    /// Keep a running tool-call entry's call whole plus its newest progress
    /// lines.
    ///
    /// WHY the whole call: its arguments are JSON over several lines, and
    /// the view reads its heading from them.
    fn trim_progress_lines(text: &mut String) {
        let (call, progress) = super::split_progress(text);
        let lines: Vec<&str> = progress.lines().filter(|line| !line.is_empty()).collect();
        if lines.len() <= Self::MAX_PROGRESS_LINES {
            return;
        }
        let keep = &lines[lines.len() - Self::MAX_PROGRESS_LINES..];
        *text = format!("{call}\n{}", keep.join("\n"));
    }

    fn fail_active_tool_actions(&mut self) {
        for (index, entry) in self.entries.iter_mut().enumerate() {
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
            self.moments.record(ChatMoment::CallSettled {
                entry: index,
                succeeded: false,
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
mod tests;
