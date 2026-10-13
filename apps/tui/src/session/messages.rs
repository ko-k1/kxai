use std::io;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Utc};
use koteli_core::tool::{ChatMessage, ChatRole, ToolCall};
use koteli_shared::context::LlmCallTelemetry;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::persistence::{Replacement, TransactionTarget, atomic_write, commit_transaction};
use super::{
    CompactionRecord, CompactionWrite, SessionStore, StoredMessage, normalize_session_title,
};

const STORED_MESSAGE_FORMAT_VERSION: u32 = 1;
const COMPACTION_ARCHIVE_FORMAT_VERSION: u32 = 1;

#[derive(Debug, Serialize, Deserialize)]
struct StoredMessageDocument {
    version: u32,
    stored: StoredMessage,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct CompactionArchiveDocument {
    pub version: u32,
    pub session_id: Uuid,
    pub created_at: DateTime<Utc>,
    pub raw_message_count: usize,
    pub replacement_count: usize,
    pub agent: String,
    pub model: String,
    pub cumulative_token_usage: u64,
    pub telemetry: Option<LlmCallTelemetry>,
    pub compaction: CompactionRecord,
    pub messages: Vec<ChatMessage>,
}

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
    ) -> io::Result<()> {
        let title_candidate = if message.is_direct_user_request() {
            Some(normalize_session_title(&message.content))
        } else {
            None
        };
        let stored = StoredMessage {
            timestamp: Self::now_ts(),
            message,
            agent: agent.to_string(),
            model: model.to_string(),
            token_usage,
        };
        let index = self.session_index(session_id)?;
        let mut sessions = self.sessions.clone();
        let session = &mut sessions[index];
        session.message_count = session.message_count.saturating_add(1);
        session.agent = agent.to_string();
        session.model = model.to_string();
        session.updated_at = Utc::now();
        if session.title.is_empty()
            && let Some(title) = title_candidate
            && !title.is_empty()
        {
            session.title = title;
        }

        let messages = self.message_file_with_appended(session_id, &[stored])?;
        let sessions = self.reconciled_index(&self.sessions, &sessions);
        commit_transaction(
            &self.sessions_dir,
            vec![
                Replacement {
                    target: TransactionTarget::Messages { session_id },
                    contents: messages,
                },
                Replacement {
                    target: TransactionTarget::Index,
                    contents: Self::serialize_index(&sessions)?,
                },
            ],
        )?;
        self.sessions = sessions;
        Ok(())
    }

    pub fn load_messages(&self, session_id: Uuid) -> Vec<StoredMessage> {
        match self.load_messages_result(session_id) {
            Ok(messages) => messages,
            Err(error) => {
                tracing::warn!(%session_id, %error, "failed to load session messages");
                Vec::new()
            }
        }
    }

    pub fn load_messages_result(&self, session_id: Uuid) -> io::Result<Vec<StoredMessage>> {
        let compact_head = self
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .map(|session| session.compact_head)
            .unwrap_or(0);
        Ok(self
            .load_all_messages_result(session_id)?
            .into_iter()
            .skip(compact_head)
            .collect())
    }

    fn load_all_messages_result(&self, session_id: Uuid) -> io::Result<Vec<StoredMessage>> {
        let path = self.get_messages_path(session_id);
        let contents = match std::fs::read_to_string(&path) {
            Ok(contents) => contents,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        contents
            .lines()
            .enumerate()
            .filter(|(_, line)| !line.trim().is_empty())
            .map(|(index, line)| {
                Self::parse_stored_message(line).map_err(|error| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!(
                            "invalid message at {}:{}: {error}",
                            path.display(),
                            index + 1
                        ),
                    )
                })
            })
            .collect()
    }

    fn parse_stored_message(line: &str) -> io::Result<StoredMessage> {
        let value: serde_json::Value = serde_json::from_str(line).map_err(io::Error::other)?;
        if value.get("version").is_some() {
            let document: StoredMessageDocument =
                serde_json::from_value(value).map_err(io::Error::other)?;
            if document.version != STORED_MESSAGE_FORMAT_VERSION {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "unsupported stored-message format version {}",
                        document.version
                    ),
                ));
            }
            return Ok(document.stored);
        }

        if let Ok(stored) = serde_json::from_value::<StoredMessage>(value.clone()) {
            return Ok(stored);
        }

        let legacy: LegacyStoredMessage =
            serde_json::from_value(value).map_err(io::Error::other)?;
        let role = match legacy.role.to_ascii_lowercase().as_str() {
            "user" => ChatRole::User,
            "assistant" => ChatRole::Assistant,
            "tool" => ChatRole::Tool,
            other => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("unknown legacy chat role: {other}"),
                ));
            }
        };
        Ok(StoredMessage {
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

    fn serialize_stored_message(stored: &StoredMessage) -> io::Result<Vec<u8>> {
        serde_json::to_vec(&StoredMessageDocument {
            version: STORED_MESSAGE_FORMAT_VERSION,
            stored: stored.clone(),
        })
        .map_err(io::Error::other)
    }

    fn message_file_with_appended(
        &self,
        session_id: Uuid,
        messages: &[StoredMessage],
    ) -> io::Result<Vec<u8>> {
        let path = self.get_messages_path(session_id);
        let mut contents = match std::fs::read(&path) {
            Ok(contents) => contents,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error),
        };
        if !contents.is_empty() && !contents.ends_with(b"\n") {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "message log has an incomplete final line: {}",
                    path.display()
                ),
            ));
        }
        for (index, line) in String::from_utf8_lossy(&contents).lines().enumerate() {
            if !line.trim().is_empty() {
                Self::parse_stored_message(line).map_err(|error| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!(
                            "invalid existing message at {}:{}: {error}",
                            path.display(),
                            index + 1
                        ),
                    )
                })?;
            }
        }
        for stored in messages {
            contents.extend(Self::serialize_stored_message(stored)?);
            contents.push(b'\n');
        }
        Ok(contents)
    }

    pub fn raw_message_count(&self, session_id: Uuid) -> usize {
        match self.load_all_messages_result(session_id) {
            Ok(messages) => messages.len(),
            Err(error) => {
                tracing::warn!(%session_id, %error, "failed to count raw session messages");
                0
            }
        }
    }

    pub fn recover_legacy_orphaned_turn(
        &mut self,
        session_id: Uuid,
    ) -> io::Result<Option<Vec<ChatMessage>>> {
        let stored = self.load_messages_result(session_id)?;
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
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "session not found"))?;
        let prev_head = info.compact_head;
        let raw_message_count = self.raw_message_count(session_id);
        self.persist_compaction(CompactionWrite {
            session_id,
            raw_message_count,
            removed: &messages,
            replacement: &valid,
            agent: &info.agent,
            model: &info.model,
            cumulative_token_usage: info.token_usage,
            telemetry: info.last_telemetry,
            record: CompactionRecord {
                timestamp: Utc::now(),
                removed_messages: tail.len(),
                before_tokens: 0,
                after_tokens: 0,
                method: "legacy_turn_recovery".into(),
            },
        })?;
        // Keep interruption footers: the recovered prompt's turn footer was
        // anchored inside the archived region; move it to the end of the kept
        // slice instead of letting the advanced compact head drop it.
        // A remap failure must not fail the recovery itself.
        if let Err(error) = self.remap_footers_for_recovered_turn(
            session_id,
            prev_head,
            raw_message_count,
            valid.len(),
        ) {
            tracing::warn!(%session_id, %error, "failed to remap session footers after turn recovery");
        }
        Ok(Some(prepared))
    }

    pub fn persist_compaction(&mut self, write: CompactionWrite<'_>) -> io::Result<()> {
        let CompactionWrite {
            session_id,
            raw_message_count,
            removed,
            replacement,
            agent,
            model,
            cumulative_token_usage,
            telemetry,
            record,
        } = write;
        if removed.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "cannot archive an empty compaction",
            ));
        }
        let index = self.session_index(session_id)?;
        let stored_replacements = replacement
            .iter()
            .cloned()
            .map(|message| StoredMessage {
                timestamp: Self::now_ts(),
                message,
                agent: agent.to_string(),
                model: model.to_string(),
                token_usage: cumulative_token_usage,
            })
            .collect::<Vec<_>>();
        let messages = self.message_file_with_appended(session_id, &stored_replacements)?;

        let mut sessions = self.sessions.clone();
        let session = &mut sessions[index];
        session.compact_head = raw_message_count;
        session.message_count = raw_message_count.saturating_add(replacement.len());
        session.token_usage = cumulative_token_usage;
        session.last_telemetry = telemetry.clone();
        session.last_compaction = Some(record.clone());
        session.agent = agent.to_string();
        session.model = model.to_string();
        session.updated_at = Utc::now();

        let archive_file = format!("{}-raw.json", Uuid::now_v7());
        let archive = CompactionArchiveDocument {
            version: COMPACTION_ARCHIVE_FORMAT_VERSION,
            session_id,
            created_at: Utc::now(),
            raw_message_count,
            replacement_count: replacement.len(),
            agent: agent.to_string(),
            model: model.to_string(),
            cumulative_token_usage,
            telemetry,
            compaction: record,
            messages: removed.to_vec(),
        };
        let archive_contents = serde_json::to_vec_pretty(&archive).map_err(io::Error::other)?;
        let sessions = self.reconciled_index(&self.sessions, &sessions);

        commit_transaction(
            &self.sessions_dir,
            vec![
                Replacement {
                    target: TransactionTarget::CompactionArchive {
                        session_id,
                        file_name: archive_file,
                    },
                    contents: archive_contents,
                },
                Replacement {
                    target: TransactionTarget::Messages { session_id },
                    contents: messages,
                },
                Replacement {
                    target: TransactionTarget::Index,
                    contents: Self::serialize_index(&sessions)?,
                },
            ],
        )?;
        self.sessions = sessions;
        Ok(())
    }

    pub(super) fn get_messages_path(&self, session_id: Uuid) -> PathBuf {
        self.sessions_dir
            .join(session_id.to_string())
            .join("messages.jsonl")
    }

    pub(super) fn migrate_legacy_message_file(&self, session_id: Uuid) -> io::Result<()> {
        let path = self.get_messages_path(session_id);
        let raw = match std::fs::read_to_string(&path) {
            Ok(raw) => raw,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        let mut needs_migration = false;
        for (index, line) in raw.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let value: serde_json::Value = serde_json::from_str(line).map_err(|error| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "invalid message at {}:{}: {error}",
                        path.display(),
                        index + 1
                    ),
                )
            })?;
            needs_migration |= value.get("version").is_none();
            Self::parse_stored_message(line)?;
        }
        if !needs_migration {
            return Ok(());
        }

        let messages = self.load_all_messages_result(session_id)?;
        let mut contents = Vec::new();
        for message in messages {
            contents.extend(Self::serialize_stored_message(&message)?);
            contents.push(b'\n');
        }
        atomic_write(&path, &contents)
    }

    #[cfg(test)]
    pub(super) fn load_compaction_archive(
        path: &std::path::Path,
    ) -> io::Result<CompactionArchiveDocument> {
        let archive: CompactionArchiveDocument =
            serde_json::from_slice(&std::fs::read(path)?).map_err(io::Error::other)?;
        if archive.version != COMPACTION_ARCHIVE_FORMAT_VERSION {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "unsupported compaction archive format version {}",
                    archive.version
                ),
            ));
        }
        Ok(archive)
    }

    pub(super) fn session_index(&self, session_id: Uuid) -> io::Result<usize> {
        self.sessions
            .iter()
            .position(|session| session.id == session_id)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "session not found"))
    }

    fn now_ts() -> DateTime<Utc> {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| {
                DateTime::from_timestamp(duration.as_secs() as i64, duration.subsec_nanos())
                    .unwrap_or_default()
            })
            .unwrap_or_default()
    }
}
