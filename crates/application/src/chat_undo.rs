//! Undo records for daemon-run chat turns.
//!
//! A turn that changed files leaves the changes that take it back; `/undo`
//! applies them. The daemon also writes each record to a journal under the
//! user's koteli home ([`FileUndoJournal`]) and loads it at start, so a
//! restart keeps them; without a home they live in memory only, and after a
//! restart the client undoes the transcript alone.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use koteli_core::repository::{Repository, content_hash};
use koteli_core::snapshot_pins::PinningRepository;
use koteli_core::turn_ledger::LedgerUndo;
use koteli_infrastructure::repository::{
    FilesystemRepository, WorkingTreeRepository, in_git_repository,
};
use koteli_infrastructure::undo_journal::{FileUndoJournal, UndoEntry};
use koteli_shared::error::RepoError;
use koteli_shared::event::{ChangeProposal, ChangeType, FileChange};
use koteli_shared::id::{AgentId, ProposalId, TaskId};

use crate::chat_tools::ChatPins;

/// Records kept per conversation; older turns cannot be undone.
const MAX_RECORDS_PER_CONVERSATION: usize = 20;
/// Inverse content kept across the daemon; the oldest records go first.
const MAX_STORED_BYTES: usize = 64 * 1024 * 1024;

/// What `/undo` of a turn that ran a command in place says it cannot take
/// back: no snapshot holds what `.gitignore` or the agent policy hides
/// (ADR-0025 Decision 3, I-098 S7).
pub(crate) const HIDDEN_UNTAKEN: &str =
    "what its commands did to files .gitignore or the agent policy hides, such as .env or target/";

/// What one turn changed, as the changes that take it back.
#[derive(Clone, Debug)]
struct UndoRecord {
    turn_id: String,
    root: PathBuf,
    inverse: Vec<FileChange>,
    /// The turn ran `run_coding_task`, whose merged change `/undo` keeps.
    delegated: bool,
    /// What `/undo` cannot take back, each said once.
    notes: Vec<String>,
    /// The directories the turn made, each before the one it lies in.
    made_dirs: Vec<PathBuf>,
    /// The date each file the inverse writes had, by its path there.
    dates: BTreeMap<String, SystemTime>,
    /// Insertion order across the daemon, for byte-bound eviction.
    sequence: u64,
}

