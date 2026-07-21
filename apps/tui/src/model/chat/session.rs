use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Local, Utc};
use kxai_core::tool::{ChatMessage, ChatRole};

use crate::session::{SessionInfo, StoredMessage};

use super::{ChatEntry, ChatEntryKind, ChatModel, ToolActionState};

pub struct ChatCompaction {
    pub compacted_messages: Vec<ChatMessage>,
    pub active_messages: Vec<ChatMessage>,
}

fn restored_tool_result(content: &str) -> (bool, &str) {
    content
        .strip_prefix("error: ")
        .map_or((true, content), |error| (false, error))
}

impl ChatModel {
    pub fn restore_session(&mut self, stored: Vec<StoredMessage>, token_usage: u64) {
        self.messages = stored.iter().map(|stored| stored.message.clone()).collect();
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
        self.pending_session_delete = None;
        self.rebuild_entries_from_stored_messages(&stored);
    }

    #[cfg(test)]
    pub fn start_new_session(&mut self) {
        self.reset_chat_state("Started new session.");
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
        self.entries.clear();
        self.input.clear();
        self.cursor = 0;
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
        self.tool_toggle_areas.clear();
        self.pending_tool_viewport_adjustment = None;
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

    fn rebuild_entries_from_stored_messages(&mut self, stored: &[StoredMessage]) {
        self.entries.clear();
        self.last_separator_date = None;
        self.last_separator_text = None;
        self.tool_toggle_areas.clear();
        self.pending_tool_viewport_adjustment = None;
        if stored.is_empty() {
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

        for stored in stored {
            let message = &stored.message;
            match message.role {
                ChatRole::User => {
                    self.push_prompt_separator(stored.timestamp.with_timezone(&Local));
                    self.entries.push(ChatEntry {
                        kind: ChatEntryKind::UserMessage,
                        text: message.content.clone(),
                        action: None,
                        render_key: None,
                        cached_lines: Vec::new(),
                        cached_width: 0,
                    });
                }
                ChatRole::Assistant => {
                    if !message.content.is_empty() {
                        self.entries.push(ChatEntry {
                            kind: ChatEntryKind::AssistantToken,
                            text: message.content.clone(),
                            action: None,
                            render_key: None,
                            cached_lines: Vec::new(),
                            cached_width: 0,
                        });
                    }
                    for call in &message.tool_calls {
                        let args = serde_json::to_string_pretty(&call.args).unwrap_or_default();
                        let action = results.get(call.id.as_str()).map(|(succeeded, output)| {
                            ToolActionState::Finished {
                                duration: None,
                                succeeded: *succeeded,
                                output: (*output).to_string(),
                                expanded: false,
                            }
                        });
                        self.entries.push(ChatEntry {
                            kind: ChatEntryKind::ToolCall,
                            text: format!("[{}] {args}", call.name),
                            action,
                            render_key: None,
                            cached_lines: Vec::new(),
                            cached_width: 0,
                        });
                    }
                }
                ChatRole::Tool => {
                    if message
                        .tool_call_id
                        .as_deref()
                        .is_some_and(|id| call_ids.contains(id))
                    {
                        continue;
                    }
                    let (succeeded, output) = restored_tool_result(&message.content);
                    self.entries.push(ChatEntry {
                        kind: if succeeded {
                            ChatEntryKind::ToolSuccess
                        } else {
                            ChatEntryKind::ToolError
                        },
                        text: output.to_string(),
                        action: None,
                        render_key: None,
                        cached_lines: Vec::new(),
                        cached_width: 0,
                    });
                }
            }
        }
        self.scroll_to_end();
    }

    fn rebuild_entries_from_messages(&mut self) {
        let timestamp = Utc::now();
        let stored = self
            .messages
            .iter()
            .cloned()
            .map(|message| StoredMessage {
                timestamp,
                message,
                agent: String::new(),
                model: String::new(),
                token_usage: 0,
            })
            .collect::<Vec<_>>();
        self.rebuild_entries_from_stored_messages(&stored);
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
            render_key: None,
            cached_lines: Vec::new(),
            cached_width: 0,
        });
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
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use async_trait::async_trait;
    use chrono::TimeZone;
    use kxai_core::chat::{ChatBackend, ChatConfig, ChatResponse};
    use kxai_core::tool::{ToolCall, ToolDef};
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
        ) -> Result<ChatResponse, String> {
            Ok(ChatResponse {
                content: String::new(),
                tool_calls: Vec::new(),
                token_usage: 0,
            })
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
        let assistant = ChatMessage::assistant_with_tool_calls(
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
        chat.restore_session(records, 42);

        assert_eq!(chat.messages.len(), 7);
        assert_eq!(chat.token_usage, 42);
        let separators = chat
            .entries
            .iter()
            .filter(|entry| entry.kind == ChatEntryKind::Separator)
            .map(|entry| entry.text.as_str())
            .collect::<Vec<_>>();
        assert_eq!(separators, vec!["07/20/2026", "11:45", "07/21/2026"]);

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
}
