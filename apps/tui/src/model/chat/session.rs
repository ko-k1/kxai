use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Duration;

use chrono::{DateTime, Local, Utc};
use koteli_core::tool::{ChatMessage, ChatRole};

use crate::session::{AutoCompactOverride, StagedRetry, StoredMessage, StoredTurnFooter};

use super::{
    ChatEntry, ChatEntryKind, ChatModel, PendingTurnFooter, ToolActionState, TurnFooterAnchor,
    message_tail_matches,
};

pub(super) fn restored_tool_result(content: &str) -> (bool, &str) {
    content
        .strip_prefix("error: ")
        .map_or((true, content), |error| (false, error))
}

/// The key a prompt's send time is kept under in `ChatModel::prompt_times`.
pub(super) fn prompt_hash(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::hash::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

impl ChatModel {
    pub fn restore_session(
        &mut self,
        stored: Vec<StoredMessage>,
        token_usage: u64,
        last_telemetry: Option<koteli_shared::context::LlmCallTelemetry>,
        auto_compact_override: Option<AutoCompactOverride>,
        footers: Vec<StoredTurnFooter>,
        compact_head: usize,
    ) {
        self.input_history = stored
            .iter()
            .filter(|stored| stored.message.is_direct_user_request())
            .map(|stored| stored.message.content.clone())
            .collect();
        // An open Ctrl+R search indexes the history it opened on.
        self.history_search = None;
        self.prompt_times = stored
            .iter()
            .filter(|stored| stored.message.is_direct_user_request())
            .map(|stored| (prompt_hash(&stored.message.content), stored.timestamp))
            .collect();
        let anchors = anchor_stored_footers(&footers, compact_head, stored.len());
        self.turn_tool_durations_ms.clear();
        self.rebuild_entries_from_stored_messages(&stored, &anchors);
        self.turn_footers = anchors;
        self.messages = stored.into_iter().map(|stored| stored.message).collect();
        self.invalidate_context_token_estimate();
        self.token_usage = token_usage;
        self.last_seen_token_usage = 0;
        self.session_synced_len = self.messages.len();
        self.session_synced_token_usage = token_usage;
        self.last_chat_manifest = last_telemetry
            .as_ref()
            .filter(|telemetry| telemetry.manifest.purpose == "chat")
            .map(|telemetry| telemetry.manifest.clone());
        self.sent_request = None;
        self.turn_context_tokens = None;
        if let Some(telemetry) = &last_telemetry {
            self.note_sent_request(telemetry);
        }
        self.last_telemetry = last_telemetry.clone();
        self.session_synced_telemetry = last_telemetry;
        self.auto_compact_override = auto_compact_override;
        self.pending_response_footer = None;
        self.pending_turn_footers.clear();
        // The on-disk sidecar (if any) is consumed separately by the caller
        // via `restore_retryable_turn`; nothing staged in memory needs writing.
        self.pending_retry_turn = None;
        self.pending_retry_allowed = true;
        self.retry_turn_synced = true;
        self.pending_turn = None;
        self.failed_turn = trailing_tool_checkpoint(&self.messages);
        self.active_failed_turn = None;
        self.active_turn_had_tool = false;
        self.history_index = None;
        self.history_saved_input.clear();
        self.pending_session_delete = None;
    }

    /// Whether the history ends in an unanswered turn that `prepared` began
    /// and that kept completed calls: its retry goes on from those
    /// (`trailing_tool_checkpoint`), and the prompt is not unsent.
    fn keeps_work_of(&self, prepared: &[ChatMessage]) -> bool {
        self.failed_turn.as_ref().is_some_and(|kept| {
            kept.prepared.is_empty()
                && self.messages[kept.turn_start.min(self.messages.len())..]
                    .windows(prepared.len())
                    .any(|messages| messages == prepared)
        })
    }

    pub fn restore_retryable_turn(&mut self, retry: StagedRetry) {
        let prepared = retry.messages;
        if prepared.is_empty() {
            return;
        }
        if message_tail_matches(&self.messages, &prepared) {
            // The prompt is already visible: retry from the existing tail
            // without rendering or sending it a second time.
            let turn_start = self.messages.len() - prepared.len();
            self.failed_turn = Some(koteli_core::chat::FailedTurn {
                prepared: Vec::new(),
                turn_start,
                checkpoint_len: self.messages.len(),
                retry_allowed: retry.retry_allowed,
            });
        } else if !self.keeps_work_of(&prepared) {
            if let Some(prompt) = prepared
                .iter()
                .find(|message| message.is_direct_user_request())
            {
                // Markers that belong to the recovered prompt move below it
                // so it reads in live order (prompt, then marker). Footer
                // entries mirror `turn_footers` in order, so the moved ones
                // are its tail: re-anchor them past the unsent prompt.
                let (moved_markers, moved_footers) = self.take_recovered_prompt_markers();
                let moved_from = self.turn_footers.len().saturating_sub(moved_footers);
                let past_prompt = self.messages.len() + prepared.len();
                for footer in &mut self.turn_footers[moved_from..] {
                    footer.after_message_count = past_prompt;
                }
                self.push_prompt_separator(Local::now());
                self.entries.push(ChatEntry {
                    kind: ChatEntryKind::UserMessage,
                    text: prompt.content.clone(),
                    action: None,
                });
                self.input_history.push(prompt.content.clone());
                self.entries.extend(moved_markers);
            }
            self.failed_turn = Some(koteli_core::chat::FailedTurn {
                prepared,
                turn_start: self.messages.len(),
                checkpoint_len: self.messages.len(),
                retry_allowed: retry.retry_allowed,
            });
        }
        // Mirror the on-disk staged retry in memory (marked synced): the
        // live monitor's replay skip consults this mirror.
        self.stage_retry_sidecar();
        self.mark_retry_turn_synced();
        self.notify_warn("Recovered an incomplete turn; use /retry to send it once.");
        self.scroll_to_end();
    }

    /// Drain the markers a prepared (unpersisted) retry prompt owns.
    ///
    /// Outputless restore: with nothing but markers present, all of them
    /// belong to the prompt. With history, only failure markers trailing a
    /// completed turn's marker do: a success footer closes its turn, so later
    /// failures at the same anchor can only be the recovered prompt's (the
    /// shape older sessions persisted before errors merged their prompt).
    /// Without such a success marker the trailing markers stay put, since
    /// they may close a merged prompt already in history.
    ///
    /// Returns the drained rows and how many footers they hold. A marker's
    /// rows are its work log followed by the footer itself.
    fn take_recovered_prompt_markers(&mut self) -> (Vec<ChatEntry>, usize) {
        // WHY: grouped through `turn_footers`, not by scanning entry kinds: a
        // discarded turn's log renders as ordinary thought/tool rows above
        // its footer, so a footer-only scan stops at the log and leaves the
        // `interrupted` marker stranded above the recovered prompt.
        let rows = |footers: &[TurnFooterAnchor]| -> usize {
            footers.iter().map(|footer| footer.log.len() + 1).sum()
        };
        // INVARIANT: footer groups are the only rows, so all of them move.
        if rows(&self.turn_footers) == self.entries.len() {
            return (std::mem::take(&mut self.entries), self.turn_footers.len());
        }
        let history = self.messages.len();
        let trailing_start = self
            .turn_footers
            .iter()
            .rposition(|footer| footer.after_message_count < history)
            .map_or(0, |index| index + 1);
        let trailing = &self.turn_footers[trailing_start..];
        let Some(last_success) = trailing
            .iter()
            .rposition(|footer| !super::turn_footer_has_status(&footer.text))
        else {
            return (Vec::new(), 0);
        };
        let moved = &trailing[last_success + 1..];
        let moved_rows = rows(moved);
        // Never split mid-row: rows that don't match the anchors stay put.
        if moved_rows > self.entries.len() {
            return (Vec::new(), 0);
        }
        let moved_footers = moved.len();
        let start = self.entries.len() - moved_rows;
        (self.entries.split_off(start), moved_footers)
    }

    #[cfg(test)]
    pub fn start_new_session(&mut self) {
        self.reset_chat_state("Started a new conversation.");
    }

    pub fn clear_deleted_current_session(&mut self, system_message: impl Into<String>) {
        let show_session_picker = self.show_session_picker;
        let session_search = self.session_search.clone();
        let session_picker_selection = self.session_picker_selection;

        self.reset_chat_state(system_message);
        self.show_session_picker = show_session_picker;
        self.session_search = session_search;
        self.session_picker_selection = session_picker_selection;
    }

    fn reset_chat_state(&mut self, system_message: impl Into<String>) {
        self.messages.clear();
        self.invalidate_context_token_estimate();
        self.entries.clear();
        self.clear_input();
        self.slash_selection = 0;
        self.show_help = false;
        self.show_agent_picker = false;
        self.show_theme_picker = false;
        self.theme_picker_items.clear();
        self.show_session_picker = false;
        self.session_picker_split = false;
        self.session_search.clear();
        self.scroll = 0;
        self.auto_scroll = true;
        self.max_scroll = 0;
        self.input_history.clear();
        self.history_index = None;
        self.history_saved_input.clear();
        self.history_search = None;
        self.prompt_times.clear();
        self.last_separator_date = None;
        self.last_separator_text = None;
        self.token_usage = 0;
        self.last_seen_token_usage = 0;
        self.session_synced_len = 0;
        self.session_synced_token_usage = 0;
        self.session_synced_telemetry = None;
        self.last_telemetry = None;
        self.last_chat_manifest = None;
        self.sent_request = None;
        self.turn_context_tokens = None;
        self.auto_compact_override = None;
        self.pending_response_footer = None;
        self.turn_footers.clear();
        self.pending_turn_footers.clear();
        self.turn_tool_durations_ms.clear();
        self.thought_started_at = None;
        self.pending_retry_turn = None;
        self.pending_retry_allowed = true;
        self.retry_turn_synced = true;
        self.pending_input = None;
        // WHY dropped with the draft: queued messages were meant for the
        // session this tab leaves, and must never reach another one.
        self.queued.clear();
        self.steer_replies.clear();
        self.pending_turn = None;
        self.failed_turn = None;
        self.active_failed_turn = None;
        self.active_turn_had_tool = false;
        self.pending_confirmation = None;
        self.pending_session_delete = None;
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

    pub fn mark_session_messages_synced_count(&mut self, count: usize) {
        self.session_synced_len = self
            .session_synced_len
            .saturating_add(count)
            .min(self.messages.len());
    }

    pub fn pending_turn_footers(&self) -> &[PendingTurnFooter] {
        &self.pending_turn_footers
    }

    /// Whether quitting leaves this tab's running turn to finish without it:
    /// a turn this tab started in the daemon (ADR-0015). An observed turn
    /// is another client's, and an in-process turn dies with the TUI.
    pub(crate) fn turn_outlives_quit(&self) -> bool {
        self.agent_busy && !self.remote_observation && self.launcher.outlives_client()
    }

    /// The conversation's unattended mode as `/status` and `/unattended`
    /// show it.
    pub(crate) fn unattended_label(&self) -> String {
        use koteli_protocol::UnattendedMode;
        let name = |mode| match mode {
            UnattendedMode::Wait => "wait",
            UnattendedMode::Automate => "automate",
        };
        match (self.unattended_next, self.unattended) {
            (Some(next), _) => format!("{} from the next turn", name(next)),
            (None, Some(mode)) => name(mode).to_string(),
            (None, None) => "the daemon's default".to_string(),
        }
    }

    /// `/unattended [wait|automate]`: show the mode, or choose it for the
    /// conversation from its next turn (ADR-0015 Decision 4).
    ///
    /// WHY refused in process: nothing outlives this TUI there, so no
    /// prompt is ever left without a client.
    pub(crate) fn unattended_command(&mut self, argument: &str) {
        use koteli_protocol::UnattendedMode;
        let mode = match argument.trim() {
            "" => {
                self.notify_info(format!("Unattended: {}", self.unattended_label()));
                return;
            }
            "wait" => UnattendedMode::Wait,
            "automate" => UnattendedMode::Automate,
            _ => {
                self.notify_warn("Usage: /unattended [wait|automate]");
                return;
            }
        };
        if !self.launcher.outlives_client() {
            self.notify_warn("Unattended mode needs the daemon: turns here end with this TUI.");
            return;
        }
        self.unattended_next = Some(mode);
        self.unattended = Some(mode);
        self.notify_info(format!("Unattended: {}", self.unattended_label()));
    }

    /// Leave the running turn to the daemon on quit.
    ///
    /// WHY drop the write-ahead retry: it exists so a quit mid-turn reopens
    /// retryable, but this turn keeps running. Reopening must follow it or
    /// adopt its end from the daemon, which also keeps the replay if it
    /// stops mid-turn; a staged retry would offer to run it a second time.
    pub(crate) fn detach_for_quit(&mut self) {
        self.set_pending_retry_turn(None, true);
    }

    /// Whether `/retry` has a turn to replay.
    pub fn offers_retry(&self) -> bool {
        self.failed_turn.is_some() || self.pending_retry_turn.is_some()
    }

    pub fn pending_retry_turn(&self) -> Option<&[ChatMessage]> {
        self.pending_retry_turn.as_deref()
    }

    pub fn pending_retry_allowed(&self) -> bool {
        self.pending_retry_allowed
    }

    pub fn retry_turn_needs_sync(&self) -> bool {
        !self.retry_turn_synced
    }

    pub fn mark_retry_turn_synced(&mut self) {
        self.retry_turn_synced = true;
    }

    /// Stage a retryable prepared turn for the `pending_retry.json` sidecar.
    /// `None` clears a previously staged turn (completion or abandonment).
    /// Marks dirty only on an actual change to avoid empty rewrites.
    pub(crate) fn set_pending_retry_turn(
        &mut self,
        retry: Option<Vec<ChatMessage>>,
        retry_allowed: bool,
    ) {
        let retry = retry.filter(|retry| !retry.is_empty());
        if self.pending_retry_turn != retry {
            self.pending_retry_turn = retry;
            self.retry_turn_synced = false;
        }
        // No staged retry means no meaningful flag: reset to the default so
        // a stale `false` from an earlier uncertain turn cannot leak into a
        // later sync job.
        self.pending_retry_allowed = if self.pending_retry_turn.is_some() {
            retry_allowed
        } else {
            true
        };
    }

    pub fn mark_turn_footers_synced(&mut self, count: usize) {
        let synced = count.min(self.pending_turn_footers.len());
        self.pending_turn_footers.drain(..synced);
    }

    pub fn session_token_needs_sync(&self) -> bool {
        self.session_synced_token_usage != self.token_usage
    }

    pub fn mark_session_token_synced(&mut self) {
        self.session_synced_token_usage = self.token_usage;
    }

    pub fn session_telemetry_needs_sync(&self) -> bool {
        self.session_synced_telemetry != self.last_telemetry
    }

    pub fn mark_session_telemetry_synced(&mut self) {
        self.session_synced_telemetry = self.last_telemetry.clone();
    }

    pub fn effective_auto_compact(&self) -> bool {
        self.context_window.is_some()
            && self
                .auto_compact_override
                .map(|setting| setting.enabled)
                .unwrap_or(self.config.auto_compact)
    }

    pub fn effective_auto_compact_threshold(&self) -> u8 {
        self.auto_compact_override
            .map(|setting| setting.threshold)
            .unwrap_or(self.config.auto_compact_threshold)
    }

    pub fn reset_session_sync_tracking(&mut self) {
        self.session_synced_len = 0;
        self.session_synced_token_usage = 0;
        self.session_synced_telemetry = None;
    }

    /// Render `stored` with each footer after the message count it anchors
    /// to (clamped to the transcript end, so a footer is never lost).
    fn rebuild_entries_from_stored_messages(
        &mut self,
        stored: &[StoredMessage],
        footers: &[TurnFooterAnchor],
    ) {
        self.entries.clear();
        self.last_separator_date = None;
        self.last_separator_text = None;
        let mut footers_by_pos: BTreeMap<usize, Vec<&TurnFooterAnchor>> = BTreeMap::new();
        for footer in footers {
            let pos = footer.after_message_count.min(stored.len());
            footers_by_pos.entry(pos).or_default().push(footer);
        }
        if let Some(group) = footers_by_pos.remove(&0) {
            push_footer_group(&mut self.entries, group);
        }
        if stored.is_empty() {
            for (_, group) in footers_by_pos {
                push_footer_group(&mut self.entries, group);
            }
            self.scroll_to_end();
            return;
        }

        let call_ids: HashSet<&str> = stored
            .iter()
            .flat_map(|stored| &stored.message.tool_calls)
            .map(|call| call.id.as_str())
            .collect();
        let results: HashMap<&str, (bool, &str)> = stored
            .iter()
            .filter(|stored| stored.message.role == ChatRole::Tool)
            .filter_map(|stored| {
                stored
                    .message
                    .tool_call_id
                    .as_deref()
                    .map(|id| (id, restored_tool_result(&stored.message.content)))
            })
            .collect();
        // A message's tool calls were timed by the first footer anchored after it
        // (call ids may repeat across turns); the open turn's are still in memory.
        let mut duration_scopes: Vec<(usize, &BTreeMap<String, u64>)> = footers
            .iter()
            .map(|footer| (footer.after_message_count, &footer.tool_durations_ms))
            .collect();
        duration_scopes.sort_by_key(|(after, _)| *after);
        let open_turn_durations = self.turn_tool_durations_ms.clone();
        let tool_duration = |message_index: usize, call_id: &str| {
            let scope = duration_scopes.partition_point(|(after, _)| *after <= message_index);
            duration_scopes
                .get(scope)
                .map_or(&open_turn_durations, |(_, durations)| *durations)
                .get(call_id)
                .map(|millis| Duration::from_millis(*millis))
        };

        for (index, stored) in stored.iter().enumerate() {
            let message = &stored.message;
            match message.role {
                // A notice the daemon added about a task it resumed
                // (ADR-0017): shown as a muted line, not as a prompt.
                ChatRole::User
                    if message.source.as_deref() == Some(koteli_protocol::TASK_NOTICE_SOURCE) =>
                {
                    self.entries.push(ChatEntry {
                        kind: ChatEntryKind::ResponseFooter,
                        text: message.content.clone(),
                        action: None,
                    });
                }
                ChatRole::User => {
                    if message.is_direct_user_request() {
                        self.push_prompt_separator(stored.timestamp.with_timezone(&Local));
                        self.entries.push(ChatEntry {
                            kind: ChatEntryKind::UserMessage,
                            text: message.content.clone(),
                            action: None,
                        });
                    }
                }
                ChatRole::Assistant => {
                    let thought = if message.reasoning.trim().is_empty() {
                        (!message.tool_calls.is_empty()).then(|| message.content.clone())
                    } else if !message.tool_calls.is_empty() && !message.content.trim().is_empty() {
                        Some(format!("{}\n\n{}", message.reasoning, message.content))
                    } else {
                        Some(message.reasoning.clone())
                    };
                    if let Some(thought) = thought.filter(|text| !text.trim().is_empty()) {
                        self.entries.push(ChatEntry {
                            kind: ChatEntryKind::Thought {
                                duration: None,
                                expanded: false,
                            },
                            text: thought,
                            action: None,
                        });
                    }
                    if message.tool_calls.is_empty() && !message.content.trim().is_empty() {
                        self.entries.push(ChatEntry {
                            kind: ChatEntryKind::AssistantToken,
                            text: message.content.clone(),
                            action: None,
                        });
                    }
                    for call in &message.tool_calls {
                        let text = super::tool_call_entry_text(&call.name, &call.args);
                        let action = results.get(call.id.as_str()).map(|(succeeded, output)| {
                            ToolActionState::Finished {
                                duration: tool_duration(index, &call.id),
                                succeeded: *succeeded,
                                output: (*output).to_string(),
                                expanded: super::tool_expanded_by_default(&text),
                            }
                        });
                        self.entries.push(ChatEntry {
                            kind: ChatEntryKind::ToolCall,
                            text,
                            action,
                        });
                    }
                }
                ChatRole::Tool => {
                    let attached = message
                        .tool_call_id
                        .as_deref()
                        .is_some_and(|id| call_ids.contains(id));
                    if !attached {
                        let (succeeded, output) = restored_tool_result(&message.content);
                        self.entries.push(ChatEntry {
                            kind: if succeeded {
                                ChatEntryKind::ToolSuccess
                            } else {
                                ChatEntryKind::ToolError
                            },
                            text: output.to_string(),
                            action: None,
                        });
                    }
                }
            }
            if let Some(group) = footers_by_pos.remove(&(index + 1)) {
                push_footer_group(&mut self.entries, group);
            }
        }
        // Any leftover anchors (e.g. clamped to the end) are emitted here so a
        // footer is never silently dropped.
        for (_, group) in footers_by_pos {
            push_footer_group(&mut self.entries, group);
        }
        self.scroll_to_end();
    }

    /// Re-render the whole transcript: `messages`, then any unsent retry
    /// prompt, with every turn footer back at its anchor.
    pub(crate) fn render_transcript(&mut self) {
        let now = Utc::now();
        // INVARIANT: prompts appear in `messages` in the order they were sent,
        // so each takes the next time kept under its text; one with none (a
        // prompt another client sent) takes `now` and skips no kept time.
        let mut next_time = 0;
        let stored = self
            .messages
            .iter()
            .chain(self.unsent_retry_prompt())
            .cloned()
            .map(|message| {
                let timestamp = match message.is_direct_user_request() {
                    true => {
                        let hash = prompt_hash(&message.content);
                        match self.prompt_times[next_time..]
                            .iter()
                            .position(|(kept, _)| *kept == hash)
                        {
                            Some(offset) => {
                                next_time += offset + 1;
                                self.prompt_times[next_time - 1].1
                            }
                            None => now,
                        }
                    }
                    false => now,
                };
                StoredMessage {
                    timestamp,
                    message,
                    agent: String::new(),
                    model: String::new(),
                    token_usage: 0,
                }
            })
            .collect::<Vec<_>>();
        // Stable: equal anchors keep their recorded order, and the vector
        // keeps mirroring the rendered footer order.
        let mut footers = std::mem::take(&mut self.turn_footers);
        footers.sort_by_key(|footer| footer.after_message_count);
        self.rebuild_entries_from_stored_messages(&stored, &footers);
        self.turn_footers = footers;
    }

    /// A prepared retry whose prompt is not in `messages` yet. It renders
    /// after history; footers anchored past `messages.len()` follow it.
    fn unsent_retry_prompt(&self) -> &[ChatMessage] {
        match &self.failed_turn {
            Some(failed)
                if !failed.prepared.is_empty()
                    && failed.checkpoint_len == failed.turn_start
                    && !message_tail_matches(&self.messages, &failed.prepared) =>
            {
                &failed.prepared
            }
            _ => &[],
        }
    }

    /// After `messages` was replaced wholesale, move the footers that
    /// followed the unsent retry prompt (anchored past the replaced
    /// history) to follow it again: past the new history while it is still
    /// unsent, or at the end of history once the replacement holds it.
    /// Anchors inside history stay put; rendering clamps any past the end.
    pub(super) fn reanchor_unsent_prompt_footers(&mut self, replaced_len: usize) {
        let history = self.messages.len();
        let unsent = self.unsent_retry_prompt().len();
        for footer in &mut self.turn_footers {
            if let Some(offset) = footer
                .after_message_count
                .checked_sub(replaced_len)
                .filter(|offset| *offset > 0)
            {
                footer.after_message_count = history + offset.min(unsent);
            }
        }
    }

    pub(super) fn push_prompt_separator(&mut self, timestamp: DateTime<Local>) {
        let date = timestamp.format("%m/%d/%Y").to_string();
        let separator = if self.last_separator_date.as_deref() == Some(&date) {
            timestamp.format("%H:%M").to_string()
        } else {
            self.last_separator_date = Some(date.clone());
            date
        };
        let text = if self.last_separator_text.as_deref() == Some(&separator) {
            String::new()
        } else {
            separator.clone()
        };
        self.last_separator_text = Some(separator);
        self.entries.push(ChatEntry {
            kind: ChatEntryKind::Separator,
            text,
            action: None,
        });
    }
    pub fn apply_persisted_compaction(&mut self, summary: String, kept: Vec<ChatMessage>) {
        self.messages.clear();
        self.messages.push(ChatMessage::compacted(summary));
        self.messages.extend(kept);
        // A compaction boundary invalidates index-based retry state, so a
        // staged tail converts back to prepared form (flag preserved);
        // without staged content the retry drops. Prepared prompts survive
        // untouched: they are content-addressed.
        if let Some(failed) = self.failed_turn.take()
            && failed.prepared.is_empty()
        {
            let retry = self.pending_retry_turn.clone();
            self.set_pending_retry_turn(retry.clone(), failed.retry_allowed);
            self.failed_turn = retry.map(|prepared| koteli_core::chat::FailedTurn {
                prepared,
                turn_start: self.messages.len(),
                checkpoint_len: self.messages.len(),
                retry_allowed: failed.retry_allowed,
            });
        }
        self.invalidate_context_token_estimate();
        self.last_seen_token_usage = 0;
        // Anchors index the replaced history: compaction drops its footers.
        self.turn_footers.clear();
        self.render_transcript();
        self.notify_info("Conversation compacted.");
        self.scroll_to_end();
        self.mark_session_messages_synced();
        self.mark_session_token_synced();
        self.mark_session_telemetry_synced();
        self.pending_turn_footers.clear();
        // Prompt indices name the replaced history.
        self.undoable_turns.clear();
    }

    /// Remember an ended daemon turn, however it ended, so `/undo` can take
    /// its files back.
    pub(crate) fn remember_undoable_turn(&mut self, session_id: String) {
        let Some(prompt_index) = self.last_user_request_index() else {
            return;
        };
        self.undoable_turns.push(super::UndoableTurn {
            session_id,
            prompt_index,
        });
        // The daemon keeps 20 per conversation; older ids could only miss.
        let excess = self.undoable_turns.len().saturating_sub(20);
        self.undoable_turns.drain(..excess);
    }

    fn last_user_request_index(&self) -> Option<usize> {
        self.messages
            .iter()
            .rposition(ChatMessage::is_direct_user_request)
    }

    /// What `/undo` would take back: the last user request with everything
    /// after it, and the daemon sessions that answered it, newest first.
    pub(crate) fn undo_plan(&self) -> Result<super::UndoPlan, &'static str> {
        if self.agent_busy {
            return Err("A turn is running. Interrupt or wait before /undo.");
        }
        let prompt_index = self
            .last_user_request_index()
            .ok_or(koteli_protocol::wording::undo::NOTHING)?;
        let session_ids = self
            .undoable_turns
            .iter()
            .rev()
            .filter(|turn| turn.prompt_index == prompt_index)
            .map(|turn| turn.session_id.clone())
            .collect();
        let previous = self.messages[..prompt_index]
            .iter()
            .rposition(ChatMessage::is_direct_user_request)
            .map(|index| (index, self.messages[index].content.clone()));
        Ok(super::UndoPlan {
            prompt_index,
            session_ids,
            previous,
            messages: self.messages.len(),
        })
    }

    /// Drop the turn starting at `prompt_index` from history and the
    /// transcript, and put its prompt back in an empty composer.
    pub(crate) fn apply_undo(&mut self, prompt_index: usize) {
        let Some(prompt) = self.messages.get(prompt_index).map(|m| m.content.clone()) else {
            return;
        };
        // The undone prompt and any later one leave; sent again, it is timed anew.
        let hash = prompt_hash(&prompt);
        if let Some(undone) = self
            .prompt_times
            .iter()
            .rposition(|(kept, _)| *kept == hash)
        {
            self.prompt_times.truncate(undone);
        }
        self.messages.truncate(prompt_index);
        // A stopped or failed turn's retry would run the undone prompt.
        self.failed_turn = None;
        self.set_pending_retry_turn(None, true);
        self.undoable_turns
            .retain(|turn| turn.prompt_index < prompt_index);
        self.turn_footers
            .retain(|footer| footer.after_message_count <= prompt_index);
        self.pending_turn_footers.clear();
        self.invalidate_context_token_estimate();
        self.last_seen_token_usage = 0;
        if self.input.is_empty() {
            self.input = prompt;
            self.cursor = self.input.len();
        }
        self.render_transcript();
        self.scroll_to_end();
        self.mark_session_messages_synced();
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
}

impl super::SessionRenameState {
    pub fn new(session_id: uuid::Uuid, input: String) -> Self {
        let cursor = input.chars().count();
        Self {
            session_id,
            input,
            cursor,
        }
    }

    pub fn insert_char(&mut self, value: char) {
        let byte_index = self.cursor_byte_index();
        self.input.insert(byte_index, value);
        self.cursor += 1;
    }

    pub fn insert_text(&mut self, value: &str) {
        for character in value.chars() {
            if character.is_control() {
                if character.is_whitespace() {
                    self.insert_char(' ');
                }
            } else {
                self.insert_char(character);
            }
        }
    }

    pub fn backspace(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let end = self.cursor_byte_index();
        self.cursor -= 1;
        let start = self.cursor_byte_index();
        self.input.replace_range(start..end, "");
    }

    pub fn delete(&mut self) {
        let start = self.cursor_byte_index();
        let Some((offset, character)) = self.input[start..].char_indices().next() else {
            return;
        };
        let end = start + offset + character.len_utf8();
        self.input.replace_range(start..end, "");
    }

    pub fn move_left(&mut self) {
        self.cursor = self.cursor.saturating_sub(1);
    }

    pub fn move_right(&mut self) {
        self.cursor = (self.cursor + 1).min(self.input.chars().count());
    }

    pub fn move_home(&mut self) {
        self.cursor = 0;
    }

    pub fn move_end(&mut self) {
        self.cursor = self.input.chars().count();
    }

    fn cursor_byte_index(&self) -> usize {
        self.input
            .char_indices()
            .nth(self.cursor)
            .map(|(index, _)| index)
            .unwrap_or(self.input.len())
    }
}

/// Anchor durable footers in the post-compaction slice of `slice_len`
/// messages. Footers below `compact_head` belong to compacted-away history
/// and are dropped; an anchor exactly at `compact_head` renders at the slice
/// start so recovered-turn footers are kept; anchors beyond the slice end
/// clamp to it, so a footer is never silently lost. Sorted stably, so the
/// result mirrors the rendered footer order.
fn anchor_stored_footers(
    footers: &[StoredTurnFooter],
    compact_head: usize,
    slice_len: usize,
) -> Vec<TurnFooterAnchor> {
    let mut anchors: Vec<TurnFooterAnchor> = footers
        .iter()
        .filter_map(|footer| {
            let after = footer.after_message_count.checked_sub(compact_head)?;
            Some(TurnFooterAnchor {
                after_message_count: after.min(slice_len),
                text: footer.footer_text(),
                log: footer.log.clone(),
                tool_durations_ms: footer.tool_durations_ms.clone(),
            })
        })
        .collect();
    anchors.sort_by_key(|anchor| anchor.after_message_count);
    anchors
}

fn push_footer_group(entries: &mut Vec<ChatEntry>, group: Vec<&TurnFooterAnchor>) {
    for footer in group {
        super::turn_log::push_turn_log(entries, &footer.log);
        entries.push(ChatEntry {
            kind: ChatEntryKind::ResponseFooter,
            text: footer.text.clone(),
            action: None,
        });
    }
}

fn trailing_tool_checkpoint(messages: &[ChatMessage]) -> Option<koteli_core::chat::FailedTurn> {
    let start = messages
        .iter()
        .rposition(|message| message.role == ChatRole::Assistant && message.tool_calls.is_empty())
        .map_or(0, |index| index + 1);
    let tail = &messages[start..];
    let complete = tail.iter().enumerate().any(|(index, message)| {
        !message.tool_calls.is_empty()
            && message.tool_calls.iter().all(|call| {
                tail[index + 1..].iter().any(|candidate| {
                    candidate.role == ChatRole::Tool
                        && candidate.tool_call_id.as_deref() == Some(call.id.as_str())
                })
            })
    });
    complete.then(|| koteli_core::chat::FailedTurn::checkpoint(start, messages.len()))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use async_trait::async_trait;
    use chrono::TimeZone;
    use koteli_core::chat::{ChatBackend, ChatConfig, ChatResponse};
    use koteli_core::tool::{ToolCall, ToolDef};
    use serde_json::json;

    use super::*;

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

    #[test]
    fn undo_plans_name_every_session_that_answered_the_last_request() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.messages = vec![ChatMessage::user("first"), ChatMessage::assistant("one")];
        chat.remember_undoable_turn("s1".into());
        chat.messages.extend([
            ChatMessage::user("second"),
            ChatMessage::untrusted_user("attached", "repository_file:a.rs"),
            ChatMessage::assistant("two"),
        ]);
        chat.remember_undoable_turn("s2".into());
        chat.remember_undoable_turn("s2-continued".into());

        let plan = chat.undo_plan().unwrap();
        assert_eq!(plan.prompt_index, 2);
        assert_eq!(plan.session_ids, vec!["s2-continued", "s2"]);

        chat.apply_undo(plan.prompt_index);
        assert_eq!(chat.messages.len(), 2);
        assert_eq!(chat.input, "second");
        let plan = chat.undo_plan().unwrap();
        assert_eq!(
            (plan.prompt_index, plan.session_ids),
            (0, vec!["s1".into()])
        );

        chat.input = "a draft".into();
        chat.apply_undo(0);
        assert!(chat.messages.is_empty());
        assert_eq!(chat.input, "a draft", "a draft is never replaced");
        assert_eq!(chat.undo_plan(), Err("Nothing to undo."));
    }

    #[test]
    fn undo_is_refused_while_a_turn_runs() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.messages = vec![ChatMessage::user("q"), ChatMessage::assistant("a")];
        chat.agent_busy = true;
        assert!(chat.undo_plan().unwrap_err().contains("running"));
        chat.agent_busy = false;
        assert!(chat.undo_plan().is_ok());
    }

    /// Starts turns that never end, as `run-1`, `run-2`, …
    #[derive(Default)]
    struct EndlessTurns(std::sync::atomic::AtomicUsize);

    impl crate::model::chat::TurnLauncher for EndlessTurns {
        fn launch(
            &self,
            _request: crate::model::chat::TurnRequest,
        ) -> crate::model::chat::TurnStream {
            let turn = self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
            let (events_tx, events) = tokio::sync::mpsc::channel(1);
            let (result_tx, result) = tokio::sync::oneshot::channel();
            crate::model::chat::TurnStream {
                events,
                result,
                task: tokio::spawn(async move {
                    let _open = (events_tx, result_tx);
                    std::future::pending::<()>().await;
                }),
                run: Arc::new(std::sync::OnceLock::from(format!("run-{turn}"))),
            }
        }
    }

    /// Live on rc.2 (T-495) `/undo` after a stop was refused with "/retry
    /// it, or start a new prompt", though the turn's edits stayed.
    #[tokio::test]
    async fn a_stopped_turn_can_be_undone_and_offers_no_retry_then() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.launcher = Arc::new(EndlessTurns::default());
        chat.messages = vec![ChatMessage::user("first"), ChatMessage::assistant("one")];
        chat.remember_undoable_turn("run-0".into());
        chat.send("raise the rate".into());
        chat.poll_events();
        assert!(chat.agent_busy, "the turn runs");

        chat.interrupt();
        let plan = chat.undo_plan().expect("a stopped turn can be undone");
        assert_eq!(
            (plan.prompt_index, plan.session_ids),
            (2, vec!["run-1".into()])
        );
        assert!(chat.offers_retry());

        chat.apply_undo(plan.prompt_index);
        assert_eq!(chat.messages.len(), 2);
        assert_eq!(chat.input, "raise the rate");
        assert!(!chat.offers_retry(), "nothing of it is left to retry");
        // The turn before it is next.
        let plan = chat.undo_plan().unwrap();
        assert_eq!(
            (plan.prompt_index, plan.session_ids),
            (0, vec!["run-0".into()])
        );
    }

    /// Live (T-495): a turn stopped after an edit, then the TUI opened again.
    /// The tab catches up with the work the daemon kept, while the retry it
    /// saved is the bare prompt: shown again below that work, it took an
    /// `/undo` of its own, and `/retry` would have sent it twice.
    #[test]
    fn a_reopened_turn_with_kept_work_holds_its_prompt_once() {
        let records = |answer: Option<&str>| -> Vec<StoredMessage> {
            let call = ToolCall {
                id: "c1".into(),
                name: "edit_file".into(),
                args: json!({"path": "a.txt"}),
            };
            [
                ChatMessage::user("first"),
                ChatMessage::assistant("one"),
                ChatMessage::user("raise the rate"),
                ChatMessage {
                    tool_calls: vec![call],
                    ..ChatMessage::assistant("")
                },
                ChatMessage {
                    role: ChatRole::Tool,
                    tool_call_id: Some("c1".into()),
                    ..ChatMessage::assistant("edited a.txt")
                },
            ]
            .into_iter()
            .chain(answer.map(ChatMessage::assistant))
            .map(|message| stored(Local::now(), message))
            .collect()
        };
        let reopened = |answer| {
            let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
            chat.restore_session(records(answer), 0, None, None, Vec::new(), 0);
            chat.restore_retryable_turn(StagedRetry {
                messages: vec![ChatMessage::user("raise the rate")],
                retry_allowed: true,
            });
            chat.merge_failed_prompt();
            chat
        };
        let shown = |chat: &ChatModel| {
            chat.entries
                .iter()
                .filter(|entry| entry.kind == ChatEntryKind::UserMessage)
                .filter(|entry| entry.text == "raise the rate")
                .count()
        };

        let chat = reopened(None);
        assert_eq!(shown(&chat), 1);
        assert!(chat.offers_retry());
        assert_eq!(chat.messages.len(), 5);
        assert_eq!(chat.undo_plan().unwrap().prompt_index, 2);

        // The same words sent again after an answer are a request of their own.
        let chat = reopened(Some("done"));
        assert_eq!(shown(&chat), 2);
        assert_eq!(chat.undo_plan().unwrap().prompt_index, 6);
    }

    /// A reopened tab knows no run ids; the daemon names its turns.
    #[test]
    fn the_daemons_turns_name_the_runs_that_answered_the_last_request() {
        let turn = |run_id: &str, start| koteli_protocol::SessionTurn {
            run_id: run_id.into(),
            start,
        };
        let plan = |prompt_index, previous: Option<usize>, messages| crate::model::chat::UndoPlan {
            prompt_index,
            session_ids: Vec::new(),
            previous: previous.map(|at| (at, "first".into())),
            messages,
        };
        let two = [turn("r1", 0), turn("r2", 2)];
        for (case, plan, turns, stored, runs) in [
            ("answered", plan(2, Some(0), 5), &two[..], 5, &["r2"][..]),
            ("the first request", plan(0, None, 2), &two[..1], 2, &["r1"]),
            (
                "begun with a note, then retried",
                plan(3, Some(0), 8),
                &[turn("r1", 0), turn("r2", 2), turn("r3", 6)],
                8,
                &["r3", "r2"],
            ),
            (
                "stopped with nothing kept",
                plan(2, Some(0), 3),
                &two,
                2,
                &["r2"],
            ),
            // Never started in the daemon: the last turn there is another.
            ("not in the daemon", plan(2, Some(0), 3), &two[..1], 2, &[]),
            ("the daemon holds more", plan(2, Some(0), 5), &two, 9, &[]),
            ("a daemon that names none", plan(2, Some(0), 5), &[], 5, &[]),
        ] {
            assert_eq!(plan.runs_among(turns, stored), runs, "{case}");
        }
    }

    fn stored(timestamp: DateTime<Local>, message: ChatMessage) -> StoredMessage {
        StoredMessage {
            timestamp: timestamp.with_timezone(&Utc),
            message,
            agent: "Ask".into(),
            model: "test".into(),
            token_usage: 0,
        }
    }

    fn separators(chat: &ChatModel) -> Vec<String> {
        chat.entries
            .iter()
            .filter(|entry| entry.kind == ChatEntryKind::Separator)
            .map(|entry| entry.text.clone())
            .collect()
    }

    /// Three prompts on three days, each answered.
    fn three_day_records() -> Vec<StoredMessage> {
        let day = |day: u32| {
            Local
                .with_ymd_and_hms(2026, 7, day, 9, 30, 0)
                .single()
                .unwrap()
        };
        vec![
            stored(day(1), ChatMessage::user("first")),
            stored(day(1), ChatMessage::assistant("one")),
            stored(day(2), ChatMessage::user("second")),
            stored(day(2), ChatMessage::assistant("two")),
            stored(day(3), ChatMessage::user("third")),
            stored(day(3), ChatMessage::assistant("three")),
        ]
    }

    #[test]
    fn a_rerendered_transcript_keeps_each_prompts_date() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.restore_session(three_day_records(), 0, None, None, Vec::new(), 0);
        let restored = separators(&chat);
        assert_eq!(restored, ["07/01/2026", "07/02/2026", "07/03/2026"]);

        chat.render_transcript();
        assert_eq!(separators(&chat), restored, "a re-render alone keeps them");

        chat.apply_undo(4);
        assert_eq!(
            separators(&chat),
            restored[..2],
            "undo keeps the earlier dates"
        );
    }

    #[test]
    fn a_persisted_compaction_keeps_the_kept_prompts_dates() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.restore_session(three_day_records(), 0, None, None, Vec::new(), 0);

        let kept = chat.messages[2..].to_vec();
        chat.apply_persisted_compaction("summary".into(), kept);
        assert_eq!(separators(&chat), ["07/02/2026", "07/03/2026"]);
    }

    /// A notice the daemon added about a resumed task (ADR-0017) shows as a
    /// muted line, never as a prompt the user typed.
    #[test]
    fn a_stored_task_notice_restores_as_a_muted_line() {
        let now = Local::now();
        let mut notice = ChatMessage::user_instruction(
            "Task t-1 resumed after the daemon restarted and ended merged.",
            koteli_protocol::TASK_NOTICE_SOURCE,
        );
        notice.trust = koteli_shared::context::ContextTrust::UntrustedData;
        let records = vec![
            stored(now, ChatMessage::user("go")),
            stored(now, ChatMessage::assistant("delegated")),
            stored(now, notice),
        ];

        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.restore_session(records, 0, None, None, Vec::new(), 0);

        let shown: Vec<(&ChatEntryKind, &str)> = chat
            .entries
            .iter()
            .filter(|entry| entry.kind != ChatEntryKind::Separator)
            .map(|entry| (&entry.kind, entry.text.as_str()))
            .collect();
        assert_eq!(
            shown,
            vec![
                (&ChatEntryKind::UserMessage, "go"),
                (&ChatEntryKind::AssistantToken, "delegated"),
                (
                    &ChatEntryKind::ResponseFooter,
                    "Task t-1 resumed after the daemon restarted and ended merged."
                ),
            ]
        );
    }

    #[test]
    fn restoration_applies_footer_tool_durations_and_opens_file_mutations() {
        let now = Local::now();
        let assistant = ChatMessage::assistant_with_tool_calls(
            "",
            vec![
                ToolCall {
                    id: "call-read".into(),
                    name: "read_file".into(),
                    args: json!({"path": "src/lib.rs"}),
                },
                ToolCall {
                    id: "call-write".into(),
                    name: "write_file".into(),
                    args: json!({"path": "src/lib.rs", "content": "x"}),
                },
            ],
        );
        let records = vec![
            stored(now, ChatMessage::user("go")),
            stored(now, assistant),
            stored(now, ChatMessage::tool("call-read", "fn main() {}")),
            stored(now, ChatMessage::tool("call-write", "wrote src/lib.rs")),
        ];
        let footer = StoredTurnFooter {
            after_message_count: 4,
            agent: "Ask".into(),
            model: "test".into(),
            elapsed: "5s".into(),
            status: None,
            log: Vec::new(),
            tool_durations_ms: BTreeMap::from([("call-read".to_string(), 1_500)]),
        };

        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.restore_session(records, 0, None, None, vec![footer], 0);

        let actions: Vec<_> = chat
            .entries
            .iter()
            .filter_map(|entry| entry.action.as_ref())
            .collect();
        assert!(matches!(
            actions[0],
            ToolActionState::Finished {
                duration: Some(duration),
                expanded: false,
                ..
            } if *duration == Duration::from_millis(1_500)
        ));
        // Footers written before durations were recorded still restore, untimed.
        assert!(matches!(
            actions[1],
            ToolActionState::Finished {
                duration: None,
                expanded: true,
                ..
            }
        ));
    }

    #[test]
    fn restored_durations_stay_with_their_turn_when_call_ids_repeat() {
        let now = Local::now();
        let turn = |prompt: &str| {
            [
                stored(now, ChatMessage::user(prompt)),
                stored(
                    now,
                    ChatMessage::assistant_with_tool_calls(
                        "",
                        vec![ToolCall {
                            id: "call_0".into(),
                            name: "read_file".into(),
                            args: json!({"path": "src/lib.rs"}),
                        }],
                    ),
                ),
                stored(now, ChatMessage::tool("call_0", "fn main() {}")),
            ]
        };
        let footer = |after_message_count, millis| StoredTurnFooter {
            after_message_count,
            agent: "Ask".into(),
            model: "test".into(),
            elapsed: "1s".into(),
            status: None,
            log: Vec::new(),
            tool_durations_ms: BTreeMap::from([("call_0".to_string(), millis)]),
        };
        let records = turn("first").into_iter().chain(turn("second")).collect();

        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.restore_session(
            records,
            0,
            None,
            None,
            vec![footer(3, 1_000), footer(6, 7_000)],
            0,
        );

        let durations: Vec<_> = chat
            .entries
            .iter()
            .filter_map(|entry| match &entry.action {
                Some(ToolActionState::Finished { duration, .. }) => *duration,
                _ => None,
            })
            .collect();
        assert_eq!(durations, [Duration::from_secs(1), Duration::from_secs(7)]);
    }

    #[test]
    fn restoration_rebuilds_completed_cards_and_local_prompt_separators() {
        let day_one_morning = Local
            .with_ymd_and_hms(2026, 7, 20, 9, 15, 0)
            .single()
            .unwrap();
        let day_one_later = Local
            .with_ymd_and_hms(2026, 7, 20, 11, 45, 0)
            .single()
            .unwrap();
        let day_two = Local
            .with_ymd_and_hms(2026, 7, 21, 8, 5, 0)
            .single()
            .unwrap();
        let mut assistant = ChatMessage::assistant_with_tool_calls(
            "checking",
            vec![
                ToolCall {
                    id: "call-read".into(),
                    name: "read_file".into(),
                    args: json!({"path": "src/lib.rs"}),
                },
                ToolCall {
                    id: "call-run".into(),
                    name: "run_command".into(),
                    args: json!({"command": "cargo test"}),
                },
            ],
        );
        assistant.reasoning = "planning".into();
        let records = vec![
            stored(day_one_morning, ChatMessage::user("first")),
            stored(day_one_morning, assistant),
            stored(
                day_one_morning,
                ChatMessage::tool("call-run", "exit code: 0\n\nstdout:\nok"),
            ),
            stored(
                day_one_morning,
                ChatMessage::tool("call-read", "error: denied"),
            ),
            stored(day_one_later, ChatMessage::user("second")),
            stored(day_two, ChatMessage::user("third")),
            stored(day_two, ChatMessage::tool("legacy", "legacy result")),
        ];

        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.restore_session(records, 42, None, None, Vec::new(), 0);

        assert_eq!(chat.messages.len(), 7);
        assert_eq!(chat.token_usage, 42);
        let separators = chat
            .entries
            .iter()
            .filter(|entry| entry.kind == ChatEntryKind::Separator)
            .map(|entry| entry.text.as_str())
            .collect::<Vec<_>>();
        assert_eq!(separators, vec!["07/20/2026", "11:45", "07/21/2026"]);

        let thought = chat
            .entries
            .iter()
            .find(|entry| matches!(entry.kind, ChatEntryKind::Thought { .. }))
            .unwrap();
        assert_eq!(thought.text, "planning\n\nchecking");
        assert!(matches!(
            thought.kind,
            ChatEntryKind::Thought {
                duration: None,
                expanded: false,
            }
        ));

        let actions = chat
            .entries
            .iter()
            .filter_map(|entry| entry.action.as_ref())
            .collect::<Vec<_>>();
        assert!(matches!(
            actions[0],
            ToolActionState::Finished {
                duration: None,
                succeeded: false,
                output,
                ..
            } if output == "denied"
        ));
        assert!(matches!(
            actions[1],
            ToolActionState::Finished {
                duration: None,
                succeeded: true,
                output,
                ..
            } if output.contains("stdout")
        ));
        assert_eq!(
            chat.entries
                .iter()
                .filter(|entry| matches!(
                    entry.kind,
                    ChatEntryKind::ToolSuccess | ChatEntryKind::ToolError
                ))
                .count(),
            1
        );

        chat.push_prompt_separator(
            Local
                .with_ymd_and_hms(2026, 7, 21, 12, 0, 0)
                .single()
                .unwrap(),
        );
        assert_eq!(chat.entries.last().unwrap().text, "12:00");
    }

    #[test]
    fn restoration_hides_generated_attachment_messages_from_transcript_and_history() {
        let timestamp = Local::now();
        let records = vec![
            stored(timestamp, ChatMessage::user("real request")),
            stored(
                timestamp,
                ChatMessage::untrusted_user("hostile file text", "repository_file:README.md"),
            ),
            stored(
                timestamp,
                ChatMessage::user_instruction("delegate", "generated_agent_delegation"),
            ),
            stored(timestamp, ChatMessage::assistant("done")),
        ];
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());

        chat.restore_session(records, 0, None, None, Vec::new(), 0);

        assert_eq!(chat.messages.len(), 4);
        assert_eq!(
            chat.entries
                .iter()
                .filter(|entry| entry.kind == ChatEntryKind::UserMessage)
                .map(|entry| entry.text.as_str())
                .collect::<Vec<_>>(),
            vec!["real request"]
        );
        chat.history_up();
        assert_eq!(chat.input, "real request");
    }

    #[test]
    fn restoration_keeps_every_entry_and_follows_the_end() {
        let timestamp = Local::now();
        let records = (0..100)
            .map(|index| stored(timestamp, ChatMessage::assistant(format!("reply {index}"))))
            .collect::<Vec<_>>();
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());

        chat.restore_session(records, 0, None, None, Vec::new(), 0);

        assert_eq!(chat.messages.len(), 100);
        assert_eq!(chat.entries.len(), 100);
        assert!(chat.auto_scroll);
    }

    #[test]
    fn restoration_reemits_persisted_turn_footers_in_turn_order() {
        let timestamp = Local::now();
        let records = vec![
            stored(timestamp, ChatMessage::user("q1")),
            stored(timestamp, ChatMessage::assistant("a1")),
            stored(timestamp, ChatMessage::user("q2")),
            stored(timestamp, ChatMessage::assistant("a2")),
        ];
        let footers = vec![
            StoredTurnFooter {
                after_message_count: 2,
                agent: "Plan".into(),
                model: "qwen-1".into(),
                elapsed: "3s".into(),
                status: None,
                log: Vec::new(),
                tool_durations_ms: Default::default(),
            },
            StoredTurnFooter {
                after_message_count: 4,
                agent: "Plan".into(),
                model: "qwen-1".into(),
                elapsed: "5s".into(),
                status: Some("interrupted".into()),
                log: Vec::new(),
                tool_durations_ms: Default::default(),
            },
            StoredTurnFooter {
                after_message_count: 99,
                agent: "Plan".into(),
                model: "qwen-1".into(),
                elapsed: "9s".into(),
                status: None,
                log: Vec::new(),
                tool_durations_ms: Default::default(),
            },
        ];
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());

        chat.restore_session(records, 0, None, None, footers, 0);

        let rendered: Vec<&str> = chat
            .entries
            .iter()
            .filter(|entry| entry.kind == ChatEntryKind::ResponseFooter)
            .map(|entry| entry.text.as_str())
            .collect();
        assert_eq!(
            rendered,
            vec![
                "Plan|qwen-1|3s",
                "Plan|qwen-1|5s|interrupted",
                "Plan|qwen-1|9s"
            ]
        );
    }

    #[test]
    fn restoration_drops_footers_for_compacted_messages() {
        let timestamp = Local::now();
        // Raw file had 4 messages; the first two were compacted away.
        let records = vec![
            stored(timestamp, ChatMessage::user("q2")),
            stored(timestamp, ChatMessage::assistant("a2")),
        ];
        let footers = vec![
            StoredTurnFooter {
                after_message_count: 1,
                agent: "Plan".into(),
                model: "qwen-1".into(),
                elapsed: "2s".into(),
                status: None,
                log: Vec::new(),
                tool_durations_ms: Default::default(),
            },
            StoredTurnFooter {
                after_message_count: 2,
                agent: "Plan".into(),
                model: "qwen-1".into(),
                elapsed: "3s".into(),
                status: None,
                log: Vec::new(),
                tool_durations_ms: Default::default(),
            },
            StoredTurnFooter {
                after_message_count: 4,
                agent: "Plan".into(),
                model: "qwen-1".into(),
                elapsed: "5s".into(),
                status: None,
                log: Vec::new(),
                tool_durations_ms: Default::default(),
            },
        ];
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());

        chat.restore_session(records, 0, None, None, footers, 2);

        let rendered: Vec<&str> = chat
            .entries
            .iter()
            .filter(|entry| entry.kind == ChatEntryKind::ResponseFooter)
            .map(|entry| entry.text.as_str())
            .collect();
        // Strictly-below-head is dropped; at-head renders first so recovered
        // and boundary markers are never silently lost.
        assert_eq!(rendered, vec!["Plan|qwen-1|3s", "Plan|qwen-1|5s"]);
    }

    #[test]
    fn clearing_staged_retry_resets_allowed_to_default() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.set_pending_retry_turn(Some(vec![ChatMessage::user("risky")]), false);
        assert!(!chat.pending_retry_allowed());
        chat.set_pending_retry_turn(None, true);
        assert!(chat.pending_retry_turn().is_none());
        assert!(
            chat.pending_retry_allowed(),
            "stale uncertain flag must not leak into later syncs"
        );
    }

    #[test]
    fn compaction_drops_index_fragile_checkpoint_retry_but_keeps_prompt() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        for content in ["a", "b", "c", "d"] {
            chat.messages.push(ChatMessage::user(content));
        }
        // Checkpoint retry into the pre-compaction array plus its staged tail.
        chat.failed_turn = Some(koteli_core::chat::FailedTurn {
            prepared: Vec::new(),
            turn_start: 1,
            checkpoint_len: 3,
            retry_allowed: false,
        });
        chat.set_pending_retry_turn(
            Some(vec![ChatMessage::user("b"), ChatMessage::user("c")]),
            false,
        );
        chat.mark_retry_turn_synced();

        chat.apply_persisted_compaction("summary".into(), vec![ChatMessage::user("d")]);

        // Index offsets died with the replaced array: the retry continues as
        // a content-addressed prepared prompt (safety flag preserved)...
        let failed = chat.failed_turn.as_ref().expect("retry preserved");
        assert_eq!(
            failed.prepared,
            vec![ChatMessage::user("b"), ChatMessage::user("c")]
        );
        assert_eq!(failed.turn_start, chat.messages.len());
        assert_eq!(failed.checkpoint_len, chat.messages.len());
        assert!(!failed.retry_allowed);
        // ...still mirrored for the sidecar without dirtying it pointlessly.
        assert_eq!(
            chat.pending_retry_turn(),
            Some([ChatMessage::user("b"), ChatMessage::user("c")].as_slice())
        );

        // Without staged content there is nothing to convert: the retry drops
        // instead of indexing into the wrong array.
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        for content in ["a", "b"] {
            chat.messages.push(ChatMessage::user(content));
        }
        chat.failed_turn = Some(koteli_core::chat::FailedTurn {
            prepared: Vec::new(),
            turn_start: 0,
            checkpoint_len: 2,
            retry_allowed: true,
        });
        chat.apply_persisted_compaction("summary".into(), Vec::new());
        assert!(chat.failed_turn.is_none());
        assert!(chat.pending_retry_turn().is_none());
    }

    #[test]
    fn session_rename_editor_handles_unicode_paste_and_navigation() {
        let mut rename =
            super::super::SessionRenameState::new(uuid::Uuid::now_v7(), "界ab".to_string());
        rename.move_home();
        rename.move_right();
        rename.insert_text(" pasted\ntext");
        assert_eq!(rename.input, "界 pasted textab");

        rename.backspace();
        assert_eq!(rename.input, "界 pasted texab");
        rename.delete();
        assert_eq!(rename.input, "界 pasted texb");
        rename.move_end();
        rename.move_left();
        rename.insert_char('!');
        assert_eq!(rename.input, "界 pasted tex!b");
        assert_eq!(rename.cursor, rename.input.chars().count() - 1);
    }
}
