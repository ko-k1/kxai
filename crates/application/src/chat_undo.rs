//! Undo records for daemon-run chat turns.
//!
//! A turn that changed files leaves the changes that take it back; `/undo`
//! applies them. The daemon also writes each record to a journal under the
//! user's koteli home ([`FileUndoJournal`]) and loads it at start, so a
//! restart keeps them; without a home they live in memory only, and after a
//! restart the client undoes the transcript alone.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use koteli_core::repository::Repository;
use koteli_infrastructure::repository::FilesystemRepository;
use koteli_infrastructure::undo_journal::{FileUndoJournal, UndoEntry};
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
    /// Keeps `record` within the bounds; the sequences of the records that
    /// made room for it.
    fn insert(&mut self, conversation_id: &str, record: UndoRecord) -> Vec<u64> {
        let bytes = record.bytes();
        let records = self
            .conversations
            .entry(conversation_id.to_owned())
            .or_default();
        records.push_back(record);
        let mut evicted = Vec::new();
        if records.len() > MAX_RECORDS_PER_CONVERSATION
            && let Some(dropped) = records.pop_front()
        {
            evicted.push(dropped.sequence);
            self.bytes -= dropped.bytes();
        }
        self.bytes += bytes;
        while self.bytes > MAX_STORED_BYTES {
            match self.evict_oldest() {
                Some(sequence) => evicted.push(sequence),
                None => break,
            }
        }
        evicted
    }

    fn evict_oldest(&mut self) -> Option<u64> {
        let oldest = self
            .conversations
            .iter()
            .filter_map(|(conversation, records)| {
                records
                    .front()
                    .map(|record| (record.sequence, conversation.clone()))
            })
            .min();
        let (sequence, conversation) = oldest?;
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
        Some(sequence)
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
pub struct UndoStore {
    state: Arc<Mutex<UndoState>>,
    /// Where records are also kept across restarts; `None` keeps them in
    /// memory only.
    journal: Option<Arc<FileUndoJournal>>,
}

impl UndoStore {
    /// A store writing through to `journal`, holding the records it kept,
    /// within the same bounds as records made now.
    pub async fn open(journal: FileUndoJournal) -> Self {
        let entries = journal.load().await;
        let store = Self {
            state: Arc::default(),
            journal: Some(Arc::new(journal)),
        };
        let evicted: Vec<u64> = {
            let mut state = store.state();
            let mut evicted = Vec::new();
            for entry in entries {
                state.next_sequence = state.next_sequence.max(entry.sequence + 1);
                let record = UndoRecord {
                    turn_id: entry.turn_id,
                    root: entry.root,
                    inverse: entry.inverse,
                    delegated: entry.delegated,
                    sequence: entry.sequence,
                };
                evicted.extend(state.insert(&entry.conversation_id, record));
            }
            evicted
        };
        store.forget(&evicted).await;
        store
    }

    fn state(&self) -> std::sync::MutexGuard<'_, UndoState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Removes the journal's copies of records no longer kept.
    async fn forget(&self, sequences: &[u64]) {
        let Some(journal) = &self.journal else {
            return;
        };
        for sequence in sequences {
            if let Err(error) = journal.remove(*sequence).await {
                tracing::warn!(sequence, %error, "cannot remove an undo record from disk");
            }
        }
    }

    /// Keep what takes `turn_id` back. A turn that neither changed files nor
    /// delegated leaves nothing to undo and no record.
    pub(crate) async fn record(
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
        let (record, evicted) = {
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
            let evicted = state.insert(conversation_id, record.clone());
            (record, evicted)
        };
        if let Some(journal) = &self.journal {
            let entry = UndoEntry {
                sequence: record.sequence,
                conversation_id: conversation_id.to_owned(),
                turn_id: record.turn_id,
                root: record.root,
                delegated: record.delegated,
                inverse: record.inverse,
            };
            if let Err(error) = journal.save(&entry).await {
                tracing::warn!(
                    turn_id,
                    %error,
                    "cannot keep the turn's undo record on disk; a restart forgets it"
                );
            }
        }
        // WHY after the save: a record evicted to make room for this one
        // may be this one's own predecessor, never this one.
        self.forget(&evicted).await;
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
        let removed = {
            let mut state = self.state();
            let mut removed = None;
            if let Some(records) = state.conversations.get_mut(conversation_id)
                && let Some(at) = records.iter().position(|kept| kept.turn_id == turn_id)
            {
                let record = records.remove(at).expect("position is in range");
                if records.is_empty() {
                    state.conversations.remove(conversation_id);
                }
                state.bytes -= record.bytes();
                removed = Some(record.sequence);
            }
            removed
        };
        if let Some(sequence) = removed {
            self.forget(&[sequence]).await;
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
        store
            .record(
                "c",
                "t1",
                root.path(),
                vec![modify("a.txt", b"after", b"before")],
                false,
            )
            .await;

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
        store
            .record("c", "t1", root.path(), vec![create("one", b"")], false)
            .await;
        store
            .record("c", "t2", root.path(), vec![create("two", b"")], false)
            .await;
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
        store
            .record(
                "c",
                "t1",
                root.path(),
                vec![
                    modify("a.txt", b"after", b"before"),
                    modify("b.txt", b"after", b"before"),
                ],
                false,
            )
            .await;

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
        store
            .record("c", "quiet", root.path(), Vec::new(), false)
            .await;
        store.record("c", "t1", root.path(), Vec::new(), true).await;
        let outcome = store.undo("c", "t1").await.unwrap();
        assert!(outcome.reverted.is_empty());
        assert!(outcome.delegated_kept);
        assert_eq!(
            store.undo("c", "quiet").await.unwrap(),
            UndoOutcome::default()
        );
    }

    #[tokio::test]
    async fn a_reopened_store_undoes_a_turn_recorded_before_the_restart() {
        let root = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("a.txt"), b"after").unwrap();
        let journal = || FileUndoJournal::new(home.path().join("undo"));
        let before = UndoStore::open(journal()).await;
        before
            .record("c", "t1", root.path(), vec![create("one", b"1")], false)
            .await;
        before
            .record(
                "c",
                "t2",
                root.path(),
                vec![modify("a.txt", b"after", b"before")],
                true,
            )
            .await;
        drop(before);

        let after = UndoStore::open(journal()).await;
        assert_eq!(after.undo("c", "t1").await, Err(UndoError::NewerTurn));
        let outcome = after.undo("c", "t2").await.unwrap();
        assert_eq!(outcome.reverted, ["a.txt"]);
        assert!(outcome.delegated_kept);
        assert_eq!(std::fs::read(root.path().join("a.txt")).unwrap(), b"before");

        let reopened = UndoStore::open(journal()).await;
        assert_eq!(
            reopened.undo("c", "t2").await.unwrap(),
            UndoOutcome::default(),
            "an undone record is gone from disk too"
        );
        reopened
            .record("c", "t3", root.path(), vec![create("three", b"")], false)
            .await;
        let sequences: Vec<u64> = journal().load().await.iter().map(|e| e.sequence).collect();
        assert_eq!(
            sequences,
            [0, 1],
            "a new record follows the last one kept; the undone one left no file"
        );
    }

    #[tokio::test]
    async fn bounds_drop_the_oldest_records_from_disk_too() {
        let home = tempfile::tempdir().unwrap();
        let journal = || FileUndoJournal::new(home.path());
        let store = UndoStore::open(journal()).await;
        for turn in 0..=MAX_RECORDS_PER_CONVERSATION {
            store
                .record(
                    "c",
                    &turn.to_string(),
                    Path::new("."),
                    vec![create("f", b"x")],
                    false,
                )
                .await;
        }
        let kept = journal().load().await;
        assert_eq!(kept.len(), MAX_RECORDS_PER_CONVERSATION);
        assert_eq!(kept[0].turn_id, "1");
    }

    #[tokio::test]
    async fn bounds_drop_the_oldest_records() {
        let root = Path::new(".");
        let store = UndoStore::default();
        for turn in 0..=MAX_RECORDS_PER_CONVERSATION {
            store
                .record("c", &turn.to_string(), root, vec![create("f", b"x")], false)
                .await;
        }
        {
            let state = store.state();
            let records = &state.conversations["c"];
            assert_eq!(records.len(), MAX_RECORDS_PER_CONVERSATION);
            assert_eq!(records.front().unwrap().turn_id, "1");
            assert_eq!(state.bytes, MAX_RECORDS_PER_CONVERSATION * 2);
        }

        let big = vec![0u8; MAX_STORED_BYTES / 2 + 1];
        store
            .record("d", "big1", root, vec![create("f", &big)], false)
            .await;
        store
            .record("e", "big2", root, vec![create("f", &big)], false)
            .await;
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