impl UndoRecord {
    fn bytes(&self) -> usize {
        self.inverse
            .iter()
            .map(|change| change.new_content.len() + change.path.len())
            .sum::<usize>()
            + self.notes.iter().map(String::len).sum::<usize>()
            + (self.made_dirs.iter())
                .map(|dir| dir.as_os_str().len())
                .sum::<usize>()
            + (self.dates.keys())
                .map(|path| path.len() + size_of::<SystemTime>())
                .sum::<usize>()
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

    /// Remove `turn_id`'s record from `conversation_id`; its sequence, when
    /// it had one.
    fn remove_turn(&mut self, conversation_id: &str, turn_id: &str) -> Option<u64> {
        let records = self.conversations.get_mut(conversation_id)?;
        let at = records.iter().position(|kept| kept.turn_id == turn_id)?;
        let record = records.remove(at)?;
        if records.is_empty() {
            self.conversations.remove(conversation_id);
        }
        self.bytes -= record.bytes();
        Some(record.sequence)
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

/// Whether `undo` holds anything `/undo` could take back or name.
fn takes_back(undo: &LedgerUndo) -> bool {
    !undo.inverse.is_empty() || !undo.untaken.is_empty() || !undo.made_dirs.is_empty()
}

/// What taking a turn back did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UndoOutcome {
    /// Repository-relative paths restored, sorted.
    pub reverted: Vec<String>,
    /// The turn delegated a coding task whose change stays.
    pub delegated_kept: bool,
    /// What the undo could not take back, each said once (I-098 S7).
    pub not_taken_back: Vec<String>,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum UndoError {
    #[error("a later turn changed files too; undo it first")]
    NewerTurn,
    /// What happened to files of the turn after it, one phrase each.
    #[error("{0} after the turn; take that back to undo the turn")]
    Edited(String),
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
                    notes: entry.notes,
                    made_dirs: entry.made_dirs,
                    dates: entry.dates,
                    sequence: entry.sequence,
                };
                // WHY: a daemon killed between keeping a turn's newer record
                // and removing its older one leaves both; entries come
                // oldest first, so the newer replaces the older here.
                evicted.extend(state.remove_turn(&entry.conversation_id, &record.turn_id));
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

    /// Keep what takes `turn_id` back, in place of what was kept for it
    /// before. A turn that neither changed files nor delegated leaves
    /// nothing to undo and no record.
    ///
    /// WHY replaced: a turn that writes in place records again after each
    /// write and command (ADR-0025 Decision 3), each record holding all the
    /// turn did so far, so a daemon killed mid-turn leaves the latest.
    pub(crate) async fn record(
        &self,
        conversation_id: &str,
        turn_id: &str,
        root: &Path,
        inverse: Vec<FileChange>,
        delegated: bool,
    ) {
        self.record_with_notes(
            conversation_id,
            turn_id,
            root,
            LedgerUndo {
                inverse,
                ..LedgerUndo::default()
            },
            delegated,
        )
        .await;
    }

    /// [`Self::record`] for a turn that writes in place, keeping what its
    /// `/undo` cannot take back too (I-098 S7).
    ///
    /// WHY a record for notes alone: a command run without `git` changed
    /// files `/undo` cannot name otherwise. WHY the hidden files' note only
    /// on a record kept anyway: a turn that ran `cargo test` and changed
    /// nothing else would otherwise become the newest turn to undo.
    pub(crate) async fn record_in_place(
        &self,
        conversation_id: &str,
        turn_id: &str,
        root: &Path,
        mut undo: LedgerUndo,
        delegated: bool,
    ) {
        if undo.ran_command && (delegated || takes_back(&undo)) {
            undo.untaken.push(HIDDEN_UNTAKEN.to_owned());
        }
        self.record_with_notes(conversation_id, turn_id, root, undo, delegated)
            .await;
    }

    async fn record_with_notes(
        &self,
        conversation_id: &str,
        turn_id: &str,
        root: &Path,
        undo: LedgerUndo,
        delegated: bool,
    ) {
        let replaced = self.state().remove_turn(conversation_id, turn_id);
        if !delegated && !takes_back(&undo) {
            self.forget(&Vec::from_iter(replaced)).await;
            return;
        }
        let kept = {
            let mut state = self.state();
            let sequence = state.next_sequence;
            state.next_sequence += 1;
            let record = UndoRecord {
                turn_id: turn_id.to_owned(),
                root: root.to_path_buf(),
                inverse: undo.inverse,
                delegated,
                notes: undo.untaken,
                made_dirs: undo.made_dirs,
                dates: undo.dates,
                sequence,
            };
            let bytes = record.bytes();
            if bytes > MAX_STORED_BYTES {
                tracing::debug!(turn_id, bytes, "turn too large to keep for undo");
                None
            } else {
                let mut evicted = state.insert(conversation_id, record.clone());
                evicted.extend(replaced);
                Some((record, evicted))
            }
        };
        let Some((record, evicted)) = kept else {
            self.forget(&Vec::from_iter(replaced)).await;
            return;
        };
        if let Some(journal) = &self.journal {
            let entry = UndoEntry {
                sequence: record.sequence,
                conversation_id: conversation_id.to_owned(),
                turn_id: record.turn_id,
                root: record.root,
                delegated: record.delegated,
                inverse: record.inverse,
                notes: record.notes,
                dates: record.dates,
                made_dirs: record.made_dirs,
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
        self.undo_with_base(conversation_id, turn_id, |_| Ok(UndoBase::default()))
            .await
    }

    /// [`Self::undo`], where `base` maps the turn's root to what the undo
    /// commits through: the daemon's snapshot pins, so the commit is pinned
    /// and noticed like the turn's own, and the project's store and staging
    /// root, so it is recorded where start-up recovery reads.
    pub(crate) async fn undo_with_base(
        &self,
        conversation_id: &str,
        turn_id: &str,
        base: impl FnOnce(&Path) -> Result<UndoBase, String>,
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
            let base = base(&record.root).map_err(UndoError::Apply)?;
            apply(&record.root, record.inverse.clone(), base).await?;
        }
        let files = WorkingTreeRepository::new(record.root.clone());
        files.remove_empty_dirs(&record.made_dirs);
        // WHY asked again: the turn, or the user since, may have run `git init`.
        if !record.dates.is_empty() && !in_git_repository(&record.root) {
            files.restore_dates(&record.dates);
        }
        let removed = self.state().remove_turn(conversation_id, turn_id);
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
            not_taken_back: record.notes,
        })
    }
}

/// What an undo commits through, beyond the files at the turn's root.
#[derive(Default)]
pub(crate) struct UndoBase {
    /// The daemon's snapshot pins, when it keeps them.
    pub pins: Option<ChatPins>,
    /// The store to record the commit in, or `None` for beside the files,
    /// which only a caller that owns the directory should choose.
    pub store_dir: Option<PathBuf>,
    /// A directory holding the turn's root to stage the commit under, or
    /// `None` for the root itself.
    pub staging_root: Option<PathBuf>,
    /// Apply in the working tree, with no store and no transaction: a
    /// daemon whose turns write in place (ADR-0025 Decision 2). `store_dir`
    /// and `staging_root` then serve nothing.
    pub working_tree: bool,
}

/// Commit `inverse` to the files at `root`, all or nothing, through `base`.
async fn apply(root: &Path, inverse: Vec<FileChange>, base: UndoBase) -> Result<(), UndoError> {
    let failed = |error: RepoError| UndoError::Apply(error.to_string());
    let UndoBase {
        pins,
        store_dir,
        staging_root,
        working_tree,
    } = base;
    // WHY the working tree for a turn in place (I-098 S7): the store's
    // commit snapshots the whole project, build output included, into the
    // store, which turns in place no longer keep; the working tree checks
    // every file's precondition before its first write all the same.
    let repository: Arc<dyn Repository> = if working_tree {
        Arc::new(WorkingTreeRepository::new(root.to_path_buf()))
    } else {
        let repository = match store_dir {
            Some(store_dir) => {
                FilesystemRepository::try_create_with_store(root.to_path_buf(), store_dir, None)
            }
            None => FilesystemRepository::try_create(root.to_path_buf(), None),
        }
        .and_then(|repository| match &staging_root {
            Some(staging_root) => repository.with_staging_root(staging_root),
            None => Ok(repository),
        })
        .map_err(failed)?;
        Arc::new(repository)
    };
    let repository: Arc<dyn Repository> = match pins {
        Some(pins) => Arc::new(PinningRepository::for_chat(
            repository,
            pins.registry,
            pins.session,
            pins.prefix,
        )),
        None => repository,
    };
    // WHY only the undo's files: a commit checks each change against the
    // file on disk, so reading the rest of the project would buy nothing.
    let scope: Vec<PathBuf> = inverse
        .iter()
        .map(|change| PathBuf::from(&change.path))
        .collect();
    let snapshot = repository.snapshot(&scope).await.map_err(failed)?;
    let id = ProposalId::new();
    repository
        .propose_change(ChangeProposal {
            id,
            task_id: TaskId::new(),
            agent_id: AgentId::new(),
            based_on_snapshot: snapshot.id,
            changes: inverse.clone(),
            reasoning: "undo of a conversational agent turn".into(),
        })
        .await
        .map_err(failed)?;
    match repository.commit(id).await {
        Ok(_) => Ok(()),
        Err(error @ RepoError::MergeConflict { .. }) => {
            let edited = edited_since(repository.as_ref(), &inverse).await;
            Err(match edited.is_empty() {
                true => failed(error),
                false => UndoError::Edited(edited),
            })
        }
        Err(error) => Err(failed(error)),
    }
}

/// What happened since the turn to each file `inverse` would restore; empty
/// when all are as the turn left them.
///
/// WHY read again: the repository names the first file that differs, by the
/// hashes of its two contents, which tells the user neither what to do nor
/// about the next file (T-501).
async fn edited_since(repository: &dyn Repository, inverse: &[FileChange]) -> String {
    /// Files named before the rest are only counted.
    const NAMED: usize = 5;

    let mut edited = Vec::new();
    for change in inverse {
        let current = repository.read_file(Path::new(&change.path)).await;
        let what = match (change.change_type, current) {
            (ChangeType::Create, Ok(_)) => "was created again",
            (ChangeType::Modify | ChangeType::Delete, Err(RepoError::FileNotFound(_))) => {
                "was removed"
            }
            (ChangeType::Modify | ChangeType::Delete, Ok(content))
                if (change.old_hash.as_ref())
                    .is_some_and(|left| *left != content_hash(&content)) =>
            {
                "was changed"
            }
            _ => continue,
        };
        edited.push(format!("{} {what}", change.path));
    }
    let more = edited.len().saturating_sub(NAMED);
    edited.truncate(NAMED);
    if more > 0 {
        edited.push(format!("{more} more were too"));
    }
    edited.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn modify(path: &str, from: &[u8], to: &[u8]) -> FileChange {
        FileChange {
            path: path.into(),
            old_hash: Some(koteli_core::repository::content_hash(from)),
            new_content: to.to_vec(),
            change_type: ChangeType::Modify,
        }
    }

    fn delete(path: &str, content: &[u8]) -> FileChange {
        FileChange {
            path: path.into(),
            old_hash: Some(content_hash(content)),
            new_content: Vec::new(),
            change_type: ChangeType::Delete,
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
        assert!(matches!(&error, UndoError::Edited(message) if message.contains("b.txt")));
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
    async fn a_turn_recorded_again_keeps_only_its_latest_record_in_memory_and_on_disk() {
        let root = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("one"), b"1").unwrap();
        std::fs::write(root.path().join("two"), b"2").unwrap();
        let journal = || FileUndoJournal::new(home.path().join("undo"));
        let store = UndoStore::open(journal()).await;
        let delete = |path: &str, content: &[u8]| FileChange {
            path: path.into(),
            old_hash: Some(koteli_core::repository::content_hash(content)),
            new_content: Vec::new(),
            change_type: ChangeType::Delete,
        };
        store
            .record("c", "t1", root.path(), vec![delete("one", b"1")], false)
            .await;
        store
            .record(
                "c",
                "t1",
                root.path(),
                vec![delete("one", b"1"), delete("two", b"2")],
                false,
            )
            .await;
        let kept = journal().load().await;
        assert_eq!(kept.len(), 1, "one record of the turn on disk");
        assert_eq!(kept[0].inverse.len(), 2, "the latest");

        let outcome = UndoStore::open(journal())
            .await
            .undo("c", "t1")
            .await
            .unwrap();
        assert_eq!(outcome.reverted, ["one", "two"]);
        assert!(!root.path().join("two").exists());

        store
            .record("c", "t2", root.path(), vec![create("three", b"")], false)
            .await;
        store
            .record("c", "t2", root.path(), Vec::new(), false)
            .await;
        assert!(
            journal()
                .load()
                .await
                .iter()
                .all(|entry| entry.turn_id != "t2"),
            "a turn that put back all it changed keeps no record"
        );
    }

    #[tokio::test]
    async fn a_daemon_killed_between_two_records_of_a_turn_reopens_with_the_latest() {
        let home = tempfile::tempdir().unwrap();
        let journal = FileUndoJournal::new(home.path().join("undo"));
        for (sequence, path) in [(0, "older"), (1, "newer")] {
            journal
                .save(&UndoEntry {
                    sequence,
                    conversation_id: "c".into(),
                    turn_id: "t1".into(),
                    root: home.path().to_path_buf(),
                    delegated: false,
                    inverse: vec![create(path, b"")],
                    notes: Vec::new(),
                    dates: BTreeMap::new(),
                    made_dirs: Vec::new(),
                })
                .await
                .unwrap();
        }
        let store = UndoStore::open(FileUndoJournal::new(home.path().join("undo"))).await;
        let records = store.state().conversations["c"].clone();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].inverse[0].path, "newer");
        let on_disk = FileUndoJournal::new(home.path().join("undo")).load().await;
        assert_eq!(on_disk.len(), 1, "the older copy is removed");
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

    /// Records the chat commits it is told of.
    #[derive(Default)]
    struct HeardCommits(Mutex<Vec<(String, Vec<String>)>>);

    #[async_trait::async_trait]
    impl koteli_core::snapshot_pins::CommitListener for HeardCommits {
        async fn chat_committed(
            &self,
            session: String,
            files: Vec<koteli_core::snapshot_pins::CommittedFile>,
        ) {
            let paths = files.into_iter().map(|file| file.path).collect();
            self.0.lock().unwrap().push((session, paths));
        }
    }

    #[tokio::test]
    async fn a_pinned_undo_holds_a_running_workers_reads_and_is_noticed() {
        use koteli_core::repository::WorkspaceRepository;
        use koteli_core::snapshot_pins::PinRegistry;
        use koteli_infrastructure::repository::WorkingTreeRepository;

        let project = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(project.path().join("sub")).unwrap();
        std::fs::write(project.path().join("sub/notes.md"), b"turn").unwrap();
        let registry = PinRegistry::new();
        let heard = Arc::new(HeardCommits::default());
        assert!(registry.set_listener(heard.clone()));
        // A task worker reading the project from its root.
        let worker = Arc::new(WorkspaceRepository::new(Arc::new(
            WorkingTreeRepository::new(project.path().to_path_buf()),
        )));
        registry
            .overlays()
            .write()
            .await
            .insert(AgentId::new(), worker.clone());
        let read = |overlay: Arc<WorkspaceRepository>| async move {
            String::from_utf8(overlay.read_file(Path::new("sub/notes.md")).await.unwrap()).unwrap()
        };
        assert_eq!(read(worker.clone()).await, "turn");
        let store = UndoStore::default();
        let turn_root = project.path().join("sub");
        store
            .record(
                "chat-1",
                "t1",
                &turn_root,
                vec![modify("notes.md", b"turn", b"before")],
                false,
            )
            .await;

        let state = tempfile::tempdir().unwrap();
        let outcome = store
            .undo_with_base("chat-1", "t1", |root| {
                assert_eq!(root, turn_root);
                Ok(UndoBase {
                    pins: Some(ChatPins {
                        registry,
                        session: "chat-1".into(),
                        prefix: PathBuf::from("sub"),
                        conflicts: None,
                    }),
                    store_dir: Some(state.path().join("store")),
                    staging_root: Some(project.path().to_path_buf()),
                    working_tree: false,
                })
            })
            .await
            .unwrap();
        assert!(!project.path().join("sub/.koteli").exists());
        assert!(!project.path().join(".koteli").exists());
        assert!(state.path().join("store/commits.jsonl").is_file());

        assert_eq!(outcome.reverted, ["notes.md"]);
        assert_eq!(
            std::fs::read(project.path().join("sub/notes.md")).unwrap(),
            b"before"
        );
        assert_eq!(read(worker.clone()).await, "turn", "pinned for the turn");
        assert_eq!(worker.advance().unwrap().read, ["sub/notes.md"]);
        assert_eq!(read(worker).await, "before");
        assert_eq!(
            *heard.0.lock().unwrap(),
            [("chat-1".to_string(), vec!["sub/notes.md".to_string()])]
        );
    }

    /// I-098 S7 (F3): `/undo` of a turn in place names what it could not
    /// take back, kept across a restart; a record of notes alone is kept, and
    /// a turn that only ran a command keeps none.
    #[tokio::test]
    async fn an_undo_in_place_names_what_it_could_not_take_back() {
        let root = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("a.txt"), b"turn").unwrap();
        let journal = || FileUndoJournal::new(home.path().join("undo"));
        let store = UndoStore::open(journal()).await;
        let untaken = "what its commands changed, as git is not on the PATH";
        store
            .record_in_place(
                "c",
                "t1",
                root.path(),
                LedgerUndo {
                    inverse: vec![modify("a.txt", b"turn", b"before")],
                    untaken: vec![untaken.into()],
                    ran_command: true,
                    ..LedgerUndo::default()
                },
                false,
            )
            .await;
        store
            .record_in_place(
                "c",
                "t2",
                root.path(),
                LedgerUndo {
                    inverse: Vec::new(),
                    untaken: vec![untaken.into()],
                    ran_command: true,
                    ..LedgerUndo::default()
                },
                false,
            )
            .await;
        store
            .record_in_place(
                "c",
                "t3",
                root.path(),
                LedgerUndo {
                    ran_command: true,
                    ..LedgerUndo::default()
                },
                false,
            )
            .await;

        let reopened = UndoStore::open(journal()).await;
        assert_eq!(
            reopened.undo("c", "t3").await.unwrap(),
            UndoOutcome::default(),
            "a turn that only ran a command keeps no record"
        );
        let second = reopened.undo("c", "t2").await.unwrap();
        assert!(second.reverted.is_empty());
        assert_eq!(second.not_taken_back, [untaken, HIDDEN_UNTAKEN]);
        let first = reopened.undo("c", "t1").await.unwrap();
        assert_eq!(first.reverted, ["a.txt"]);
        assert_eq!(first.not_taken_back, [untaken, HIDDEN_UNTAKEN]);
        assert_eq!(std::fs::read(root.path().join("a.txt")).unwrap(), b"before");
    }

