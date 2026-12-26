//! The sessions a daemon keeps for its project (ADR-0015 Decision 1).
//!
//! One JSON record per session under
//! `~/.koteli/runtime/<project>/sessions/<id>.json`, rewritten whole after
//! each change through a temp file, sync, and rename. Before 2026-12 the
//! directory was `conversations/` and a record named its id
//! `conversation_id` (`schema_version` 1); the store moves the directory on
//! first use ([`migrate`]) and reads a v1 record as it is.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use koteli_protocol::{
    ChatFailedTurn, ChatMessage, ChatRole, ReasoningEffort, SessionListResult,
    SessionMessagesResult, SessionOutcome, SessionSummary, SessionUnreadable, UnattendedMode,
};
use koteli_shared::context::ContextManifest;
use serde::{Deserialize, Serialize};
use tracing::warn;

/// The record version this daemon writes and the newest it reads.
///
/// 2: the id is `session_id`. 1 (before 2026-12): `conversation_id`, read as
/// it is and written as 2 on the next change.
pub(crate) const SESSION_SCHEMA_VERSION: u32 = 2;

/// The sessions directory's name before 2026-12, beside the one the store
/// is given; [`migrate`] moves it.
const LEGACY_DIR: &str = "conversations";

/// Where [`migrate`] copies [`LEGACY_DIR`] before moving it, once.
const LEGACY_BACKUP_DIR: &str = "conversations.v1-backup";

/// The longest title derived from a first message.
const DERIVED_TITLE_CHARS: usize = 80;

/// The longest conversation id accepted; it names a file.
const MAX_ID_LEN: usize = 128;

/// One stored conversation.
///
/// WHY whole: one turn's end is the only regular writer and a conversation
/// is read whole to resume it (ADR-0015 Decision 1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct SessionRecord {
    pub schema_version: u32,
    /// WHY the alias: a v1 record names it `conversation_id`.
    #[serde(alias = "conversation_id")]
    pub session_id: String,
    /// Bumped by every write, so a send built from one read cannot start on
    /// a conversation another turn changed since.
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_profile: Option<String>,
    /// The conversation's model as `provider/model` (I-082 S9). WHY no
    /// schema bump: an optional field an older daemon skips.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<ReasoningEffort>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unattended: Option<UnattendedMode>,
    /// The conversation, tool calls and results included. While a turn runs,
    /// the conversation before it: the turn's own messages wait in
    /// `failed_turn` until it ends.
    #[serde(default)]
    pub messages: Vec<ChatMessage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_manifest: Option<ContextManifest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_outcome: Option<SessionOutcome>,
    /// The turn a retry replays: a failed one, or the running one, so a
    /// cancel or a daemon stop leaves it replayable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed_turn: Option<ChatFailedTurn>,
    /// Where each recent turn began in `messages`, oldest first, so
    /// `chat_agent.undo` can take a turn out of the conversation. Absent in
    /// records written before I-045 S4a: their turns are undone in the
    /// client only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub turns: Vec<TurnMark>,
    /// "Allow for this session" was answered to a destructive tool's
    /// confirmation: the session's turns run destructive tools unasked.
    ///
    /// WHY no schema bump: absent reads as asked, and a daemon that predates
    /// the field drops it on its next write, so a downgrade fails closed —
    /// the user is asked again — rather than refusing to open the session.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub destructive_allowed: bool,
    /// The session this one was copied from by `session.fork` (I-094,
    /// ADR-0022 Decision 3).
    ///
    /// WHY no schema bump: an older daemon reads the record and drops the
    /// field on its next write, losing only the link.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forked_from: Option<ForkedFrom>,
    /// The version (content hash) of each file the conversation last read or
    /// wrote with its file tools, by path under the project root, so a later
    /// turn does not replace one that changed since (I-103 S12c).
    ///
    /// WHY no schema bump: absent reads as nothing seen, which checks no
    /// write, as before the field; an older daemon drops it on its next
    /// write, losing only that check.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub seen_files: BTreeMap<String, String>,
}

/// Where a fork came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ForkedFrom {
    /// The session copied.
    pub session_id: String,
    /// How many of its messages were copied: its stored conversation then,
    /// which while a turn ran was the conversation before that turn.
    pub messages: u64,
}

/// Where one turn began in a conversation's messages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct TurnMark {
    /// The turn's session id, which `chat_agent.undo` names it by.
    pub turn_id: String,
    pub start: u64,
}

/// How many turn starts a record keeps: the undo records the daemon keeps
/// per conversation, so an older turn could not be undone anyway.
const KEPT_TURN_MARKS: usize = 20;

impl SessionRecord {
    pub(super) fn new(conversation_id: String) -> Self {
        let now = now();
        Self {
            schema_version: SESSION_SCHEMA_VERSION,
            session_id: conversation_id,
            revision: 0,
            title: None,
            created_at: now.clone(),
            updated_at: now,
            profile: None,
            model_profile: None,
            model: None,
            reasoning_effort: None,
            unattended: None,
            messages: Vec::new(),
            previous_manifest: None,
            last_outcome: None,
            failed_turn: None,
            turns: Vec::new(),
            destructive_allowed: false,
            forked_from: None,
            seen_files: BTreeMap::new(),
        }
    }

    /// Whether `conversation.send` with `retry` can replay the stored turn.
    pub fn retry_available(&self) -> bool {
        matches!(
            self.last_outcome,
            Some(SessionOutcome::Failed | SessionOutcome::Cancelled | SessionOutcome::Interrupted)
        ) && self
            .failed_turn
            .as_ref()
            .is_some_and(|turn| turn.retry_allowed)
    }

    pub fn summary(&self, size_bytes: u64) -> SessionSummary {
        SessionSummary {
            session_id: self.session_id.clone(),
            title: self.title.clone(),
            created_at: self.created_at.clone(),
            updated_at: self.updated_at.clone(),
            message_count: len_u64(self.messages.len()),
            last_outcome: self.last_outcome,
            retry_available: self.retry_available(),
            unattended: self.unattended,
            awaiting: None,
            size_bytes,
            destructive_allowed: self.destructive_allowed,
        }
    }
}

/// Why a conversation operation failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SessionError {
    #[error("no session {0:?} is stored")]
    NotFound(String),
    #[error(
        "session id {0:?} is not usable: use 1 to 128 letters, digits, '.', '_', or '-', \
         not starting with '.'"
    )]
    InvalidId(String),
    #[error(
        "session {id:?} was written with schema_version {found}; this daemon reads up to \
         {SESSION_SCHEMA_VERSION}: upgrade koteli to open it"
    )]
    UnsupportedVersion { id: String, found: u64 },
    #[error("session {id:?} is damaged: {reason}")]
    Damaged { id: String, reason: String },
    #[error("session {id:?} has no turn to retry")]
    NoRetry { id: String },
    #[error("session {id:?} changed since it was read; read it again and resend")]
    Changed { id: String },
    #[error("a turn is running in session {id:?}; wait for it or interrupt it")]
    TurnInProgress { id: String },
    #[error("the session store's task failed: {0}")]
    Task(String),
    #[error("could not {operation} {path}: {reason}")]
    Io {
        operation: &'static str,
        path: PathBuf,
        reason: String,
    },
}

/// How a turn begins on a conversation.
pub(crate) struct TurnStart {
    pub conversation_id: String,
    /// Replace the stored conversation with this one (`chat_agent.start`
    /// with `history`, the import of ADR-0015 Decision 2, or a send whose
    /// history gained an unfinished turn's request); `None` keeps it.
    pub import: Option<Vec<ChatMessage>>,
    /// The revision the caller read; `None` for an import.
    pub expected_revision: Option<u64>,
    /// What a retry would replay if the turn never finishes.
    pub pending: ChatFailedTurn,
    pub profile: Option<String>,
    pub model_profile: Option<String>,
    pub model: Option<String>,
    pub reasoning_effort: Option<ReasoningEffort>,
    pub unattended: Option<UnattendedMode>,
    /// The turn's session id; `None` records no start for it.
    pub turn_id: Option<String>,
}

