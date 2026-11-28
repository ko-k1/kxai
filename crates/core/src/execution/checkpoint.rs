//! Worker checkpoints: where an interrupted code worker stood after its last
//! completed model turn, so a retry can resume it (ADR-0014 R3/R4, S7b).
//!
//! A checkpoint is the worker's conversation and its staged edits after a
//! turn whose tool calls all returned. A call in flight when the daemon
//! stopped is not in it; the resumed worker decides again.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use koteli_shared::event::{ChangeType, FileChange};
use koteli_shared::id::TaskId;
use serde::{Deserialize, Serialize};

use crate::dispute::TaskDisputeState;
use crate::model::Message;

/// The checkpoint schema this build writes and the only one it reads.
pub const CHECKPOINT_VERSION: u32 = 1;

/// One worker's state after its last completed turn.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerCheckpoint {
    /// Always [`CHECKPOINT_VERSION`] for checkpoints this build writes.
    pub checkpoint_version: u32,
    pub task_id: TaskId,
    pub saved_at: DateTime<Utc>,
    /// Model turns the worker completed.
    pub turns: u32,
    /// Tokens the worker's loop spent, charged to a resumed attempt.
    pub tokens_spent: u64,
    /// The conversation without its system prompt, which is rebuilt.
    pub messages: Vec<Message>,
    /// The files the worker created or modified so far.
    pub files: Vec<CheckpointFile>,
    /// Files the worker handed to sub-tasks, which it may not write.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub handed_off: Vec<String>,
    /// Where the task stood in its review dispute rounds (AO7), so a
    /// resumed worker may still dispute what the last review found unmet,
    /// and never a criterion twice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disputes: Option<TaskDisputeState>,
    /// How many of the task's kept asks (steering `ask`s, I-059 S4b) the
    /// worker had taken into `messages`; a resumed worker gets the rest.
    /// Absent, and not written, when 0, so older builds still read it.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub asks_taken: u32,
}

fn is_zero(count: &u32) -> bool {
    *count == 0
}

/// One staged file of a checkpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckpointFile {
    /// `/`-separated, relative to the repository root.
    pub path: String,
    /// The hash of the file before the worker changed it; `None` when the
    /// worker created it.
    pub old_hash: Option<String>,
    /// WHY text: validation refuses anything else, and a byte array would
    /// quadruple the file in JSON.
    pub content: String,
}

impl CheckpointFile {
    /// `change` as a checkpoint file, or `None` when its content is not
    /// UTF-8 text or it is not a create or modify.
    pub fn from_change(change: &FileChange) -> Option<Self> {
        if !matches!(change.change_type, ChangeType::Create | ChangeType::Modify) {
            return None;
        }
        Some(Self {
            path: change.path.clone(),
            old_hash: change.old_hash.clone(),
            content: String::from_utf8(change.new_content.clone()).ok()?,
        })
    }

    /// This file as the change it stages.
    pub fn to_change(&self) -> FileChange {
        FileChange {
            path: self.path.clone(),
            old_hash: self.old_hash.clone(),
            new_content: self.content.as_bytes().to_vec(),
            change_type: if self.old_hash.is_some() {
                ChangeType::Modify
            } else {
                ChangeType::Create
            },
        }
    }
}

impl WorkerCheckpoint {
    /// Decode a stored checkpoint, refusing any schema but
    /// [`CHECKPOINT_VERSION`].
    ///
    /// WHY the version first: a newer schema may keep a field's name and
    /// change its meaning, and a resumed worker would act on it.
    pub fn decode(bytes: &[u8]) -> Result<Self, CheckpointDecodeError> {
        #[derive(Deserialize)]
        struct Version {
            checkpoint_version: u32,
        }
        let version: Version = serde_json::from_slice(bytes)
            .map_err(|error| CheckpointDecodeError::Malformed(error.to_string()))?;
        if version.checkpoint_version != CHECKPOINT_VERSION {
            return Err(CheckpointDecodeError::UnsupportedVersion(
                version.checkpoint_version,
            ));
        }
        serde_json::from_slice(bytes)
            .map_err(|error| CheckpointDecodeError::Malformed(error.to_string()))
    }

