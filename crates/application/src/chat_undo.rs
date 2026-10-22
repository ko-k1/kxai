//! Undo records for daemon-run chat turns.
//!
//! A turn that changed files leaves the changes that take it back; `/undo`
//! applies them. Records live in daemon memory only: a restart forgets them,
//! and the client then undoes the transcript alone.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use koteli_core::repository::Repository;
use koteli_infrastructure::repository::FilesystemRepository;
use koteli_shared::event::{ChangeProposal, FileChange};
use koteli_shared::id::{AgentId, ProposalId, TaskId};

/// Records kept per conversation; older turns cannot be undone.
const MAX_RECORDS_PER_CONVERSATION: usize = 20;
/// Inverse content kept across the daemon; the oldest records go first.
const MAX_STORED_BYTES: usize = 64 * 1024 * 1024;

/// What one turn changed, as the changes that take it back.
#[derive(Clone, Debug)]
struct UndoRecord {
    turn_id: String,
    root: PathBuf,
    inverse: Vec<FileChange>,
    /// The turn ran `run_coding_task`, whose merged change `/undo` keeps.
    delegated: bool,
    /// Insertion order across the daemon, for byte-bound eviction.
    sequence: u64,
}

impl UndoRecord {
    fn bytes(&self) -> usize {
        self.inverse
            .iter()
            .map(|change| change.new_content.len() + change.path.len())
            .sum()
    }
}

#[derive(Default)]
struct UndoState {
    conversations: HashMap<String, VecDeque<UndoRecord>>,
    bytes: usize,
    next_sequence: u64,
}

impl UndoState {
    fn evict_oldest(&mut self) -> bool {
        let oldest = self
            .conversations
            .iter()
            .filter_map(|(conversation, records)| {
                records
                    .front()
                    .map(|record| (record.sequence, conversation.clone()))
            })
            .min();
        let Some((_, conversation)) = oldest else {
            return false;
        };
        let records = self
            .conversations
            .get_mut(&conversation)
            .expect("conversation found above");
        if let Some(record) = records.pop_front() {
            self.bytes -= record.bytes();
        }
        if records.is_empty() {
            self.conversations.remove(&conversation);
        }
        true
    }
}

/// What taking a turn back did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UndoOutcome {
    /// Repository-relative paths restored, sorted.
    pub reverted: Vec<String>,
    /// The turn delegated a coding task whose change stays.
    pub delegated_kept: bool,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum UndoError {
    #[error("a later turn changed files too; undo it first")]
    NewerTurn,
    #[error("cannot undo the turn's file changes: {0}")]
    Apply(String),
}

/// Undo records of every conversation this daemon ran turns for.
#[derive(Clone, Default)]
pub struct UndoStore(Arc<Mutex<UndoState>>);

impl UndoStore {
    fn state(&self) -> std::sync::MutexGuard<'_, UndoState> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Keep what takes `turn_id` back. A turn that neither changed files nor
    /// delegated leaves nothing to undo and no record.
    pub(crate) fn record(
        &self,
        conversation_id: &str,
        turn_id: &str,
        root: &Path,
        inverse: Vec<FileChange>,
        delegated: bool,
    ) {
        if inverse.is_empty() && !delegated {
            return;
        }
        let mut state = self.state();
        let sequence = state.next_sequence;
        state.next_sequence += 1;
        let record = UndoRecord {
            turn_id: turn_id.to_owned(),
            root: root.to_path_buf(),
            inverse,
            delegated,
            sequence,
        };
        let bytes = record.bytes();
        if bytes > MAX_STORED_BYTES {
            tracing::debug!(turn_id, bytes, "turn too large to keep for undo");
            return;
        }
        let records = state
            .conversations
            .entry(conversation_id.to_owned())
            .or_default();
        records.push_back(record);
        let dropped = if records.len() > MAX_RECORDS_PER_CONVERSATION {
            records.pop_front()
        } else {
            None
        };
        state.bytes += bytes;
        if let Some(dropped) = dropped {
            state.bytes -= dropped.bytes();
        }
        while state.bytes > MAX_STORED_BYTES && state.evict_oldest() {}
    }

    /// Take `turn_id` back. A turn without a record (it changed nothing, or
    /// the record was evicted or never kept) reverts nothing.
    ///
    /// INVARIANT: turns are taken back newest first, so an inverse is only
    /// applied over the state its turn left. Each inverse also carries the
    /// hashes its turn wrote, so a file edited since makes the whole undo
    /// fail before anything is written, and the record stays.
    pub async fn undo(
        &self,
        conversation_id: &str,
        turn_id: &str,
    ) -> Result<UndoOutcome, UndoError> {
        let record = {
            let state = self.state();
            let Some(records) = state.conversations.get(conversation_id) else {
                return Ok(UndoOutcome::default());
            };
            let Some(at) = records.iter().position(|record| record.turn_id == turn_id) else {
                return Ok(UndoOutcome::default());
            };
            if at + 1 != records.len() {
                return Err(UndoError::NewerTurn);
            }
            records[at].clone()
        };
        if !record.inverse.is_empty() {
            apply(&record.root, record.inverse.clone())
                .await
                .map_err(UndoError::Apply)?;
        }
        let mut state = self.state();
        if let Some(records) = state.conversations.get_mut(conversation_id)
            && let Some(at) = records.iter().position(|kept| kept.turn_id == turn_id)
        {
            let removed = records.remove(at).expect("position is in range");
            if records.is_empty() {
                state.conversations.remove(conversation_id);
            }
            state.bytes -= removed.bytes();
        }
        let mut reverted: Vec<_> = record
            .inverse
            .into_iter()
            .map(|change| change.path)
            .collect();
        reverted.sort();
        Ok(UndoOutcome {
            reverted,
            delegated_kept: record.delegated,
        })
    }
}

