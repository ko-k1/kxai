use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Utc};
use kxai_core::tool::{ChatMessage, ChatRole, ToolCall};
use serde::Deserialize;
use uuid::Uuid;

use super::{CompactionRecord, SessionStore, StoredMessage};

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
    ) -> std::io::Result<()> {
        let title_candidate = if message.is_direct_user_request() {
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
        let index = self
            .sessions
            .iter()
            .position(|session| session.id == session_id)
            .ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::NotFound, "session not found")
            })?;
        let previous = self.sessions[index].clone();
        {
            let session = &mut self.sessions[index];
            session.message_count = session.message_count.saturating_add(1);
            session.agent = agent.to_string();
            session.model = model.to_string();
            session.updated_at = Utc::now();
            if session.title.is_empty()
                && let Some(title) = title_candidate
                && !title.trim().is_empty()
            {
                session.title = title;
            }
        }
        if let Err(error) = self.save_index_result() {
            self.sessions[index] = previous;
            return Err(error);
        }
        if let Err(error) = self.append_message(session_id, &msg) {
            self.sessions[index] = previous;
            let _ = self.save_index_result();
            return Err(error);
        }
        Ok(())
    }

    pub fn append_message(&self, session_id: Uuid, msg: &StoredMessage) -> std::io::Result<()> {
        let dir = self.sessions_dir.join(session_id.to_string());
        std::fs::create_dir_all(&dir)?;
        let path = dir.join("messages.jsonl");
        let line = serde_json::to_string(msg).map_err(std::io::Error::other)?;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)?;
        use std::io::Write;
        writeln!(&mut file, "{line}")?;
        file.flush()
    }

    pub fn load_messages(&self, session_id: Uuid) -> Vec<StoredMessage> {
        let compact_head = self
            .sessions
            .iter()
            .find(|s| s.id == session_id)
            .map(|s| s.compact_head)
            .unwrap_or(0);

        let contents = self.load_message_contents(session_id);
        contents
            .lines()
            .skip(compact_head)
            .filter_map(Self::parse_stored_message)
            .collect()
    }

    pub fn load_all_messages(&self, session_id: Uuid) -> Vec<StoredMessage> {
        let contents = self.load_message_contents(session_id);
        contents
            .lines()
            .filter_map(Self::parse_stored_message)
            .collect()
    }

    fn load_message_contents(&self, session_id: Uuid) -> String {
        let path = self.get_messages_path(session_id);
        std::fs::read_to_string(path).unwrap_or_default()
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
                reasoning: String::new(),
                reasoning_signature: None,
                provider_state: None,
                tool_call_id: legacy.tool_call_id,
                tool_calls: legacy.tool_calls,
                trust: Default::default(),
                source: None,
            },
            agent: legacy.agent.unwrap_or_default(),
            model: legacy.model.unwrap_or_default(),
            token_usage: legacy.token_usage.unwrap_or(0),
        })
    }

    pub fn raw_message_count(&self, session_id: Uuid) -> usize {
        self.load_message_contents(session_id).lines().count()
    }

    pub fn recover_legacy_orphaned_turn(
        &mut self,
        session_id: Uuid,
    ) -> std::io::Result<Option<Vec<ChatMessage>>> {
        let stored = self.load_messages(session_id);
        let messages = stored
            .iter()
            .map(|stored| stored.message.clone())
            .collect::<Vec<_>>();
        let turn_start = messages
            .iter()
            .rposition(|message| {
                message.role == ChatRole::Assistant && message.tool_calls.is_empty()
            })
            .map_or(0, |index| index + 1);
        let tail = &messages[turn_start..];
        if tail.is_empty() || tail.iter().any(|message| message.role != ChatRole::User) {
            return Ok(None);
        }
        let Some(latest_start) = tail.iter().rposition(ChatMessage::is_direct_user_request) else {
            return Ok(None);
        };
        let prepared = tail[latest_start..].to_vec();
        let valid = messages[..turn_start].to_vec();
        let info = self
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .cloned()
            .ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::NotFound, "session not found")
            })?;
        self.persist_compaction(
            session_id,
            self.raw_message_count(session_id),
            &messages,
            &valid,
            &info.agent,
            &info.model,
            info.token_usage,
            info.last_telemetry,
            CompactionRecord {
                timestamp: Utc::now(),
                removed_messages: tail.len(),
                before_tokens: 0,
                after_tokens: 0,
                method: "legacy_turn_recovery".into(),
            },
        )?;
        Ok(Some(prepared))
    }

    pub fn archive_compacted_messages(
        &self,
        session_id: Uuid,
        messages: &[ChatMessage],
    ) -> std::io::Result<PathBuf> {
        if messages.is_empty() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "cannot archive an empty compaction",
            ));
        }
        let dir = self
            .sessions_dir
            .join(session_id.to_string())
            .join("compactions");
        std::fs::create_dir_all(&dir)?;
        let path = dir.join(format!(
            "{}-raw.jsonl",
            Self::now_ts().timestamp_nanos_opt().unwrap_or_default()
        ));
        let lines: Vec<String> = messages
            .iter()
            .map(serde_json::to_string)
            .collect::<Result<_, _>>()
            .map_err(std::io::Error::other)?;
        let mut file = std::fs::File::create(&path)?;
        use std::io::Write;
        file.write_all(lines.join("\n").as_bytes())?;
        file.sync_all()?;
        Ok(path)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn persist_compaction(
        &mut self,
        session_id: Uuid,
        raw_message_count: usize,
        removed: &[ChatMessage],
        replacement: &[ChatMessage],
        agent: &str,
        model: &str,
        cumulative_usage: u64,
        telemetry: Option<kxai_shared::context::LlmCallTelemetry>,
        record: CompactionRecord,
    ) -> std::io::Result<()> {
        self.archive_compacted_messages(session_id, removed)?;

        let path = self.get_messages_path(session_id);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?;
        for message in replacement {
            let stored = StoredMessage {
                timestamp: Self::now_ts(),
                message: message.clone(),
                agent: agent.to_string(),
                model: model.to_string(),
                token_usage: cumulative_usage,
            };
            serde_json::to_writer(&mut file, &stored)?;
            use std::io::Write;
            file.write_all(b"\n")?;
        }
        use std::io::Write;
        file.flush()?;
        file.sync_all()?;

        let index = self
            .sessions
            .iter()
            .position(|session| session.id == session_id)
            .ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::NotFound, "session not found")
            })?;
        let previous = self.sessions[index].clone();
        {
            let session = &mut self.sessions[index];
            session.compact_head = raw_message_count;
            session.message_count = raw_message_count.saturating_add(replacement.len());
            session.token_usage = cumulative_usage;
            session.last_telemetry = telemetry;
            session.last_compaction = Some(record);
            session.updated_at = Utc::now();
        }
        if let Err(error) = self.save_index_result() {
            self.sessions[index] = previous;
            return Err(error);
        }
        Ok(())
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
