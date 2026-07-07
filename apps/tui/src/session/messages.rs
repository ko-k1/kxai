use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Utc};
use kxai_core::tool::{ChatMessage, ChatRole, ToolCall};
use serde::Deserialize;
use uuid::Uuid;

use super::{SessionAction, SessionStore, StoredMessage};

#[derive(Debug, Deserialize)]
struct LegacyStoredMessage {
    timestamp: Option<DateTime<Utc>>,
    role: String,
    content: String,
    #[serde(default)]
    tool_call_id: Option<String>,
    #[serde(default)]
    tool_calls: Vec<ToolCall>,
    #[serde(default)]
    agent: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    token_usage: Option<u64>,
}

impl SessionStore {
    pub fn append_chat_message(
        &mut self,
        session_id: Uuid,
        message: ChatMessage,
        agent: &str,
        model: &str,
        token_usage: u64,
    ) {
        let title_candidate = if message.role == ChatRole::User {
            Some(message.content.chars().take(60).collect::<String>())
        } else {
            None
        };
        let msg = StoredMessage {
            timestamp: Self::now_ts(),
            message,
            agent: agent.to_string(),
            model: model.to_string(),
            token_usage,
        };
        self.append_message(session_id, &msg);
        if let Some(s) = self.sessions.iter_mut().find(|s| s.id == session_id) {
            s.message_count = s.message_count.saturating_add(1);
            s.agent = agent.to_string();
            s.model = model.to_string();
            s.updated_at = Utc::now();
            if s.title.is_empty()
                && let Some(title) = title_candidate
                && !title.trim().is_empty()
            {
                s.title = title;
            }
        }
        self.save_index();
    }

    pub fn append_message(&self, session_id: Uuid, msg: &StoredMessage) {
        let dir = self.sessions_dir.join(session_id.to_string());
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("messages.jsonl");
        if let Ok(line) = serde_json::to_string(msg) {
            let _ = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .and_then(|mut f| {
                    use std::io::Write;
                    writeln!(&mut f, "{line}")
                });
        }
    }

    pub fn load_messages(&self, session_id: Uuid) -> Vec<StoredMessage> {
        let compact_head = self
            .sessions
            .iter()
            .find(|s| s.id == session_id)
            .map(|s| s.compact_head)
            .unwrap_or(0);

        self.load_message_lines(session_id)
            .into_iter()
            .skip(compact_head)
            .filter_map(|line| Self::parse_stored_message(&line))
            .collect()
    }

    pub fn load_all_messages(&self, session_id: Uuid) -> Vec<StoredMessage> {
        self.load_message_lines(session_id)
            .into_iter()
            .filter_map(|line| Self::parse_stored_message(&line))
            .collect()
    }

    fn load_message_lines(&self, session_id: Uuid) -> Vec<String> {
        let path = self.get_messages_path(session_id);
        let contents = match std::fs::read_to_string(&path) {
            Ok(c) => c,
            Err(_) => return Vec::new(),
        };
        contents.lines().map(ToOwned::to_owned).collect()
    }

    fn parse_stored_message(line: &str) -> Option<StoredMessage> {
        serde_json::from_str::<StoredMessage>(line)
            .ok()
            .or_else(|| Self::parse_legacy_stored_message(line))
    }

    fn parse_legacy_stored_message(line: &str) -> Option<StoredMessage> {
        let legacy: LegacyStoredMessage = serde_json::from_str(line).ok()?;
        let role = match legacy.role.to_ascii_lowercase().as_str() {
            "user" => ChatRole::User,
            "assistant" => ChatRole::Assistant,
            "tool" => ChatRole::Tool,
            _ => return None,
        };
        Some(StoredMessage {
            timestamp: legacy.timestamp.unwrap_or_else(Self::now_ts),
            message: ChatMessage {
                role,
                content: legacy.content,
                tool_call_id: legacy.tool_call_id,
                tool_calls: legacy.tool_calls,
            },
            agent: legacy.agent.unwrap_or_default(),
            model: legacy.model.unwrap_or_default(),
            token_usage: legacy.token_usage.unwrap_or(0),
        })
    }

    pub fn raw_message_count(&self, session_id: Uuid) -> usize {
        self.load_message_lines(session_id).len()
    }

    pub fn archive_compacted_messages(&self, session_id: Uuid, messages: &[ChatMessage]) {
        if messages.is_empty() {
            return;
        }
        let dir = self
            .sessions_dir
            .join(session_id.to_string())
            .join("compactions");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join(format!(
            "{}-raw.jsonl",
            Self::now_ts().timestamp_nanos_opt().unwrap_or_default()
        ));
        let lines: Vec<String> = messages
            .iter()
            .filter_map(|m| serde_json::to_string(m).ok())
            .collect();
        let _ = std::fs::write(path, lines.join("\n"));
    }
    pub fn handle(&mut self, action: SessionAction, session_id: Option<Uuid>) {
        let sid = match session_id.or(self.current_id) {
            Some(id) => id,
            None => return,
        };
        match action {
            SessionAction::SaveMessage {
                message,
                agent,
                model,
                token_usage,
            } => {
                self.append_chat_message(sid, message, &agent, &model, token_usage);
            }
            SessionAction::CompactHeadDelta(delta) => {
                if let Some(s) = self.sessions.iter_mut().find(|s| s.id == sid) {
                    let new_head = s.compact_head.saturating_add(delta);
                    s.compact_head = new_head;
                    s.updated_at = Utc::now();
                    self.save_index();
                }
            }
            SessionAction::UpdateTokenUsage(usage) => {
                self.update_token_usage(sid, usage);
            }
        }
    }

    pub fn get_messages_path(&self, session_id: Uuid) -> PathBuf {
        self.sessions_dir
            .join(session_id.to_string())
            .join("messages.jsonl")
    }

    pub(super) fn now_ts() -> DateTime<Utc> {
        let d = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        DateTime::from_timestamp(d.as_secs() as i64, d.subsec_nanos()).unwrap_or_default()
    }
}