/// How a turn ended, as its record keeps it.
pub(crate) struct TurnEnd {
    pub messages: Vec<ChatMessage>,
    pub failed_turn: Option<ChatFailedTurn>,
    pub outcome: SessionOutcome,
    pub previous_manifest: Option<ContextManifest>,
    /// As [`SessionRecord::seen_files`].
    pub seen_files: BTreeMap<String, String>,
}

/// The project's conversations on disk.
///
/// Every operation runs under one lock: writes are rare (a turn's start and
/// end, a rename), and serializing them keeps a rename from racing a turn's
/// end into a lost update. The methods block on file I/O; async callers run
/// them on the blocking pool.
#[derive(Clone, Debug)]
pub(crate) struct SessionStore {
    directory: PathBuf,
    /// The directory in use, once [`migrate`] ran and the records a
    /// previous daemon left `running` were settled: `directory`, or the
    /// pre-2026-12 one when moving it failed this run.
    active: Arc<Mutex<Option<PathBuf>>>,
    /// Notices that arrived while their conversation's turn ran, appended
    /// when it ends. WHY not written at once: a turn's end replaces the
    /// record's messages with its own, which would drop them.
    queued: Arc<Mutex<HashMap<String, Vec<ChatMessage>>>>,
}

pub(crate) use koteli_protocol::TASK_NOTICE_SOURCE;

/// A notice about a task, as a conversation stores it.
///
/// WHY a user message of untrusted data: it is not the user's instruction,
/// so the next turn's model reads it as data, and every daemon that reads
/// conversation records already reads this shape (no new message kind).
pub(crate) fn task_notice(text: impl Into<String>) -> ChatMessage {
    let mut notice = ChatMessage::user_instruction(text, TASK_NOTICE_SOURCE);
    notice.trust = koteli_shared::context::ContextTrust::UntrustedData;
    notice
}

/// Where [`SessionStore::append_notice`] put a notice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NoticePlaced {
    /// Written to the record now.
    Appended,
    /// Held until the running turn ends.
    Queued,
}