    pub fn encode(&self) -> Result<Vec<u8>, CheckpointDecodeError> {
        serde_json::to_vec(self)
            .map_err(|error| CheckpointDecodeError::Malformed(error.to_string()))
    }
}

/// A stored checkpoint that cannot be used.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CheckpointDecodeError {
    #[error("worker checkpoint version {0} is not supported (expected {CHECKPOINT_VERSION})")]
    UnsupportedVersion(u32),
    #[error("worker checkpoint is malformed: {0}")]
    Malformed(String),
}

/// Durable storage for one checkpoint per task.
#[async_trait]
pub trait CheckpointStore: Send + Sync {
    /// Store `checkpoint` as its task's latest.
    async fn save(&self, checkpoint: &WorkerCheckpoint) -> Result<(), CheckpointStoreError>;

    /// The task's checkpoint, or `None` when it has none.
    async fn load(&self, task_id: TaskId)
    -> Result<Option<WorkerCheckpoint>, CheckpointStoreError>;

    /// The tasks that have a checkpoint file, readable or not.
    async fn task_ids(&self) -> Result<Vec<TaskId>, CheckpointStoreError>;

    /// Forget the task's checkpoint and its kept asks; removing a missing
    /// one is not an error.
    async fn remove(&self, task_id: TaskId) -> Result<(), CheckpointStoreError>;

    /// Keep `text`, a steering ask sent to the task's worker, so a worker
    /// resumed after a restart still gets it (I-059 S4b). A store that keeps
    /// no asks does nothing.
    async fn append_ask(&self, _task_id: TaskId, _text: &str) -> Result<(), CheckpointStoreError> {
        Ok(())
    }

    /// The task's kept asks, oldest first.
    async fn asks(&self, _task_id: TaskId) -> Result<Vec<String>, CheckpointStoreError> {
        Ok(Vec::new())
    }

    /// Keep the last control request a human sent the task's worker, or
    /// forget it with `None` (I-072 S3), so a worker resumed after a restart
    /// starts paused or under control. A store that keeps none does nothing.
    async fn set_control(
        &self,
        _task_id: TaskId,
        _control: Option<ControlRequest>,
    ) -> Result<(), CheckpointStoreError> {
        Ok(())
    }

    /// The task's kept control request, if any.
    async fn control(
        &self,
        _task_id: TaskId,
    ) -> Result<Option<ControlRequest>, CheckpointStoreError> {
        Ok(None)
    }
}

/// A human's control request kept for a task's worker (I-072 S3): what a
/// worker resumed after a restart starts under. `release` keeps none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlRequest {
    /// Stop at the next boundary and wait.
    Interrupt,
    /// Wait for the human after every model turn and before every tool call.
    TakeControl,
}

