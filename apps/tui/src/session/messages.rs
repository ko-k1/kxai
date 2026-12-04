use std::io;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Utc};
use koteli_core::tool::{ChatMessage, ChatRole, ToolCall};
use koteli_shared::context::LlmCallTelemetry;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::persistence::{
    Replacement, TransactionTarget, append_synced, atomic_write, commit_transaction,
    truncate_synced,
};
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
    /// [`Self::append_chat_messages`] for one message.
    // WHY allowed unused: the TUI saves whole batches; tests and the session
    // benchmarks append one message at a time.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn append_chat_message(
        &mut self,
        session_id: Uuid,
        message: ChatMessage,
        agent: &str,
        model: &str,
        token_usage: u64,
    ) -> io::Result<()> {
        let (_, error) =
            self.append_chat_messages(session_id, [message], agent, model, token_usage);
        error.map_or(Ok(()), Err)
    }

    /// Appends `messages` in order and records them in the index, returning
    /// how many reached the log and the error that stopped the rest.
    ///
    /// WHY one synced append per message: a failure then leaves exactly the
    /// counted messages on disk, so a caller re-sends only the rest. The log
    /// is read once to count its lines (a crash mid-append leaves at most a
    /// torn final line, which `repair_torn_tail` handles), and the index is
    /// written once for the batch, not once per message.
    pub fn append_chat_messages(
        &mut self,
        session_id: Uuid,
        messages: impl IntoIterator<Item = ChatMessage>,
        agent: &str,
        model: &str,
        token_usage: u64,
    ) -> (usize, Option<io::Error>) {
        let mut messages = messages.into_iter().peekable();
        if messages.peek().is_none() {
            return (0, None);
        }
        let index = match self.session_index(session_id) {
            Ok(index) => index,
            Err(error) => return (0, Some(error)),
        };
        let existing_count = match self.repair_torn_tail(session_id) {
            Ok(existing) => existing
                .split(|byte| *byte == b'\n')
                .filter(|line| !line.trim_ascii().is_empty())
                .count(),
            Err(error) => return (0, Some(error)),
        };
        let path = self.get_messages_path(session_id);
        let untitled = self.sessions[index].title.is_empty();
        let mut title = None;
        let mut written = 0;
        let mut failure = None;
        for message in messages {
            let candidate = (untitled && title.is_none() && message.is_direct_user_request())
                .then(|| normalize_session_title(&message.content))
                .filter(|candidate| !candidate.is_empty());
            let stored = StoredMessage {
                timestamp: Self::now_ts(),
                message,
                agent: agent.to_string(),
                model: model.to_string(),
                token_usage,
            };
            let appended = Self::serialize_stored_message(&stored).and_then(|mut line| {
                line.push(b'\n');
                append_synced(&path, &line)
            });
            if let Err(error) = appended {
                failure = Some(error);
                break;
            }
            written += 1;
            title = title.or(candidate);
        }
        if written == 0 {
            return (0, failure);
        }

        let mut sessions = self.sessions.clone();
        let session = &mut sessions[index];
        session.message_count = existing_count + written;
        session.agent = agent.to_string();
        session.model = model.to_string();
        session.updated_at = Utc::now();
        if let Some(title) = title {
            session.title = title;
        }
        let previous = std::mem::replace(&mut self.sessions, sessions);
        // WHY: the message log is the source of truth and the lines are
        // already durable. Failing here would make the caller re-send them
        // and duplicate them; the in-memory index keeps the update, and the
        // next index write (or an append's recount) heals the file on disk.
        if let Err(error) = self.save_index_change(&previous) {
            tracing::warn!(%session_id, %error, "message appended but session index write failed");
        }
        (written, failure)
    }

    /// Read the session's log and make it end on a line boundary.
    ///
    /// An unterminated final line that parses (a hand-edited file) gets its
    /// newline. One that does not is a torn append: its bytes are copied to
    /// `messages.jsonl.torn-<id>` before the log is cut back, because raw
    /// session data is never destroyed without a backup.
    fn repair_torn_tail(&self, session_id: Uuid) -> io::Result<Vec<u8>> {
        let path = self.get_messages_path(session_id);
        let mut contents = match std::fs::read(&path) {
            Ok(contents) => contents,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        if contents.is_empty() || contents.ends_with(b"\n") {
            return Ok(contents);
        }
        let Some(tail_start) = Self::torn_tail_start(&contents) else {
            append_synced(&path, b"\n")?;
            contents.push(b'\n');
            return Ok(contents);
        };
        let tail = &contents[tail_start..];
        let backup = path.with_file_name(format!("messages.jsonl.torn-{}", Uuid::now_v7()));
        atomic_write(&backup, tail)?;
        truncate_synced(&path, tail_start as u64)?;
        tracing::warn!(
            path = %path.display(),
            backup = %backup.display(),
            bytes = tail.len(),
            "cut a torn final line from the session message log"
        );
        contents.truncate(tail_start);
        Ok(contents)
    }

    /// Where a torn final line starts: the log does not end in a newline and
    /// its last line is not a whole message. `None` for a clean log or an
    /// unterminated line that still parses.
    fn torn_tail_start(contents: &[u8]) -> Option<usize> {
        if contents.is_empty() || contents.ends_with(b"\n") {
            return None;
        }
        let tail_start = contents
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |index| index + 1);
        let tail_parses = std::str::from_utf8(&contents[tail_start..])
            .ok()
            .is_some_and(|line| line.trim().is_empty() || Self::parse_stored_message(line).is_ok());
        (!tail_parses).then_some(tail_start)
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
        let mut bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        // WHY: a crash mid-append leaves an unterminated final line, possibly
        // cut inside a UTF-8 sequence. Reading must not lose the whole session
        // over it; the next write backs it up and cuts it (`repair_torn_tail`).
        if let Some(tail_start) = Self::torn_tail_start(&bytes) {
            tracing::warn!(path = %path.display(), "skipping a torn final line in the session message log");
            bytes.truncate(tail_start);
        }
        let contents = String::from_utf8(bytes)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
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

    pub(super) fn parse_stored_message(line: &str) -> io::Result<StoredMessage> {
        Self::parse_stored_line(line).map(|(stored, _)| stored)
    }

    /// A stored-message line, and whether it is in the versioned format.
    fn parse_stored_line(line: &str) -> io::Result<(StoredMessage, bool)> {
        // WHY typed first: every line written since the versioned format is
        // one document, and parsing it straight into its type skips building
        // a `Value` per line. A line it refuses takes the old path unchanged,
        // so every shape parses as it always did.
        if let Ok(document) = serde_json::from_str::<StoredMessageDocument>(line) {
            return Self::current_version(document).map(|stored| (stored, true));
        }
        let value: serde_json::Value = serde_json::from_str(line).map_err(io::Error::other)?;
        if value.get("version").is_some() {
            let document = serde_json::from_value(value).map_err(io::Error::other)?;
            return Self::current_version(document).map(|stored| (stored, true));
        }

        if let Ok(stored) = serde_json::from_value::<StoredMessage>(value.clone()) {
            return Ok((stored, false));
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
        let stored = StoredMessage {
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
                images: Vec::new(),
                scope: None,
            },
            agent: legacy.agent.unwrap_or_default(),
            model: legacy.model.unwrap_or_default(),
            token_usage: legacy.token_usage.unwrap_or(0),
        };
        Ok((stored, false))
    }

    fn current_version(document: StoredMessageDocument) -> io::Result<StoredMessage> {
        if document.version != STORED_MESSAGE_FORMAT_VERSION {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "unsupported stored-message format version {}",
                    document.version
                ),
            ));
        }
        Ok(document.stored)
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
        let mut contents = self.repair_torn_tail(session_id)?;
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

    /// Messages in the session's whole log, compacted ones included.
    ///
    /// WHY a `Result`: the count anchors a compaction or `/undo`, so an
    /// unreadable log must stop it rather than anchor it at message 0.
    pub fn raw_message_count(&self, session_id: Uuid) -> io::Result<usize> {
        Ok(self.load_all_messages_result(session_id)?.len())
    }

    /// Drop the active history from `keep` on (`/undo`). As turn recovery
    /// does, the whole active slice is archived and the kept prefix is
    /// appended as the new one, so the message file stays append-only; the
    /// footers of the kept prefix move with it.
    #[allow(clippy::too_many_arguments)]
    pub fn persist_undo(
        &mut self,
        session_id: Uuid,
        messages: &[ChatMessage],
        keep: usize,
        agent: &str,
        model: &str,
        cumulative_token_usage: u64,
        telemetry: Option<LlmCallTelemetry>,
    ) -> io::Result<()> {
        if keep >= messages.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "nothing after the kept prefix to undo",
            ));
        }
        let prev_head = self
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .map(|session| session.compact_head)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "session not found"))?;
        let raw_message_count = self.raw_message_count(session_id)?;
        self.persist_compaction(CompactionWrite {
            session_id,
            raw_message_count,
            removed: messages,
            replacement: &messages[..keep],
            agent,
            model,
            cumulative_token_usage,
            telemetry,
            record: CompactionRecord {
                timestamp: Utc::now(),
                removed_messages: messages.len() - keep,
                before_tokens: 0,
                after_tokens: 0,
                method: "undo".into(),
            },
        })?;
        self.remap_footers_for_undo(session_id, prev_head, raw_message_count, keep)
    }

    /// Recovers a legacy orphaned turn from the log, read afresh.
    ///
    /// Test-only: opening a session scans the messages it already read
    /// ([`Self::recover_orphaned_turn_in`] from `open_log`).
    #[cfg(test)]
    pub fn recover_legacy_orphaned_turn(
        &mut self,
        session_id: Uuid,
    ) -> io::Result<Option<Vec<ChatMessage>>> {
        let stored = self.load_messages_result(session_id)?;
        self.recover_orphaned_turn_in(session_id, &stored)
    }

    /// [`Self::recover_legacy_orphaned_turn`] over `stored`, the session's
    /// messages after its compaction head as just read.
    pub(super) fn recover_orphaned_turn_in(
        &mut self,
        session_id: Uuid,
        stored: &[StoredMessage],
    ) -> io::Result<Option<Vec<ChatMessage>>> {
        let turn_start = stored
            .iter()
            .rposition(|stored| {
                stored.message.role == ChatRole::Assistant && stored.message.tool_calls.is_empty()
            })
            .map_or(0, |index| index + 1);
        let tail = &stored[turn_start..];
        if tail.is_empty()
            || tail
                .iter()
                .any(|stored| stored.message.role != ChatRole::User)
        {
            return Ok(None);
        }
        let Some(latest_start) = tail
            .iter()
            .rposition(|stored| stored.message.is_direct_user_request())
        else {
            return Ok(None);
        };
        // WHY cloned only here: the scan above runs on every open, and a
        // turn to recover is rare.
        let messages = stored
            .iter()
            .map(|stored| stored.message.clone())
            .collect::<Vec<_>>();
        let prepared = messages[turn_start + latest_start..].to_vec();
        let valid = messages[..turn_start].to_vec();
        let info = self
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .cloned()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "session not found"))?;
        let prev_head = info.compact_head;
        let raw_message_count = self.raw_message_count(session_id)?;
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
        let mut bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        // WHY: a crash mid-append leaves a torn final line, which loading
        // skips and the next write backs up; checking it here failed startup.
        let torn = Self::torn_tail_start(&bytes);
        if let Some(tail_start) = torn {
            bytes.truncate(tail_start);
        }
        let raw = String::from_utf8(bytes)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        let mut needs_migration = false;
        for (index, line) in raw.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let (_, versioned) = Self::parse_stored_line(line).map_err(|error| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "invalid message at {}:{}: {error}",
                        path.display(),
                        index + 1
                    ),
                )
            })?;
            needs_migration |= !versioned;
        }
        if !needs_migration {
            return Ok(());
        }
        // The rewrite below keeps whole messages only, so the torn bytes are
        // backed up first, as an append would.
        if torn.is_some() {
            self.repair_torn_tail(session_id)?;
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