    /// T-509: a turn that sorted files into new folders left the folders
    /// behind, empty, when it was taken back.
    #[tokio::test]
    async fn an_undo_removes_the_folders_the_turn_made_if_they_are_empty() {
        let root = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        for dir in ["2026/may", "2026/june", "mine"] {
            std::fs::create_dir_all(root.path().join(dir)).unwrap();
        }
        std::fs::write(root.path().join("2026/may/photo.jpg"), b"photo").unwrap();
        // Saved there by the user after the turn.
        std::fs::write(root.path().join("2026/june/note.txt"), b"note").unwrap();
        let journal = || FileUndoJournal::new(home.path().join("undo"));
        let store = UndoStore::open(journal()).await;
        store
            .record_in_place(
                "c",
                "t1",
                root.path(),
                LedgerUndo {
                    inverse: vec![
                        delete("2026/may/photo.jpg", b"photo"),
                        create("photo.jpg", b"photo"),
                    ],
                    made_dirs: ["2026/may", "2026/june", "2026", "gone", "../outside"]
                        .map(PathBuf::from)
                        .to_vec(),
                    ..LedgerUndo::default()
                },
                false,
            )
            .await;

        // After a daemon restart, too (T-511).
        let undone = UndoStore::open(journal())
            .await
            .undo_with_base("c", "t1", |_| {
                Ok(UndoBase {
                    working_tree: true,
                    ..UndoBase::default()
                })
            })
            .await
            .unwrap();

        assert_eq!(undone.reverted, ["2026/may/photo.jpg", "photo.jpg"]);
        assert!(root.path().join("photo.jpg").is_file());
        assert!(!root.path().join("2026/may").exists(), "left empty");
        assert!(
            root.path().join("2026/june/note.txt").is_file(),
            "the user's"
        );
        assert!(root.path().join("mine").is_dir(), "not the turn's");
    }