impl SessionStore {
    pub fn new(directory: PathBuf) -> Self {
        Self {
            directory,
            active: Arc::new(Mutex::new(None)),
            queued: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Add `notice` to conversation `id`: at once when no turn runs in it,
    /// otherwise after that turn ends, so the turn neither sees it as its
    /// own input nor drops it.
    pub fn append_notice(
        &self,
        id: &str,
        notice: ChatMessage,
    ) -> Result<NoticePlaced, SessionError> {
        self.locked(|directory| {
            let (mut record, _) = read(directory, id)?;
            if record.last_outcome == Some(SessionOutcome::Running) {
                self.queue().entry(id.to_owned()).or_default().push(notice);
                return Ok(NoticePlaced::Queued);
            }
            record.messages.push(notice);
            write(directory, &mut record)?;
            Ok(NoticePlaced::Appended)
        })
    }

    fn queue(&self) -> std::sync::MutexGuard<'_, HashMap<String, Vec<ChatMessage>>> {
        self.queued
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The notices held for `id`'s running turn, taken.
    fn take_queued(&self, id: &str) -> Vec<ChatMessage> {
        self.queue().remove(id).unwrap_or_default()
    }

    /// Run `operation` under the store's lock, after settling what an
    /// earlier daemon left running.
    ///
    /// WHY on first use rather than at start: the store needs no wiring of
    /// its own into daemon startup, and no record is read or written before
    /// the recovery runs, because both happen under this lock.
    fn locked<T>(
        &self,
        operation: impl FnOnce(&Path) -> Result<T, SessionError>,
    ) -> Result<T, SessionError> {
        let mut active = self
            .active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let directory = active.get_or_insert_with(|| {
            let directory = migrate(&self.directory);
            recover(&directory);
            directory
        });
        operation(directory)
    }

    pub fn create(
        &self,
        title: Option<String>,
        unattended: Option<UnattendedMode>,
    ) -> Result<SessionRecord, SessionError> {
        self.locked(|directory| {
            let mut record = SessionRecord::new(uuid::Uuid::now_v7().to_string());
            record.title = title.filter(|title| !title.trim().is_empty());
            record.unattended = unattended;
            write(directory, &mut record)?;
            Ok(record)
        })
    }

    /// Copy session `id` into a new one (`session.fork`, ADR-0022 Decision
    /// 3): its conversation as stored, which while a turn runs is the
    /// conversation before that turn, the context it was built on, the file
    /// versions it saw, and its model, profile, and reasoning effort. Not
    /// its "allow for this session", unattended mode, undo marks, outcome,
    /// or pending turn: the copy asks again before a destructive tool,
    /// undoes only its own turns, and starts with none. `title` absent or blank: the source's title,
    /// marked as a fork.
    ///
    /// WHY under the store's lock: a turn of the source that ends at the
    /// same moment is copied whole or not at all.
    pub fn fork(&self, id: &str, title: Option<String>) -> Result<SessionRecord, SessionError> {
        self.locked(|directory| {
            let (source, _) = read(directory, id)?;
            let mut record = SessionRecord::new(uuid::Uuid::now_v7().to_string());
            record.title = Some(
                title
                    .filter(|title| !title.trim().is_empty())
                    .unwrap_or_else(|| fork_title(&source)),
            );
            record.profile = source.profile;
            record.model_profile = source.model_profile;
            record.model = source.model;
            record.reasoning_effort = source.reasoning_effort;
            record.previous_manifest = source.previous_manifest;
            record.seen_files = source.seen_files;
            record.forked_from = Some(ForkedFrom {
                session_id: source.session_id,
                messages: len_u64(source.messages.len()),
            });
            record.messages = source.messages;
            write(directory, &mut record)?;
            Ok(record)
        })
    }

    pub fn list(&self) -> Result<SessionListResult, SessionError> {
        self.locked(|directory| {
            let mut listed = SessionListResult::default();
            for (id, read) in read_all(directory) {
                match read {
                    Ok((record, size)) => listed.sessions.push(record.summary(size)),
                    Err(error) => listed.unreadable.push(SessionUnreadable {
                        session_id: id,
                        reason: error.to_string(),
                    }),
                }
            }
            listed
                .sessions
                .sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
            Ok(listed)
        })
    }

    /// The whole record and its size on disk.
    pub fn load(&self, id: &str) -> Result<(SessionRecord, u64), SessionError> {
        self.locked(|directory| read(directory, id))
    }

    /// One page of a conversation.
    pub fn page(
        &self,
        id: &str,
        offset: u64,
        limit: Option<u64>,
    ) -> Result<SessionMessagesResult, SessionError> {
        let (record, size) = self.load(id)?;
        let limit = limit
            .unwrap_or(koteli_protocol::CONVERSATION_PAGE_MAX)
            .min(koteli_protocol::CONVERSATION_PAGE_MAX);
        let start = usize::try_from(offset)
            .unwrap_or(usize::MAX)
            .min(record.messages.len());
        let end = start
            .saturating_add(usize::try_from(limit).unwrap_or(usize::MAX))
            .min(record.messages.len());
        Ok(SessionMessagesResult {
            summary: record.summary(size),
            messages: record.messages[start..end].to_vec(),
            offset: len_u64(start),
            failed_turn: record.failed_turn.clone(),
            turns: record
                .turns
                .into_iter()
                .map(|mark| koteli_protocol::SessionTurn {
                    run_id: mark.turn_id,
                    start: mark.start,
                })
                .collect(),
        })
    }

    pub fn rename(&self, id: &str, title: String) -> Result<SessionRecord, SessionError> {
        self.locked(|directory| {
            let (mut record, _) = read(directory, id)?;
            record.title = Some(title).filter(|title| !title.trim().is_empty());
            write(directory, &mut record)?;
            Ok(record)
        })
    }

    /// Set whether the session's turns run destructive tools unasked.
    pub fn set_destructive_allowed(
        &self,
        id: &str,
        allowed: bool,
    ) -> Result<SessionRecord, SessionError> {
        self.locked(|directory| {
            let (mut record, _) = read(directory, id)?;
            if record.destructive_allowed != allowed {
                record.destructive_allowed = allowed;
                write(directory, &mut record)?;
            }
            Ok(record)
        })
    }

    /// Remove a conversation; `false` when none was stored.
    pub fn delete(&self, id: &str) -> Result<bool, SessionError> {
        self.locked(|directory| {
            let path = record_path(directory, id)?;
            match std::fs::remove_file(&path) {
                Ok(()) => Ok(true),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
                Err(error) => Err(io_error("delete", &path, &error)),
            }
        })
    }

    /// Record that a turn starts: the history it runs on, and its own
    /// messages as the replay a cancel or a daemon stop would leave.
    pub fn begin_turn(&self, start: TurnStart) -> Result<SessionRecord, SessionError> {
        self.locked(|directory| {
            let mut record = match read(directory, &start.conversation_id) {
                Ok((record, _)) => record,
                // WHY create: an import names a conversation a client held
                // until now, which the daemon has never seen.
                Err(SessionError::NotFound(_))
                    if start.import.is_some() && start.expected_revision.is_none() =>
                {
                    SessionRecord::new(start.conversation_id.clone())
                }
                Err(error) => return Err(error),
            };
            if let Some(expected) = start.expected_revision
                && expected != record.revision
            {
                return Err(SessionError::Changed {
                    id: start.conversation_id.clone(),
                });
            }
            if let Some(history) = start.import {
                record.messages = history;
            }
            if record.title.is_none() {
                record.title = derive_title(&record.messages, &start.pending.prepared);
            }
            record.profile = start.profile.or(record.profile);
            // WHY replaced together: a turn that names a model or a model
            // profile is the conversation's one choice of who answers.
            if start.model.is_some() || start.model_profile.is_some() {
                record.model = start.model;
                record.model_profile = start.model_profile;
            }
            record.reasoning_effort = start.reasoning_effort.or(record.reasoning_effort);
            record.unattended = start.unattended.or(record.unattended);
            record.last_outcome = Some(SessionOutcome::Running);
            record.failed_turn = Some(start.pending);
            if let Some(turn_id) = start.turn_id {
                record.turns.push(TurnMark {
                    turn_id,
                    start: len_u64(record.messages.len()),
                });
                let excess = record.turns.len().saturating_sub(KEPT_TURN_MARKS);
                record.turns.drain(..excess);
            }
            write(directory, &mut record)?;
            Ok(record)
        })
    }

    /// Replace the first `split` messages with `summary`, if the record is
    /// still at `revision`.
    ///
    /// WHY the revision: the summary was made outside the lock, from the
    /// record as read then; a turn that started since must not lose its
    /// messages to a summary that never saw them.
    pub fn compact(
        &self,
        id: &str,
        revision: u64,
        split: usize,
        summary: ChatMessage,
    ) -> Result<SessionRecord, SessionError> {
        self.locked(|directory| {
            let (mut record, _) = read(directory, id)?;
            if record.revision != revision || split > record.messages.len() {
                return Err(SessionError::Changed { id: id.to_owned() });
            }
            let removed = len_u64(split);
            // INVARIANT: every offset into `messages` moves with them; one
            // message (the summary) now stands where `split` were.
            let moved = |offset: u64| (offset >= removed).then(|| offset - removed + 1);
            record.messages.splice(..split, [summary]);
            record.turns = std::mem::take(&mut record.turns)
                .into_iter()
                .filter_map(|mark| {
                    moved(mark.start).map(|start| TurnMark {
                        turn_id: mark.turn_id,
                        start,
                    })
                })
                .collect();
            record.failed_turn = record.failed_turn.take().and_then(|mut turn| {
                turn.turn_start = moved(turn.turn_start)?;
                turn.checkpoint_len = moved(turn.checkpoint_len)?;
                Some(turn)
            });
            write(directory, &mut record)?;
            Ok(record)
        })
    }

    /// Take the turn `turn_id` and every later one out of the conversation,
    /// after `chat_agent.undo` took back its files. Returns the length the
    /// conversation was cut to, or `None` when the record does not know
    /// where that turn began.
    ///
    /// WHY `seen_files` stays: a file the undo changed back no longer holds
    /// the version last written, so replacing it whole asks for a fresh read,
    /// which is what a conversation cut back to before the turn needs.
    pub fn undo_turn(&self, id: &str, turn_id: &str) -> Result<Option<u64>, SessionError> {
        self.locked(|directory| {
            let (mut record, _) = read(directory, id)?;
            let Some(position) = record.turns.iter().position(|mark| mark.turn_id == turn_id)
            else {
                return Ok(None);
            };
            let start = record.turns[position].start;
            let Ok(cut) = usize::try_from(start) else {
                return Ok(None);
            };
            if cut > record.messages.len() {
                return Ok(None);
            }
            record.messages.truncate(cut);
            record.turns.truncate(position);
            // A replay of the undone turn, or of a later one, would run it
            // again on a conversation that no longer holds it.
            if record
                .failed_turn
                .as_ref()
                .is_some_and(|turn| turn.turn_start >= start)
            {
                record.failed_turn = None;
            }
            write(directory, &mut record)?;
            Ok(Some(start))
        })
    }

    /// A running turn may have had side effects (it called a tool), so a
    /// cancel or a daemon stop must not offer to replay it.
    pub fn mark_retry_uncertain(&self, id: &str) -> Result<(), SessionError> {
        self.locked(|directory| {
            let (mut record, _) = read(directory, id)?;
            match &mut record.failed_turn {
                Some(turn) if turn.retry_allowed => turn.retry_allowed = false,
                _ => return Ok(()),
            }
            write(directory, &mut record)
        })
    }

    /// Add `messages`, which joined the running turn, to its replay.
    pub fn join_running_turn(
        &self,
        id: &str,
        messages: Vec<ChatMessage>,
    ) -> Result<(), SessionError> {
        self.locked(|directory| {
            let (mut record, _) = read(directory, id)?;
            let Some(turn) = &mut record.failed_turn else {
                return Ok(());
            };
            turn.prepared.extend(messages);
            write(directory, &mut record)
        })
    }

    /// Store how a turn ended.
    pub fn finish_turn(&self, id: &str, end: TurnEnd) -> Result<(), SessionError> {
        self.locked(|directory| {
            let mut record = match read(directory, id) {
                Ok((record, _)) => record,
                // Deleted while the turn ran is refused, but a record removed
                // by hand still gets the turn's result rather than losing it.
                Err(SessionError::NotFound(_)) => SessionRecord::new(id.to_owned()),
                Err(error) => return Err(error),
            };
            record.messages = end.messages;
            record.messages.extend(self.take_queued(id));
            record.failed_turn = end.failed_turn;
            record.last_outcome = Some(end.outcome);
            if end.previous_manifest.is_some() {
                record.previous_manifest = end.previous_manifest;
            }
            record.seen_files = end.seen_files;
            write(directory, &mut record)
        })
    }

    /// Settle a turn that never reached its end (an interrupt) as
    /// `outcome`, keeping its replay; a turn that already ended is left.
    pub fn settle_running(&self, id: &str, outcome: SessionOutcome) -> Result<(), SessionError> {
        self.locked(|directory| {
            let (mut record, _) = match read(directory, id) {
                Ok(read) => read,
                Err(SessionError::NotFound(_)) => return Ok(()),
                Err(error) => return Err(error),
            };
            if record.last_outcome != Some(SessionOutcome::Running) {
                return Ok(());
            }
            record.last_outcome = Some(outcome);
            record.messages.extend(self.take_queued(id));
            write(directory, &mut record)
        })
    }
}

/// Where one running turn stores its progress and its end.
///
/// WHY failures only logged: the turn and its stream are the client's
/// result; a record that could not be written must not fail a turn that
/// ran. The log names the conversation, and the next write retries whole.
#[derive(Clone, Debug)]
pub(crate) struct TurnRecorder {
    pub store: SessionStore,
    pub session_id: String,
}

impl TurnRecorder {
    pub async fn mark_retry_uncertain(&self) {
        let recorder = self.clone();
        let written = tokio::task::spawn_blocking(move || {
            recorder.store.mark_retry_uncertain(&recorder.session_id)
        })
        .await;
        self.log("mark the turn unsafe to replay", written);
    }

    pub async fn join_running_turn(&self, messages: Vec<ChatMessage>) {
        let recorder = self.clone();
        let written = tokio::task::spawn_blocking(move || {
            recorder
                .store
                .join_running_turn(&recorder.session_id, messages)
        })
        .await;
        self.log("keep a joined message with the turn's replay", written);
    }

    /// Keep "allow for this session" with the session, so its later turns
    /// run destructive tools unasked.
    pub async fn allow_destructive(&self) {
        let recorder = self.clone();
        let written = tokio::task::spawn_blocking(move || {
            recorder
                .store
                .set_destructive_allowed(&recorder.session_id, true)
                .map(|_| ())
        })
        .await;
        self.log("keep the session's allow", written);
    }

    pub async fn finish(&self, end: TurnEnd) {
        let recorder = self.clone();
        let written = tokio::task::spawn_blocking(move || {
            recorder.store.finish_turn(&recorder.session_id, end)
        })
        .await;
        self.log("store the turn's end", written);
    }

    fn log(&self, what: &str, written: Result<Result<(), SessionError>, tokio::task::JoinError>) {
        match written {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                warn!(session = %self.session_id, %error, "could not {what}");
            }
            Err(error) => {
                warn!(session = %self.session_id, %error, "could not {what}");
            }
        }
    }
}

/// Settle every record a stopped daemon left `running` in `directory` as
/// `interrupted`.
///
/// WHY at the store's first use: this process has run no turn yet, so any
/// `running` record belongs to a daemon that stopped mid-turn (a crash or a
/// shutdown that aborted it). Its `failed_turn` already holds the replay.
fn recover(directory: &Path) {
    for (id, read) in read_all(directory) {
        let Ok((mut record, _)) = read else { continue };
        if record.last_outcome != Some(SessionOutcome::Running) {
            continue;
        }
        record.last_outcome = Some(SessionOutcome::Interrupted);
        if let Err(error) = write(directory, &mut record) {
            warn!(session = %id, %error, "could not mark an interrupted turn");
        }
    }
}

/// The directory the store uses this run: `directory`, after moving the
/// pre-2026-12 `conversations/` beside it there; that old directory itself
/// when the move failed.
///
/// WHY a copy first, kept: the move changes where a user's sessions live, and
/// an older daemon no longer finds them there; `conversations.v1-backup/` is
/// what a downgrade restores from. Made once: a later start finds it.
///
/// INVARIANT: never loses a session. A failure before the rename leaves
/// `conversations/` where it was, and the store uses it until the next start
/// tries again; the rename itself is one step on one filesystem.
fn migrate(directory: &Path) -> PathBuf {
    let Some(parent) = directory.parent() else {
        return directory.to_path_buf();
    };
    let legacy = parent.join(LEGACY_DIR);
    if !legacy.is_dir() {
        return directory.to_path_buf();
    }
    if directory.exists() {
        warn!(
            sessions = %directory.display(),
            legacy = %legacy.display(),
            "both the sessions directory and its pre-2026-12 name exist; using sessions/ and \
             leaving conversations/ as it is"
        );
        return directory.to_path_buf();
    }
    let backup = parent.join(LEGACY_BACKUP_DIR);
    match back_up(&legacy, &backup).and_then(|()| std::fs::rename(&legacy, directory)) {
        Ok(()) => {
            tracing::info!(
                sessions = %directory.display(),
                backup = %backup.display(),
                "moved the sessions from conversations/ (their pre-2026-12 directory)"
            );
            directory.to_path_buf()
        }
        Err(error) => {
            warn!(
                legacy = %legacy.display(),
                %error,
                "could not move the sessions from conversations/; using them there until the \
                 next start"
            );
            legacy
        }
    }
}

/// Copy the record files of `from` to `to`, unless `to` exists already.
///
/// WHY through a staging directory: a copy cut short must not pass for the
/// backup at the next start.
fn back_up(from: &Path, to: &Path) -> std::io::Result<()> {
    if to.exists() {
        return Ok(());
    }
    let staging = to.with_extension("v1-backup-partial");
    if staging.exists() {
        std::fs::remove_dir_all(&staging)?;
    }
    koteli_infrastructure::execution_store::create_private_dir(&staging)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            std::fs::copy(entry.path(), staging.join(entry.file_name()))?;
        }
    }
    std::fs::rename(&staging, to)
}