/// Why a checkpoint operation failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CheckpointStoreError {
    #[error("worker checkpoint {key} cannot be used: {source}")]
    Unreadable {
        key: String,
        source: CheckpointDecodeError,
    },
    #[error("worker checkpoint {key} holds {found}, not the task it is stored for")]
    Misplaced { key: String, found: TaskId },
    #[error("checkpoint store failed while {operation}: {reason}")]
    Io { operation: String, reason: String },
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checkpoint() -> WorkerCheckpoint {
        WorkerCheckpoint {
            checkpoint_version: CHECKPOINT_VERSION,
            asks_taken: 0,
            task_id: TaskId::new(),
            saved_at: Utc::now(),
            turns: 3,
            tokens_spent: 1_200,
            messages: vec![Message::user("fix the parser")],
            files: vec![CheckpointFile {
                path: "src/lib.rs".into(),
                old_hash: Some("abc".into()),
                content: "pub fn value() -> u8 { 2 }\n".into(),
            }],
            handed_off: vec!["src/a.rs".into()],
            disputes: Some(TaskDisputeState {
                unmet: vec!["Errors are logged".into()],
                pending: vec![crate::dispute::Dispute {
                    criterion: "Errors are logged".into(),
                    file: "src/lib.rs".into(),
                    quote: "log(error);".into(),
                    claim: "It logs the error.".into(),
                }],
                disputed: vec!["Inputs are checked".into()],
            }),
        }
    }

    #[test]
    fn a_checkpoint_round_trips() {
        let saved = checkpoint();
        assert_eq!(
            WorkerCheckpoint::decode(&saved.encode().unwrap()).unwrap(),
            saved
        );
    }

    #[test]
    fn another_version_unknown_fields_and_torn_files_are_refused() {
        let mut value = serde_json::to_value(checkpoint()).unwrap();
        value["checkpoint_version"] = 2.into();
        assert_eq!(
            WorkerCheckpoint::decode(&serde_json::to_vec(&value).unwrap()).unwrap_err(),
            CheckpointDecodeError::UnsupportedVersion(2)
        );
        value["checkpoint_version"] = 1.into();
        value["plan"] = "later".into();
        assert!(matches!(
            WorkerCheckpoint::decode(&serde_json::to_vec(&value).unwrap()),
            Err(CheckpointDecodeError::Malformed(_))
        ));
        let bytes = checkpoint().encode().unwrap();
        assert!(matches!(
            WorkerCheckpoint::decode(&bytes[..bytes.len() / 2]),
            Err(CheckpointDecodeError::Malformed(_))
        ));
    }

    #[test]
    fn only_text_creates_and_modifies_become_checkpoint_files() {
        let change = |change_type, content: &[u8]| FileChange {
            path: "src/lib.rs".into(),
            old_hash: (change_type != ChangeType::Create).then(|| "abc".into()),
            new_content: content.to_vec(),
            change_type,
        };
        let modified = CheckpointFile::from_change(&change(ChangeType::Modify, b"text")).unwrap();
        let restored = modified.to_change();
        assert_eq!(
            (
                restored.path.as_str(),
                restored.old_hash.as_deref(),
                &restored.new_content[..]
            ),
            ("src/lib.rs", Some("abc"), &b"text"[..])
        );
        assert_eq!(restored.change_type, ChangeType::Modify);
        let created = CheckpointFile::from_change(&change(ChangeType::Create, b"new")).unwrap();
        assert_eq!(created.to_change().change_type, ChangeType::Create);
        assert!(CheckpointFile::from_change(&change(ChangeType::Modify, &[0xff, 0xfe])).is_none());
        assert!(CheckpointFile::from_change(&change(ChangeType::Delete, b"")).is_none());
    }

    /// A version 1 checkpoint as this build first wrote it. WHY pinned: it
    /// embeds the model `Message` shape, so a change there that old
    /// checkpoints no longer decode under must fail here first.
    const V1_FIXTURE: &str = r#"{"checkpoint_version":1,"task_id":"00000000-0000-0000-0000-000000000002","saved_at":"2026-11-03T00:00:00Z","turns":3,"tokens_spent":1200,"messages":[{"role":"user","content":"fix the parser","trust":"user_instruction","source":"user_request"}],"files":[{"path":"src/lib.rs","old_hash":"abc","content":"pub fn value() -> u8 { 2 }\n"}],"handed_off":["src/a.rs"]}"#;

    #[test]
    fn a_version_1_checkpoint_still_decodes() {
        let decoded = WorkerCheckpoint::decode(V1_FIXTURE.as_bytes()).unwrap();
        assert_eq!(decoded.turns, 3);
        assert_eq!(decoded.messages[0].content, "fix the parser");
        assert_eq!(decoded.files[0].content, "pub fn value() -> u8 { 2 }\n");
        assert_eq!(decoded.handed_off, ["src/a.rs"]);
        assert_eq!(decoded.disputes, None);
    }

    #[test]
    fn the_dispute_state_pins_its_field_names() {
        let value = serde_json::to_value(checkpoint()).unwrap();
        assert_eq!(
            value["disputes"],
            serde_json::json!({
                "unmet": ["Errors are logged"],
                "pending": [{
                    "criterion": "Errors are logged",
                    "file": "src/lib.rs",
                    "quote": "log(error);",
                    "claim": "It logs the error."
                }],
                "disputed": ["Inputs are checked"]
            })
        );
        let mut without = checkpoint();
        without.disputes = None;
        let value = serde_json::to_value(without).unwrap();
        assert!(value.get("disputes").is_none(), "{value}");
    }
}