    /// T-511: a restored file has the date it had before the turn, also
    /// after a daemon restart, but in a git repository, where a build since
    /// would take it for built.
    #[tokio::test]
    async fn an_undo_restores_the_files_dates_outside_a_git_repository() {
        let old = std::time::UNIX_EPOCH + std::time::Duration::new(1_000_000_000, 5);
        for git in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let home = tempfile::tempdir().unwrap();
            for name in ["edited.txt", "mine.txt"] {
                std::fs::write(root.path().join(name), b"turn").unwrap();
            }
            let journal = || FileUndoJournal::new(home.path().join("undo"));
            let dates = ["edited.txt", "gone.txt", "../outside.txt"].map(|name| (name.into(), old));
            UndoStore::open(journal())
                .await
                .record_in_place(
                    "c",
                    "t1",
                    root.path(),
                    LedgerUndo {
                        inverse: vec![
                            modify("edited.txt", b"turn", b"before"),
                            create("gone.txt", b"was here"),
                        ],
                        dates: BTreeMap::from(dates),
                        ..LedgerUndo::default()
                    },
                    false,
                )
                .await;
            if git {
                std::fs::create_dir(root.path().join(".git")).unwrap();
            }

            UndoStore::open(journal())
                .await
                .undo_with_base("c", "t1", |_| {
                    Ok(UndoBase {
                        working_tree: true,
                        ..UndoBase::default()
                    })
                })
                .await
                .unwrap();

            let date = |name: &str| {
                let meta = std::fs::metadata(root.path().join(name)).unwrap();
                meta.modified().unwrap()
            };
            for name in ["edited.txt", "gone.txt"] {
                assert_eq!(date(name) == old, !git, "{name}, git: {git}");
            }
            assert!(date("mine.txt") > old, "not the turn's");
        }
    }

    /// I-098 S7 (F2): a daemon whose turns write in place takes a turn back
    /// in the working tree, copying nothing into a store.
    #[tokio::test]
    async fn an_undo_in_the_working_tree_stores_nothing() {
        let project = tempfile::tempdir().unwrap();
        std::fs::write(project.path().join("a.txt"), b"turn").unwrap();
        std::fs::create_dir_all(project.path().join("target/debug")).unwrap();
        let built: Vec<u8> = (0..4 * 1024 * 1024u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(project.path().join("target/debug/built"), &built).unwrap();
        let store = UndoStore::default();
        store
            .record(
                "c",
                "t1",
                project.path(),
                vec![
                    modify("a.txt", b"turn", b"before"),
                    create("gone.txt", b"was here"),
                ],
                false,
            )
            .await;
        let state = tempfile::tempdir().unwrap();
        let outcome = store
            .undo_with_base("c", "t1", |_| {
                Ok(UndoBase {
                    pins: None,
                    store_dir: Some(state.path().join("store")),
                    staging_root: Some(project.path().to_path_buf()),
                    working_tree: true,
                })
            })
            .await
            .unwrap();

        assert_eq!(outcome.reverted, ["a.txt", "gone.txt"]);
        assert_eq!(
            std::fs::read(project.path().join("a.txt")).unwrap(),
            b"before"
        );
        assert_eq!(
            std::fs::read(project.path().join("gone.txt")).unwrap(),
            b"was here"
        );
        assert!(
            !state.path().join("store").exists(),
            "nothing of the project was copied into a store"
        );
        assert!(!project.path().join(".koteli").exists());
    }

    /// The working tree's undo refuses, writing nothing, when a file changed
    /// after the turn, as the store's does.
    #[tokio::test]
    async fn an_undo_in_the_working_tree_over_a_later_edit_writes_nothing() {
        let project = tempfile::tempdir().unwrap();
        std::fs::write(project.path().join("a.txt"), b"turn").unwrap();
        std::fs::write(project.path().join("b.txt"), b"the user's").unwrap();
        let store = UndoStore::default();
        store
            .record(
                "c",
                "t1",
                project.path(),
                vec![
                    modify("a.txt", b"turn", b"before"),
                    modify("b.txt", b"turn", b"before"),
                ],
                false,
            )
            .await;
        let refused = store
            .undo_with_base("c", "t1", |_| {
                Ok(UndoBase {
                    working_tree: true,
                    ..UndoBase::default()
                })
            })
            .await;

        assert_eq!(refused, Err(UndoError::Edited("b.txt was changed".into())));
        assert_eq!(
            std::fs::read(project.path().join("a.txt")).unwrap(),
            b"turn"
        );
        assert_eq!(
            std::fs::read(project.path().join("b.txt")).unwrap(),
            b"the user's"
        );
    }

    /// T-501, live: a refused undo named the first file by two hashes of 64
    /// digits. It says of every file what happened to it.
    #[tokio::test]
    async fn a_refused_undo_says_what_happened_to_each_file() {
        for working_tree in [false, true] {
            let project = tempfile::tempdir().unwrap();
            let write = |path: &str, text: &str| {
                std::fs::write(project.path().join(path), text).unwrap();
            };
            write("kept.txt", "turn");
            write("edited.txt", "the user's");
            write("back.txt", "the user's");
            let store = UndoStore::default();
            store
                .record(
                    "c",
                    "t1",
                    project.path(),
                    vec![
                        modify("kept.txt", b"turn", b"before"),
                        modify("edited.txt", b"turn", b"before"),
                        modify("gone.txt", b"turn", b"before"),
                        create("back.txt", b"before"),
                    ],
                    false,
                )
                .await;
            let undo = || {
                store.undo_with_base("c", "t1", |_| {
                    Ok(UndoBase {
                        working_tree,
                        ..UndoBase::default()
                    })
                })
            };

            let refused = undo().await.unwrap_err();
            assert_eq!(
                refused.to_string(),
                "edited.txt was changed, gone.txt was removed, back.txt was created again \
                 after the turn; take that back to undo the turn",
                "in the working tree: {working_tree}"
            );

            // Taken back, as the message says, the undo goes through.
            write("edited.txt", "turn");
            write("gone.txt", "turn");
            std::fs::remove_file(project.path().join("back.txt")).unwrap();
            assert_eq!(undo().await.unwrap().reverted.len(), 4);
        }
    }
}