/// Whether `id` can name a record file.
///
/// WHY strict: the id arrives from a client and becomes a file name; a
/// separator or a leading dot would escape the directory or hide the file.
pub(crate) fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_LEN
        && !id.starts_with('.')
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

fn record_path(directory: &Path, id: &str) -> Result<PathBuf, SessionError> {
    if !valid_id(id) {
        return Err(SessionError::InvalidId(id.to_owned()));
    }
    Ok(directory.join(format!("{id}.json")))
}

fn read(directory: &Path, id: &str) -> ReadRecord {
    let path = record_path(directory, id)?;
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(SessionError::NotFound(id.to_owned()));
        }
        Err(error) => return Err(io_error("read", &path, &error)),
    };
    let record = decode(id, &bytes)?;
    Ok((record, len_u64(bytes.len())))
}

/// Decode a record, refusing a version this daemon does not know.
///
/// WHY the version first: a newer daemon's record may decode by accident
/// with fields missing, and rewriting it would drop what this one cannot see.
pub(crate) fn decode(id: &str, bytes: &[u8]) -> Result<SessionRecord, SessionError> {
    let damaged = |reason: String| SessionError::Damaged {
        id: id.to_owned(),
        reason,
    };
    let value: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|error| damaged(error.to_string()))?;
    let found = value
        .get("schema_version")
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| damaged("it has no schema_version".into()))?;
    if found > u64::from(SESSION_SCHEMA_VERSION) || found == 0 {
        return Err(SessionError::UnsupportedVersion {
            id: id.to_owned(),
            found,
        });
    }
    let record: SessionRecord =
        serde_json::from_value(value).map_err(|error| damaged(error.to_string()))?;
    if record.session_id != id {
        return Err(damaged(format!("it names session {:?}", record.session_id)));
    }
    Ok(record)
}

fn write(directory: &Path, record: &mut SessionRecord) -> Result<(), SessionError> {
    let path = record_path(directory, &record.session_id)?;
    record.schema_version = SESSION_SCHEMA_VERSION;
    record.revision = record.revision.saturating_add(1);
    record.updated_at = now();
    // WHY private: a conversation holds project content and tool output.
    koteli_infrastructure::execution_store::create_private_dir(directory)
        .map_err(|error| io_error("create", directory, &error))?;
    let bytes = serde_json::to_vec_pretty(record).map_err(|error| SessionError::Damaged {
        id: record.session_id.clone(),
        reason: error.to_string(),
    })?;
    crate::atomic_file::write(&path, &bytes).map_err(|error| io_error("write", &path, &error))
}

/// A record read from disk, with its size, or why it could not be read.
type ReadRecord = Result<(SessionRecord, u64), SessionError>;

/// Every record file in `directory`, read; an absent directory has none.
fn read_all(directory: &Path) -> Vec<(String, ReadRecord)> {
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) => {
            if error.kind() != std::io::ErrorKind::NotFound {
                warn!(directory = %directory.display(), %error, "could not list conversations");
            }
            return Vec::new();
        }
    };
    let mut ids: Vec<String> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            // WHY only `.json`: a write in flight leaves a `.tmp-<pid>` file.
            let id = name.strip_suffix(".json")?;
            valid_id(id).then(|| id.to_owned())
        })
        .collect();
    ids.sort();
    ids.into_iter()
        .map(|id| {
            let read = read(directory, &id);
            (id, read)
        })
        .collect()
}

/// A fork's title when its client gave none: the source's, or what the
/// source's would be derived as, marked as a fork.
fn fork_title(source: &SessionRecord) -> String {
    let base = source
        .title
        .clone()
        .or_else(|| derive_title(&source.messages, &[]))
        .unwrap_or_else(|| "Session".to_owned());
    format!("{base} (fork)")
}