/// Commit `inverse` to the project store at `root`, all or nothing.
async fn apply(root: &Path, inverse: Vec<FileChange>) -> Result<(), String> {
    let repository = FilesystemRepository::try_create(root.to_path_buf(), None)
        .map_err(|error| error.to_string())?;
    let snapshot = repository
        .snapshot(&[])
        .await
        .map_err(|error| error.to_string())?;
    let id = ProposalId::new();
    repository
        .propose_change(ChangeProposal {
            id,
            task_id: TaskId::new(),
            agent_id: AgentId::new(),
            based_on_snapshot: snapshot.id,
            changes: inverse,
            reasoning: "undo of a conversational agent turn".into(),
        })
        .await
        .map_err(|error| error.to_string())?;
    repository
        .commit(id)
        .await
        .map(|_| ())
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use koteli_shared::event::ChangeType;

    use super::*;

    fn modify(path: &str, from: &[u8], to: &[u8]) -> FileChange {
        FileChange {
            path: path.into(),
            old_hash: Some(koteli_core::repository::content_hash(from)),
            new_content: to.to_vec(),
            change_type: ChangeType::Modify,
        }
    }

    fn create(path: &str, content: &[u8]) -> FileChange {
        FileChange {
            path: path.into(),
            old_hash: None,
            new_content: content.to_vec(),
            change_type: ChangeType::Create,
        }
    }

    #[tokio::test]
    async fn undo_restores_files_once_and_then_reverts_nothing() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("a.txt"), b"after").unwrap();
        let store = UndoStore::default();
        store.record(
            "c",
            "t1",
            root.path(),
            vec![modify("a.txt", b"after", b"before")],
            false,
        );

        let outcome = store.undo("c", "t1").await.unwrap();
        assert_eq!(outcome.reverted, vec!["a.txt".to_string()]);
        assert!(!outcome.delegated_kept);
        assert_eq!(std::fs::read(root.path().join("a.txt")).unwrap(), b"before");
        assert_eq!(store.undo("c", "t1").await.unwrap(), UndoOutcome::default());
    }

    #[tokio::test]
    async fn turns_are_taken_back_newest_first() {
        let root = tempfile::tempdir().unwrap();
        let store = UndoStore::default();
        store.record("c", "t1", root.path(), vec![create("one", b"")], false);
        store.record("c", "t2", root.path(), vec![create("two", b"")], false);
        assert_eq!(store.undo("c", "t1").await, Err(UndoError::NewerTurn));
        assert_eq!(
            store.undo("other", "t2").await.unwrap(),
            UndoOutcome::default(),
            "records belong to their conversation"
        );
    }

    #[tokio::test]
    async fn a_conflict_writes_nothing_and_keeps_the_record() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("a.txt"), b"after").unwrap();
        std::fs::write(root.path().join("b.txt"), b"edited by hand").unwrap();
        let store = UndoStore::default();
        store.record(
            "c",
            "t1",
            root.path(),
            vec![
                modify("a.txt", b"after", b"before"),
                modify("b.txt", b"after", b"before"),
            ],
            false,
        );

        let error = store.undo("c", "t1").await.unwrap_err();
        assert!(matches!(&error, UndoError::Apply(message) if message.contains("b.txt")));
        assert_eq!(std::fs::read(root.path().join("a.txt")).unwrap(), b"after");

        std::fs::write(root.path().join("b.txt"), b"after").unwrap();
        let outcome = store.undo("c", "t1").await.unwrap();
        assert_eq!(outcome.reverted, vec!["a.txt", "b.txt"]);
    }

    #[tokio::test]
    async fn a_delegating_turn_without_file_changes_reports_the_kept_change() {
        let root = tempfile::tempdir().unwrap();
        let store = UndoStore::default();
        store.record("c", "quiet", root.path(), Vec::new(), false);
        store.record("c", "t1", root.path(), Vec::new(), true);
        let outcome = store.undo("c", "t1").await.unwrap();
        assert!(outcome.reverted.is_empty());
        assert!(outcome.delegated_kept);
        assert_eq!(
            store.undo("c", "quiet").await.unwrap(),
            UndoOutcome::default()
        );
    }

    #[test]
    fn bounds_drop_the_oldest_records() {
        let root = Path::new(".");
        let store = UndoStore::default();
        for turn in 0..=MAX_RECORDS_PER_CONVERSATION {
            store.record("c", &turn.to_string(), root, vec![create("f", b"x")], false);
        }
        let state = store.state();
        let records = &state.conversations["c"];
        assert_eq!(records.len(), MAX_RECORDS_PER_CONVERSATION);
        assert_eq!(records.front().unwrap().turn_id, "1");
        assert_eq!(state.bytes, MAX_RECORDS_PER_CONVERSATION * 2);
        drop(state);

        let big = vec![0u8; MAX_STORED_BYTES / 2 + 1];
        store.record("d", "big1", root, vec![create("f", &big)], false);
        store.record("e", "big2", root, vec![create("f", &big)], false);
        let state = store.state();
        assert!(state.bytes <= MAX_STORED_BYTES);
        assert!(
            !state.conversations.contains_key("d"),
            "oldest big record went"
        );
        assert!(state.conversations.contains_key("e"));
        assert!(
            !state.conversations.contains_key("c"),
            "older small records went first"
        );
    }
}