fn derive_title(history: &[ChatMessage], turn: &[ChatMessage]) -> Option<String> {
    let first = history
        .iter()
        .chain(turn)
        .find(|message| message.role == ChatRole::User && !message.content.trim().is_empty())?;
    let line = first
        .content
        .trim()
        .lines()
        .next()
        .unwrap_or_default()
        .trim();
    let mut title: String = line.chars().take(DERIVED_TITLE_CHARS).collect();
    if line.chars().count() > DERIVED_TITLE_CHARS {
        title.push('…');
    }
    Some(title)
}

fn io_error(operation: &'static str, path: &Path, error: &std::io::Error) -> SessionError {
    SessionError::Io {
        operation,
        path: path.to_path_buf(),
        reason: error.to_string(),
    }
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true)
}

fn len_u64(len: usize) -> u64 {
    u64::try_from(len).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A runtime directory holding a pre-2026-12 `conversations/` with one
    /// v1 record, `old-1`.
    fn v1_runtime() -> tempfile::TempDir {
        let runtime = tempfile::tempdir().unwrap();
        let legacy = runtime.path().join("conversations");
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::write(
            legacy.join("old-1.json"),
            r#"{"schema_version": 1, "conversation_id": "old-1", "revision": 3,
                "title": "from v1", "created_at": "2026-11-01T00:00:00Z",
                "updated_at": "2026-11-01T00:00:00Z", "messages": []}"#,
        )
        .unwrap();
        runtime
    }

    fn ids(store: &SessionStore) -> Vec<String> {
        store
            .list()
            .unwrap()
            .sessions
            .into_iter()
            .map(|summary| summary.session_id)
            .collect()
    }

    /// A v1 `conversations/` is backed up once and moved to `sessions/`; its
    /// record reads as it is and is written as v2 on its next change; a
    /// second start finds nothing to do.
    #[test]
    fn a_v1_directory_moves_to_sessions_with_a_backup() {
        let runtime = v1_runtime();
        let sessions = runtime.path().join("sessions");
        let store = SessionStore::new(sessions.clone());

        assert_eq!(ids(&store), ["old-1"]);
        assert!(sessions.join("old-1.json").is_file(), "moved");
        assert!(!runtime.path().join("conversations").exists());
        let backup = runtime.path().join("conversations.v1-backup/old-1.json");
        let kept: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&backup).unwrap()).unwrap();
        assert_eq!(kept["schema_version"], 1, "the backup is the v1 record");
        let on_disk = |path: &Path| -> serde_json::Value {
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
        };
        assert_eq!(on_disk(&sessions.join("old-1.json"))["schema_version"], 1);

        store.rename("old-1", "renamed".into()).unwrap();
        let written = on_disk(&sessions.join("old-1.json"));
        assert_eq!(written["schema_version"], 2);
        assert_eq!(written["session_id"], "old-1");
        assert!(written.get("conversation_id").is_none(), "{written}");

        let again = SessionStore::new(sessions.clone());
        assert_eq!(ids(&again), ["old-1"], "a second start does nothing");
        assert_eq!(
            on_disk(&backup)["schema_version"],
            1,
            "the backup stays as made"
        );
    }

    /// With both directories, `sessions/` is used and `conversations/` is
    /// left as it is.
    #[test]
    fn with_both_directories_sessions_is_used_and_the_old_one_left() {
        let runtime = v1_runtime();
        let sessions = runtime.path().join("sessions");
        let store = SessionStore::new(sessions.clone());
        let created = store.create(None, None).unwrap().session_id;
        std::fs::create_dir_all(runtime.path().join("conversations")).unwrap();
        std::fs::write(runtime.path().join("conversations/late.json"), "{}").unwrap();

        let reopened = SessionStore::new(sessions);

        let mut listed = ids(&reopened);
        listed.sort();
        let mut expected = vec![created, "old-1".to_owned()];
        expected.sort();
        assert_eq!(listed, expected, "sessions/ only: not `late`");
        assert!(runtime.path().join("conversations/late.json").is_file());
    }

    /// A backup that cannot be made leaves the sessions where they were, and
    /// usable this run; the next start tries again.
    #[test]
    fn a_failed_move_keeps_the_sessions_usable() {
        let runtime = v1_runtime();
        // A file where the backup's staging directory would go: the copy
        // fails before anything moves.
        std::fs::write(runtime.path().join("conversations.v1-backup-partial"), "x").unwrap();
        let sessions = runtime.path().join("sessions");
        let store = SessionStore::new(sessions.clone());

        assert_eq!(ids(&store), ["old-1"], "read where they are");
        store.rename("old-1", "still works".into()).unwrap();
        assert!(runtime.path().join("conversations/old-1.json").is_file());
        assert!(!sessions.exists(), "nothing moved");

        std::fs::remove_file(runtime.path().join("conversations.v1-backup-partial")).unwrap();
        let next_start = SessionStore::new(sessions.clone());
        assert_eq!(ids(&next_start), ["old-1"]);
        assert!(
            sessions.join("old-1.json").is_file(),
            "moved at the next start"
        );
    }

    fn store() -> (tempfile::TempDir, SessionStore) {
        let directory = tempfile::tempdir().unwrap();
        let store = SessionStore::new(directory.path().join("conversations"));
        (directory, store)
    }

    /// A session's allow survives a restart (a new store over the same
    /// files); a record written before the field existed reads as asked.
    #[test]
    fn a_sessions_allow_survives_a_restart_and_old_records_ask() {
        let (directory, store) = store();
        let id = store.create(None, None).unwrap().session_id;
        store.set_destructive_allowed(&id, true).unwrap();

        let reopened = SessionStore::new(directory.path().join("conversations"));
        assert!(reopened.load(&id).unwrap().0.destructive_allowed);

        let old = r#"{"schema_version": 1, "conversation_id": "old", "revision": 1,
            "created_at": "2026-11-01T00:00:00Z", "updated_at": "2026-11-01T00:00:00Z"}"#;
        std::fs::write(directory.path().join("conversations/old.json"), old).unwrap();
        assert!(!reopened.load("old").unwrap().0.destructive_allowed);

        reopened.set_destructive_allowed(&id, false).unwrap();
        let written =
            std::fs::read_to_string(directory.path().join(format!("conversations/{id}.json")))
                .unwrap();
        assert!(
            !written.contains("destructive_allowed"),
            "a revoked allow leaves no field behind: {written}"
        );
    }

    /// I-103 S12c: the file versions a conversation saw survive a restart (a
    /// new store over the same files), an undo, and the next turn's start,
    /// and go with its fork; a record from before the field saw none, and a
    /// conversation that saw none writes no field.
    #[test]
    fn what_a_conversation_saw_is_kept_with_it_and_goes_with_its_fork() {
        let (directory, store) = store();
        let seen = BTreeMap::from([("src/a.rs".to_owned(), "one".to_owned())]);
        let mut begin = start("c1", Some(Vec::new()), "first");
        begin.turn_id = Some("t1".into());
        store.begin_turn(begin).unwrap();
        let end = TurnEnd {
            messages: vec![ChatMessage::user("first"), ChatMessage::assistant("one")],
            failed_turn: None,
            outcome: SessionOutcome::Completed,
            previous_manifest: None,
            seen_files: seen.clone(),
        };
        store.finish_turn("c1", end).unwrap();

        let reopened = SessionStore::new(directory.path().join("conversations"));
        assert_eq!(reopened.load("c1").unwrap().0.seen_files, seen);
        assert_eq!(reopened.fork("c1", None).unwrap().seen_files, seen);
        assert_eq!(reopened.undo_turn("c1", "t1").unwrap(), Some(0));
        let next = reopened.begin_turn(start("c1", None, "second")).unwrap();
        assert_eq!(next.seen_files, seen);

        let old = r#"{"schema_version": 1, "conversation_id": "old", "revision": 1,
            "created_at": "2026-11-01T00:00:00Z", "updated_at": "2026-11-01T00:00:00Z"}"#;
        let path = directory.path().join("conversations/old.json");
        std::fs::write(&path, old).unwrap();
        assert!(reopened.load("old").unwrap().0.seen_files.is_empty());
        reopened.rename("old", "renamed".into()).unwrap();
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(!written.contains("seen_files"), "{written}");
    }

    fn pending(prepared: Vec<ChatMessage>, history_len: usize) -> ChatFailedTurn {
        ChatFailedTurn {
            prepared,
            turn_start: len_u64(history_len),
            checkpoint_len: len_u64(history_len),
            retry_allowed: true,
        }
    }

    fn start(id: &str, import: Option<Vec<ChatMessage>>, text: &str) -> TurnStart {
        let history_len = import.as_ref().map_or(0, Vec::len);
        TurnStart {
            conversation_id: id.into(),
            import,
            expected_revision: None,
            pending: pending(vec![ChatMessage::user(text)], history_len),
            profile: Some("coder".into()),
            model_profile: None,
            model: None,
            reasoning_effort: None,
            unattended: None,
            turn_id: None,
        }
    }

    /// A source with one finished turn (`first`, answered), its model,
    /// profile, effort, an undo mark, and "allow for this session".
    fn forkable(store: &SessionStore) -> String {
        let id = store
            .create(Some("Parser".into()), Some(UnattendedMode::Automate))
            .unwrap()
            .session_id;
        let mut first = start(&id, None, "first");
        first.model = Some("lm-studio/stub".into());
        first.reasoning_effort = Some(ReasoningEffort::High);
        first.turn_id = Some("turn-1".into());
        store.begin_turn(first).unwrap();
        store
            .finish_turn(
                &id,
                TurnEnd {
                    messages: vec![ChatMessage::user("first"), ChatMessage::assistant("answer")],
                    failed_turn: None,
                    outcome: SessionOutcome::Completed,
                    previous_manifest: None,
                    seen_files: BTreeMap::new(),
                },
            )
            .unwrap();
        store.set_destructive_allowed(&id, true).unwrap();
        id
    }

    /// I-094 S2, ADR-0022 Decision 3: a fork carries the conversation and
    /// who answers it, never a grant or an undo of its source's.
    #[test]
    fn a_fork_copies_the_conversation_and_its_model_but_not_the_allow_or_the_undo() {
        let (directory, store) = store();
        let id = forkable(&store);
        let (before, _) = store.load(&id).unwrap();

        let fork = store.fork(&id, None).unwrap();

        assert_ne!(fork.session_id, id);
        assert_eq!(fork.messages, before.messages);
        assert_eq!(fork.profile.as_deref(), Some("coder"));
        assert_eq!(fork.model.as_deref(), Some("lm-studio/stub"));
        assert_eq!(fork.reasoning_effort, Some(ReasoningEffort::High));
        assert_eq!(fork.title.as_deref(), Some("Parser (fork)"));
        assert_eq!(
            fork.forked_from,
            Some(ForkedFrom {
                session_id: id.clone(),
                messages: 2
            })
        );
        assert!(!fork.destructive_allowed, "the fork asks again");
        assert_eq!(fork.unattended, None);
        assert!(fork.turns.is_empty(), "the fork undoes only its own turns");
        assert_eq!(fork.last_outcome, None);
        assert_eq!(fork.failed_turn, None);
        assert_eq!(
            store.load(&id).unwrap().0,
            before,
            "the source is left as it was"
        );

        let reopened = SessionStore::new(directory.path().join("conversations"));
        assert_eq!(reopened.load(&fork.session_id).unwrap().0, fork);
        assert_eq!(ids(&reopened).len(), 2);
    }

    /// While the source's turn runs, its record holds the conversation before
    /// that turn, and the turn its pending replay: the fork takes the first.
    #[test]
    fn a_fork_during_a_turn_copies_the_conversation_before_it_and_leaves_the_turn_running() {
        let (_directory, store) = store();
        let id = forkable(&store);
        store.begin_turn(start(&id, None, "second")).unwrap();

        let fork = store.fork(&id, Some("Try the other way".into())).unwrap();

        assert_eq!(fork.title.as_deref(), Some("Try the other way"));
        assert_eq!(
            fork.messages,
            vec![ChatMessage::user("first"), ChatMessage::assistant("answer")]
        );
        assert_eq!(fork.forked_from.map(|from| from.messages), Some(2));
        assert_eq!(fork.last_outcome, None);
        let (source, _) = store.load(&id).unwrap();
        assert_eq!(source.last_outcome, Some(SessionOutcome::Running));
        assert!(
            source.failed_turn.is_some(),
            "the running turn keeps its replay"
        );
    }

    #[test]
    fn a_fork_of_a_session_not_stored_writes_nothing() {
        let (_directory, store) = store();

        assert_eq!(
            store.fork("missing", None).unwrap_err(),
            SessionError::NotFound("missing".into())
        );
        assert!(matches!(
            store.fork("../escape", None).unwrap_err(),
            SessionError::InvalidId(_)
        ));
        assert!(ids(&store).is_empty());
    }

    /// A blank title, or none, names the fork after its source, derived from
    /// the source's first message when it has no title.
    #[test]
    fn an_untitled_fork_is_named_after_its_source() {
        let (_directory, store) = store();
        let id = store.create(None, None).unwrap().session_id;
        store
            .begin_turn(start(
                &id,
                Some(vec![ChatMessage::user("fix the parser")]),
                "go",
            ))
            .unwrap();
        store.rename(&id, String::new()).unwrap();

        let fork = store.fork(&id, Some("  ".into())).unwrap();

        assert_eq!(fork.title.as_deref(), Some("fix the parser (fork)"));
    }

    #[test]
    fn a_record_round_trips_and_names_its_version() {
        let (_dir, store) = store();
        let created = store
            .create(Some("Parser".into()), Some(UnattendedMode::Automate))
            .unwrap();

        let (loaded, size) = store.load(&created.session_id).unwrap();

        assert_eq!(loaded, created);
        assert!(size > 0);
        let raw =
            std::fs::read(store.directory.join(format!("{}.json", created.session_id))).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&raw).unwrap();
        assert_eq!(value["schema_version"], 2);
        assert_eq!(value["session_id"], created.session_id.as_str());
        assert!(value.get("conversation_id").is_none(), "{value}");
        assert_eq!(value["unattended"], "automate");
    }

    /// WHY a fixture: the first version's spelling is what every later
    /// daemon must keep reading (`.agents/rules/compatibility.md`).
    #[test]
    fn the_first_record_version_still_reads() {
        let fixture = include_str!("conversations/fixtures/conversation-v1.json");

        let record = decode("c-v1", fixture.as_bytes()).unwrap();

        assert_eq!(record.revision, 3);
        assert_eq!(record.messages.len(), 2);
        assert_eq!(record.last_outcome, Some(SessionOutcome::Interrupted));
        assert!(record.retry_available());
        assert_eq!(record.profile.as_deref(), Some("coder"));
    }

    #[test]
    fn a_record_this_daemon_cannot_read_is_refused_by_name() {
        type Expected = fn(&SessionError) -> bool;
        let cases: [(&str, Expected); 5] = [
            (r#"{"schema_version": 3, "session_id": "c"}"#, |e| {
                matches!(e, SessionError::UnsupportedVersion { found: 3, .. })
                    && e.to_string().contains("upgrade koteli")
            }),
            (r#"{"schema_version": 0, "conversation_id": "c"}"#, |e| {
                matches!(e, SessionError::UnsupportedVersion { found: 0, .. })
            }),
            (
                r#"{"conversation_id": "c"}"#,
                |e| matches!(e, SessionError::Damaged { reason, .. } if reason.contains("schema_version")),
            ),
            ("not json", |e| matches!(e, SessionError::Damaged { .. })),
            (
                r#"{"schema_version": 1, "conversation_id": "other", "revision": 1,
                    "created_at": "x", "updated_at": "x"}"#,
                |e| matches!(e, SessionError::Damaged { reason, .. } if reason.contains("other")),
            ),
        ];
        for (bytes, expected) in cases {
            let error = decode("c", bytes.as_bytes()).unwrap_err();
            assert!(expected(&error), "{bytes}: {error}");
        }
    }

    #[test]
    fn a_listed_store_reports_unreadable_records_without_touching_them() {
        let (_dir, store) = store();
        let kept = store.create(None, None).unwrap();
        let future = br#"{"schema_version": 9, "conversation_id": "c-future"}"#;
        std::fs::write(store.directory.join("c-future.json"), future).unwrap();
        // A write in flight is not a record.
        std::fs::write(store.directory.join("c-x.tmp-12"), b"{").unwrap();

        let listed = store.list().unwrap();

        assert_eq!(listed.sessions.len(), 1);
        assert_eq!(listed.sessions[0].session_id, kept.session_id);
        assert_eq!(listed.unreadable.len(), 1);
        assert_eq!(listed.unreadable[0].session_id, "c-future");
        assert_eq!(
            std::fs::read(store.directory.join("c-future.json")).unwrap(),
            future
        );
    }

    #[test]
    fn ids_that_could_escape_the_directory_are_refused() {
        for id in [
            "",
            ".hidden",
            "../x",
            "a/b",
            "a\\b",
            "c d",
            &"x".repeat(129),
        ] {
            assert!(!valid_id(id), "{id:?} must be refused");
            assert!(matches!(
                SessionStore::new(PathBuf::from("unused")).load(id),
                Err(SessionError::InvalidId(_))
            ));
        }
        for id in ["c1", "0193-abc_def.v2", &"x".repeat(128)] {
            assert!(valid_id(id), "{id:?} must be accepted");
        }
    }

    #[test]
    fn a_turn_keeps_its_history_until_it_ends() {
        let (_dir, store) = store();
        let history = vec![ChatMessage::user("first"), ChatMessage::assistant("ok")];

        let running = store
            .begin_turn(start("c1", Some(history.clone()), "second"))
            .unwrap();

        assert_eq!(running.messages, history);
        assert_eq!(running.last_outcome, Some(SessionOutcome::Running));
        assert_eq!(running.title.as_deref(), Some("first"));
        assert_eq!(running.profile.as_deref(), Some("coder"));
        assert!(!running.retry_available(), "a running turn is not a retry");

        let mut finished = history.clone();
        finished.push(ChatMessage::user("second"));
        finished.push(ChatMessage::assistant("done"));
        store
            .finish_turn(
                "c1",
                TurnEnd {
                    messages: finished.clone(),
                    failed_turn: None,
                    outcome: SessionOutcome::Completed,
                    previous_manifest: None,
                    seen_files: BTreeMap::new(),
                },
            )
            .unwrap();

        let (ended, _) = store.load("c1").unwrap();
        assert_eq!(ended.messages, finished);
        assert_eq!(ended.last_outcome, Some(SessionOutcome::Completed));
        assert!(ended.failed_turn.is_none());
        assert!(ended.revision > running.revision);
    }

    #[test]
    fn a_notice_is_appended_to_an_idle_conversation_as_data() {
        let (_dir, store) = store();
        let created = store.create(None, None).unwrap();
        let id = created.session_id;

        let placed = store
            .append_notice(&id, task_notice("task merged"))
            .unwrap();

        let (record, _) = store.load(&id).unwrap();
        assert_eq!(placed, NoticePlaced::Appended);
        assert_eq!(record.messages.len(), 1);
        let notice = &record.messages[0];
        assert_eq!(notice.content, "task merged");
        assert_eq!(notice.source.as_deref(), Some(TASK_NOTICE_SOURCE));
        assert_eq!(
            notice.trust,
            koteli_shared::context::ContextTrust::UntrustedData
        );
        assert!(record.revision > created.revision);
        assert!(matches!(
            store.append_notice("missing", task_notice("x")),
            Err(SessionError::NotFound(_))
        ));
    }

    #[test]
    fn a_notice_during_a_turn_lands_after_the_turn_ends() {
        for interrupted in [false, true] {
            let (_dir, store) = store();
            store
                .begin_turn(start("c1", Some(Vec::new()), "first"))
                .unwrap();

            let placed = store
                .append_notice("c1", task_notice("task merged"))
                .unwrap();
            let (running, _) = store.load("c1").unwrap();
            assert_eq!(placed, NoticePlaced::Queued);
            assert!(running.messages.is_empty(), "not the turn's input");

            let turn = vec![ChatMessage::user("first"), ChatMessage::assistant("done")];
            if interrupted {
                store
                    .settle_running("c1", SessionOutcome::Cancelled)
                    .unwrap();
            } else {
                store
                    .finish_turn(
                        "c1",
                        TurnEnd {
                            messages: turn.clone(),
                            failed_turn: None,
                            outcome: SessionOutcome::Completed,
                            previous_manifest: None,
                            seen_files: BTreeMap::new(),
                        },
                    )
                    .unwrap();
            }

            let (ended, _) = store.load("c1").unwrap();
            let contents: Vec<&str> = ended.messages.iter().map(|m| m.content.as_str()).collect();
            let expected: &[&str] = if interrupted {
                &["task merged"]
            } else {
                &["first", "done", "task merged"]
            };
            assert_eq!(contents, expected, "interrupted: {interrupted}");
            assert!(store.take_queued("c1").is_empty());
        }
    }

    #[test]
    fn a_send_from_a_stale_read_is_refused() {
        let (_dir, store) = store();
        let created = store.create(None, None).unwrap();
        store.rename(&created.session_id, "renamed".into()).unwrap();

        let mut stale = start(&created.session_id, None, "hi");
        stale.expected_revision = Some(created.revision);
        let refused = store.begin_turn(stale);

        assert!(matches!(refused, Err(SessionError::Changed { .. })));
        let mut fresh = start(&created.session_id, None, "hi");
        fresh.expected_revision = Some(store.load(&created.session_id).unwrap().0.revision);
        assert!(store.begin_turn(fresh).is_ok());
    }

    /// I-082 S9: a model and a model profile replace each other, and a turn
    /// naming neither keeps the stored choice.
    #[test]
    fn a_named_model_and_a_model_profile_replace_each_other() {
        let (_dir, store) = store();
        let mut first = start("c-model", Some(Vec::new()), "a");
        first.model_profile = Some("fast".into());
        store.begin_turn(first).unwrap();
        let read = |store: &SessionStore| {
            let record = store.load("c-model").unwrap().0;
            (record.model, record.model_profile)
        };
        assert_eq!(read(&store), (None, Some("fast".into())));

        let mut named = start("c-model", Some(Vec::new()), "b");
        named.model = Some("groq/llama".into());
        store.begin_turn(named).unwrap();
        assert_eq!(read(&store), (Some("groq/llama".into()), None));

        store
            .begin_turn(start("c-model", Some(Vec::new()), "c"))
            .unwrap();
        assert_eq!(read(&store), (Some("groq/llama".into()), None));
    }

    #[test]
    fn a_send_needs_a_stored_conversation_but_an_import_creates_one() {
        let (_dir, store) = store();

        assert!(matches!(
            store.begin_turn(start("unknown", None, "hi")),
            Err(SessionError::NotFound(_))
        ));
        assert!(
            store
                .begin_turn(start("imported", Some(Vec::new()), "hi"))
                .is_ok()
        );
    }

    /// A message that joined the running turn is in its replay, so a daemon
    /// stopped mid-turn replays it too; a session with no turn running is
    /// left as it was.
    #[test]
    fn a_joined_message_waits_in_the_running_turns_replay() {
        let (_dir, store) = store();
        store
            .begin_turn(start("c1", Some(vec![ChatMessage::user("before")]), "now"))
            .unwrap();

        store
            .join_running_turn("c1", vec![ChatMessage::user("and the tests")])
            .unwrap();

        let reopened = SessionStore::new(store.directory.clone());
        let (record, _) = reopened.load("c1").unwrap();
        let replay = record.failed_turn.unwrap();
        assert_eq!(
            replay.prepared,
            vec![ChatMessage::user("now"), ChatMessage::user("and the tests")]
        );
        assert_eq!(replay.turn_start, 1);
        assert_eq!(record.messages, vec![ChatMessage::user("before")]);

        let idle = store.create(None, None).unwrap().session_id;
        let revision = store.load(&idle).unwrap().0.revision;
        store
            .join_running_turn(&idle, vec![ChatMessage::user("late")])
            .unwrap();
        let (record, _) = store.load(&idle).unwrap();
        assert!(record.failed_turn.is_none());
        assert_eq!(record.revision, revision, "not written");
    }

    /// The table of how an unfinished turn settles: a later process marks
    /// it interrupted, an interrupt marks it cancelled, and neither touches
    /// a turn that already ended.
    #[test]
    fn an_unfinished_turn_settles_with_its_replay() {
        let cases = [
            (true, false, SessionOutcome::Interrupted, true),
            (true, true, SessionOutcome::Interrupted, false),
            (false, false, SessionOutcome::Cancelled, true),
            (false, true, SessionOutcome::Cancelled, false),
        ];
        for (restart, tool_ran, expected, retryable) in cases {
            let (_dir, store) = store();
            store
                .begin_turn(start("c1", Some(vec![ChatMessage::user("before")]), "now"))
                .unwrap();
            if tool_ran {
                store.mark_retry_uncertain("c1").unwrap();
            }

            let reopened = if restart {
                SessionStore::new(store.directory.clone())
            } else {
                store
                    .settle_running("c1", SessionOutcome::Cancelled)
                    .unwrap();
                store.clone()
            };

            let (record, _) = reopened.load("c1").unwrap();
            assert_eq!(record.last_outcome, Some(expected), "{restart} {tool_ran}");
            assert_eq!(record.retry_available(), retryable, "{restart} {tool_ran}");
            assert_eq!(record.messages, vec![ChatMessage::user("before")]);
            let replay = record.failed_turn.unwrap();
            assert_eq!(replay.prepared, vec![ChatMessage::user("now")]);
            assert_eq!(replay.turn_start, 1);
        }

        // A turn that ended is never re-settled.
        let (_dir, store) = store();
        store
            .begin_turn(start("c1", Some(Vec::new()), "now"))
            .unwrap();
        store
            .finish_turn(
                "c1",
                TurnEnd {
                    messages: vec![ChatMessage::user("now")],
                    failed_turn: None,
                    outcome: SessionOutcome::Completed,
                    previous_manifest: None,
                    seen_files: BTreeMap::new(),
                },
            )
            .unwrap();
        store
            .settle_running("c1", SessionOutcome::Cancelled)
            .unwrap();
        let reopened = SessionStore::new(store.directory.clone());
        assert_eq!(
            reopened.load("c1").unwrap().0.last_outcome,
            Some(SessionOutcome::Completed)
        );
    }

    #[test]
    fn pages_slice_the_conversation_and_cap_the_size() {
        let (_dir, store) = store();
        let history: Vec<_> = (0..700).map(|n| ChatMessage::user(n.to_string())).collect();
        store.begin_turn(start("c1", Some(history), "x")).unwrap();

        let first = store.page("c1", 0, None).unwrap();
        let tail = store.page("c1", 690, Some(50)).unwrap();
        let past = store.page("c1", 5_000, Some(10)).unwrap();

        assert_eq!(first.messages.len(), 500);
        assert_eq!(first.summary.message_count, 700);
        assert_eq!(tail.messages.len(), 10);
        assert_eq!(tail.messages[0].content, "690");
        assert!(past.messages.is_empty());
        assert_eq!(past.offset, 700);
    }

    /// T-495: whichever part of the conversation it asks for, a client learns
    /// which turns it can ask to undo, a stopped one included.
    #[test]
    fn a_page_names_the_turns_that_can_be_undone() {
        let (_dir, store) = store();
        let turn = |id: &str, history: Vec<ChatMessage>| TurnStart {
            turn_id: Some(id.into()),
            ..start("c1", Some(history), "x")
        };
        store.begin_turn(turn("r1", Vec::new())).unwrap();
        let history = vec![ChatMessage::user("x"), ChatMessage::assistant("y")];
        store.begin_turn(turn("r2", history)).unwrap();
        store
            .settle_running("c1", SessionOutcome::Cancelled)
            .unwrap();
        let named = |offset| -> Vec<_> {
            let page = store.page("c1", offset, Some(1)).unwrap();
            page.turns
                .into_iter()
                .map(|turn| (turn.run_id, turn.start))
                .collect()
        };

        assert_eq!(named(0), [("r1".to_owned(), 0), ("r2".to_owned(), 2)]);
        assert_eq!(named(5), named(0));

        store.undo_turn("c1", "r2").unwrap();
        assert_eq!(named(0), [("r1".to_owned(), 0)]);
    }

    #[test]
    fn deleting_twice_reports_the_second_as_nothing() {
        let (_dir, store) = store();
        let created = store.create(None, None).unwrap();

        assert!(store.delete(&created.session_id).unwrap());
        assert!(!store.delete(&created.session_id).unwrap());
        assert!(matches!(
            store.load(&created.session_id),
            Err(SessionError::NotFound(_))
        ));
    }

    /// Two finished turns, `t1` (first / one) and `t2` (second / two).
    fn two_turns(store: &SessionStore) {
        let texts = [("t1", "first", "one"), ("t2", "second", "two")];
        let mut messages = Vec::new();
        for (turn, asked, answered) in texts {
            let mut begin = start("c1", Some(messages.clone()), asked);
            begin.turn_id = Some(turn.into());
            store.begin_turn(begin).unwrap();
            messages.push(ChatMessage::user(asked));
            messages.push(ChatMessage::assistant(answered));
            store
                .finish_turn(
                    "c1",
                    TurnEnd {
                        messages: messages.clone(),
                        failed_turn: None,
                        outcome: SessionOutcome::Completed,
                        previous_manifest: None,
                        seen_files: BTreeMap::new(),
                    },
                )
                .unwrap();
        }
    }

    fn contents(record: &SessionRecord) -> Vec<&str> {
        record.messages.iter().map(|m| m.content.as_str()).collect()
    }

    #[test]
    fn an_undone_turn_and_every_later_one_leave_the_conversation() {
        let (_dir, store) = store();
        two_turns(&store);
        let (before, _) = store.load("c1").unwrap();
        assert_eq!(
            before
                .turns
                .iter()
                .map(|m| (m.turn_id.as_str(), m.start))
                .collect::<Vec<_>>(),
            [("t1", 0), ("t2", 2)]
        );

        assert_eq!(store.undo_turn("c1", "unknown").unwrap(), None);
        assert_eq!(store.undo_turn("c1", "t2").unwrap(), Some(2));
        let (after, _) = store.load("c1").unwrap();
        assert_eq!(contents(&after), ["first", "one"]);
        assert_eq!(after.turns.len(), 1);
        assert!(after.revision > before.revision);

        two_turns(&store);
        assert_eq!(store.undo_turn("c1", "t1").unwrap(), Some(0));
        let (emptied, _) = store.load("c1").unwrap();
        assert!(emptied.messages.is_empty(), "t2 went with t1");
        assert!(emptied.turns.is_empty());
    }

    #[test]
    fn compaction_replaces_the_older_turns_and_moves_every_offset() {
        let (_dir, store) = store();
        two_turns(&store);
        let (read, _) = store.load("c1").unwrap();

        // A record that changed since it was read is refused.
        assert!(matches!(
            store.compact(
                "c1",
                read.revision + 1,
                2,
                ChatMessage::assistant("summary")
            ),
            Err(SessionError::Changed { .. })
        ));
        store
            .compact("c1", read.revision, 2, ChatMessage::assistant("summary"))
            .unwrap();

        let (compacted, _) = store.load("c1").unwrap();
        assert_eq!(contents(&compacted), ["summary", "second", "two"]);
        // `t1` is inside the summary now; `t2` starts right after it.
        assert_eq!(
            compacted
                .turns
                .iter()
                .map(|m| (m.turn_id.as_str(), m.start))
                .collect::<Vec<_>>(),
            [("t2", 1)]
        );
        assert_eq!(store.undo_turn("c1", "t2").unwrap(), Some(1));
        let (undone, _) = store.load("c1").unwrap();
        assert_eq!(contents(&undone), ["summary"]);
    }

    #[cfg(unix)]
    #[test]
    fn the_store_directory_is_readable_by_its_user_alone() {
        use std::os::unix::fs::PermissionsExt;

        let (_dir, store) = store();
        store.create(None, None).unwrap();

        let mode = std::fs::metadata(&store.directory)
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o077, 0, "{mode:o}");
    }
}
