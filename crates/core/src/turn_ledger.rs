//! What a chat turn that writes in place changed (ADR-0025 Decisions 2 and
//! 3): each file's content before the turn's first change to it and after
//! its last, so `/undo` can take the turn back once its writes are on disk.
//!
//! WHY a ledger and no overlay: the turn's writes land as they are made, as
//! every reference harness writes; what made the overlay worth keeping was
//! the undo it carried, and the ledger carries the same inverse.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;

use async_trait::async_trait;
use koteli_shared::error::RepoError;
use koteli_shared::event::{ChangeProposal, ChangeType, FileChange, RepoSnapshot};
use koteli_shared::id::{CommitId, ProposalId, SnapshotId};

use crate::repository::{Repository, content_hash};

/// Told of what takes the turn back each time the turn changed a file, so it
/// survives a daemon killed before the turn ends.
#[async_trait]
pub trait LedgerSink: Send + Sync {
    async fn changed(&self, undo: LedgerUndo);
}

/// What takes a turn back as it stands, and what it cannot.
#[derive(Debug, Clone, Default)]
pub struct LedgerUndo {
    /// The changes that take the turn back ([`TurnLedger::inverse`]).
    pub inverse: Vec<FileChange>,
    /// What `/undo` cannot take back, each said once, in the order noted
    /// (ADR-0025 Decision 3's limits, I-098 S7).
    pub untaken: Vec<String>,
    /// The turn ran a command in the project, which may have changed files
    /// no snapshot holds (those `.gitignore` or the agent policy hides).
    pub ran_command: bool,
    /// The directories the turn made, project-relative, each before the one
    /// it lies in, so taking the turn back can remove those left empty.
    pub made_dirs: Vec<PathBuf>,
    /// The date each file the inverse writes had before the turn, by its
    /// path there, as far as it is known (T-511).
    pub dates: BTreeMap<String, SystemTime>,
}

/// Tells a project file's modification date by its project-relative path.
pub type FileDate = dyn Fn(&Path) -> Option<SystemTime> + Send + Sync;

#[derive(Debug, Clone)]
struct Entry {
    before: Option<Vec<u8>>,
    /// The date the file had with `before`.
    dated: Option<SystemTime>,
    after: Option<Vec<u8>>,
}

/// One turn's changes to its project's files, by turn-relative path.
#[derive(Default)]
pub struct TurnLedger {
    entries: Mutex<BTreeMap<String, Entry>>,
    /// INVARIANT: held by each write and command while it changes the
    /// project, so a command's before and after snapshots hold only its own
    /// changes, never another's made at the same time in this turn.
    changing: tokio::sync::Mutex<()>,
    sink: OnceLock<Arc<dyn LedgerSink>>,
    /// What `/undo` cannot take back, each once, in the order noted.
    untaken: Mutex<Vec<String>>,
    /// Whether the turn ran a command in the project.
    ran_command: AtomicBool,
    /// The directories the turn made.
    made_dirs: Mutex<BTreeSet<PathBuf>>,
    /// Asked for a file's date before a write; `None`: dates are not kept.
    file_date: Option<Arc<FileDate>>,
    /// INVARIANT: held while an inverse is taken and handed on, so the sink
    /// is told the inverses in the order they were taken and the last one
    /// it keeps is the newest.
    flushing: tokio::sync::Mutex<()>,
}

impl std::fmt::Debug for TurnLedger {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TurnLedger")
            .field("paths", &self.paths())
            .finish_non_exhaustive()
    }
}

impl TurnLedger {
    pub fn new() -> Self {
        Self::default()
    }

    /// A ledger that keeps the date each file had, as `file_date` tells it.
    pub fn with_file_dates(file_date: Arc<FileDate>) -> Self {
        Self {
            file_date: Some(file_date),
            ..Self::default()
        }
    }

    /// The date of the file at `path` now, when this ledger keeps dates.
    pub fn date_of(&self, path: &Path) -> Option<SystemTime> {
        self.file_date.as_ref().and_then(|date| date(path))
    }

    /// Tell `sink` of the inverse after each change from now on. Only the
    /// first sink is kept: returns `false` when one was already set.
    pub fn set_sink(&self, sink: Arc<dyn LedgerSink>) -> bool {
        self.sink.set(sink).is_ok()
    }

    /// Hold while changing the project; see the field's invariant.
    pub async fn hold(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.changing.lock().await
    }

    /// `path` went from `before` to `after` (`None`: no file). The first
    /// `before` of a path is kept, the last `after`.
    pub fn record(&self, path: &Path, before: Option<Vec<u8>>, after: Option<Vec<u8>>) {
        self.record_dated(path, before, None, after);
    }

    /// [`Self::record`], with the date the file had with `before`.
    pub fn record_dated(
        &self,
        path: &Path,
        before: Option<Vec<u8>>,
        dated: Option<SystemTime>,
        after: Option<Vec<u8>>,
    ) {
        let key = path.to_string_lossy().replace('\\', "/");
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        entries
            .entry(key)
            .and_modify(|entry| entry.after = after.clone())
            .or_insert(Entry {
                before,
                dated,
                after,
            });
    }

    /// Note what `/undo` cannot take back; a note already made is not
    /// repeated.
    pub fn note_untaken(&self, note: impl Into<String>) {
        let note = note.into();
        let mut untaken = self
            .untaken
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !untaken.contains(&note) {
            untaken.push(note);
        }
    }

    /// Note that the turn ran a command in the project.
    pub fn note_command(&self) {
        self.ran_command.store(true, Ordering::Relaxed);
    }

    /// Note directories the turn made, project-relative.
    pub fn note_made_dirs(&self, dirs: impl IntoIterator<Item = PathBuf>) {
        self.made_dirs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .extend(dirs);
    }

    /// What takes the turn back as it stands, and what it cannot.
    pub fn undo(&self) -> LedgerUndo {
        LedgerUndo {
            inverse: self.inverse(),
            untaken: self
                .untaken
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone(),
            ran_command: self.ran_command.load(Ordering::Relaxed),
            // WHY from the last: a path sorts after each directory it lies in.
            made_dirs: self
                .made_dirs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .iter()
                .rev()
                .cloned()
                .collect(),
            dates: self.dates(),
        }
    }

    /// The dates of the files the inverse writes.
    fn dates(&self) -> BTreeMap<String, SystemTime> {
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .filter(|(_, entry)| entry.before.is_some() && entry.before != entry.after)
            .filter_map(|(path, entry)| Some((path.clone(), entry.dated?)))
            .collect()
    }

    /// The paths this turn changed, sorted.
    pub fn paths(&self) -> Vec<String> {
        let entries = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        entries
            .iter()
            .filter(|(_, entry)| entry.before != entry.after)
            .map(|(path, _)| path.clone())
            .collect()
    }

    /// The changes that take the turn back, each carrying the hash of what
    /// the turn left (`old_hash`), so an undo over a file changed since is
    /// refused, as the overlay's inverse is.
    pub fn inverse(&self) -> Vec<FileChange> {
        let entries = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        entries
            .iter()
            .filter_map(|(path, entry)| match (&entry.before, &entry.after) {
                (before, after) if before == after => None,
                (None, Some(after)) => Some(FileChange {
                    path: path.clone(),
                    old_hash: Some(content_hash(after)),
                    new_content: Vec::new(),
                    change_type: ChangeType::Delete,
                }),
                (Some(before), Some(after)) => Some(FileChange {
                    path: path.clone(),
                    old_hash: Some(content_hash(after)),
                    new_content: before.clone(),
                    change_type: ChangeType::Modify,
                }),
                (Some(before), None) => Some(FileChange {
                    path: path.clone(),
                    old_hash: None,
                    new_content: before.clone(),
                    change_type: ChangeType::Create,
                }),
                (None, None) => None,
            })
            .collect()
    }

    /// Hand the sink, if any, what takes the turn back as it stands now.
    pub async fn flush(&self) {
        if let Some(sink) = self.sink.get() {
            let _flushing = self.flushing.lock().await;
            sink.changed(self.undo()).await;
        }
    }
}

/// A repository whose writes land on `inner` at once, each recorded in the
/// turn's ledger: the file tools' repository of a turn that writes in place.
pub struct LedgerRepository {
    inner: Arc<dyn Repository>,
    ledger: Arc<TurnLedger>,
}

impl LedgerRepository {
    pub fn new(inner: Arc<dyn Repository>, ledger: Arc<TurnLedger>) -> Self {
        Self { inner, ledger }
    }
}

#[async_trait]
impl Repository for LedgerRepository {
    async fn read_file(&self, path: &Path) -> Result<Vec<u8>, RepoError> {
        self.inner.read_file(path).await
    }
    async fn file_len(&self, path: &Path) -> Result<Option<u64>, RepoError> {
        self.inner.file_len(path).await
    }

    async fn write_file(&self, path: &Path, content: &[u8]) -> Result<(), RepoError> {
        {
            let _changing = self.ledger.hold().await;
            let before = match self.inner.read_file(path).await {
                Ok(bytes) => Some(bytes),
                Err(RepoError::FileNotFound(_)) => None,
                Err(error) => return Err(error),
            };
            let mut made = Vec::new();
            for dir in path.ancestors().skip(1) {
                if dir.as_os_str().is_empty() || self.inner.exists(dir).await? {
                    break;
                }
                made.push(dir.to_path_buf());
            }
            let dated = self.ledger.date_of(path);
            self.inner.write_file(path, content).await?;
            self.ledger
                .record_dated(path, before, dated, Some(content.to_vec()));
            self.ledger.note_made_dirs(made);
        }
        self.ledger.flush().await;
        Ok(())
    }

    async fn snapshot(&self, scope: &[PathBuf]) -> Result<RepoSnapshot, RepoError> {
        self.inner.snapshot(scope).await
    }

    async fn empty_snapshot(&self) -> Result<RepoSnapshot, RepoError> {
        self.inner.empty_snapshot().await
    }

    async fn propose_change(&self, proposal: ChangeProposal) -> Result<(), RepoError> {
        self.inner.propose_change(proposal).await
    }

    async fn commit(&self, proposal_id: ProposalId) -> Result<CommitId, RepoError> {
        self.inner.commit(proposal_id).await
    }

    async fn rollback(&self, snapshot: RepoSnapshot) -> Result<(), RepoError> {
        self.inner.rollback(snapshot).await
    }

    async fn exists(&self, path: &Path) -> Result<bool, RepoError> {
        self.inner.exists(path).await
    }

    async fn glob(&self, pattern: &str) -> Result<Vec<PathBuf>, RepoError> {
        self.inner.glob(pattern).await
    }

    async fn diff(&self, from: &SnapshotId, to: &SnapshotId) -> Result<Vec<FileChange>, RepoError> {
        self.inner.diff(from, to).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(change: &FileChange) -> (&str, ChangeType, Option<&str>, &[u8]) {
        (
            change.path.as_str(),
            change.change_type,
            change.old_hash.as_deref(),
            change.new_content.as_slice(),
        )
    }

    #[test]
    fn the_inverse_restores_each_files_first_content_over_its_last() {
        let ledger = TurnLedger::new();
        ledger.record(
            Path::new("edited.rs"),
            Some(b"one".to_vec()),
            Some(b"two".to_vec()),
        );
        ledger.record(
            Path::new("edited.rs"),
            Some(b"two".to_vec()),
            Some(b"three".to_vec()),
        );
        ledger.record(Path::new("made.rs"), None, Some(b"new".to_vec()));
        ledger.record(Path::new("gone.rs"), Some(b"old".to_vec()), None);
        ledger.record(
            Path::new("back.rs"),
            Some(b"same".to_vec()),
            Some(b"other".to_vec()),
        );
        ledger.record(
            Path::new("back.rs"),
            Some(b"other".to_vec()),
            Some(b"same".to_vec()),
        );
        ledger.record(Path::new("brief.rs"), None, Some(b"x".to_vec()));
        ledger.record(Path::new("brief.rs"), Some(b"x".to_vec()), None);

        let inverse = ledger.inverse();
        let three = content_hash(b"three");
        let new = content_hash(b"new");
        assert_eq!(
            inverse.iter().map(change).collect::<Vec<_>>(),
            [
                (
                    "edited.rs",
                    ChangeType::Modify,
                    Some(three.as_str()),
                    &b"one"[..]
                ),
                ("gone.rs", ChangeType::Create, None, &b"old"[..]),
                ("made.rs", ChangeType::Delete, Some(new.as_str()), &b""[..]),
            ]
        );
        assert_eq!(ledger.paths(), ["edited.rs", "gone.rs", "made.rs"]);
    }

    /// T-511: the date kept is the one from before the turn's first change,
    /// and only for a file the inverse writes.
    #[tokio::test]
    async fn the_undo_holds_the_date_each_file_had_before_the_turn() {
        use std::sync::atomic::AtomicU64;
        use std::time::{Duration, UNIX_EPOCH};
        let clock = AtomicU64::new(1);
        let ledger = Arc::new(TurnLedger::with_file_dates(Arc::new(move |_| {
            Some(UNIX_EPOCH + Duration::from_secs(clock.fetch_add(1, Ordering::Relaxed)))
        })));
        let files = Arc::new(Files::default());
        files.write_file(Path::new("a.txt"), b"one").await.unwrap();
        let repository = LedgerRepository::new(files, ledger.clone());
        for (path, content) in [("a.txt", "two"), ("a.txt", "three"), ("made.txt", "new")] {
            repository
                .write_file(Path::new(path), content.as_bytes())
                .await
                .unwrap();
        }
        let later = UNIX_EPOCH + Duration::from_secs(99);
        ledger.record_dated(
            Path::new("a.txt"),
            Some(b"three".to_vec()),
            Some(later),
            None,
        );
        ledger.record_dated(
            Path::new("gone.txt"),
            Some(b"x".to_vec()),
            Some(later),
            None,
        );
        ledger.record(Path::new("undated.txt"), Some(b"x".to_vec()), None);

        assert_eq!(
            ledger.undo().dates,
            BTreeMap::from([
                ("a.txt".to_owned(), UNIX_EPOCH + Duration::from_secs(1)),
                ("gone.txt".to_owned(), later),
            ])
        );
    }

    #[test]
    fn a_turn_that_changed_nothing_has_no_inverse() {
        assert!(TurnLedger::new().inverse().is_empty());
    }

    /// A repository of files in memory, enough for writes and reads.
    #[derive(Default)]
    struct Files(Mutex<BTreeMap<PathBuf, Vec<u8>>>);

    #[async_trait]
    impl Repository for Files {
        async fn read_file(&self, path: &Path) -> Result<Vec<u8>, RepoError> {
            self.0
                .lock()
                .unwrap()
                .get(path)
                .cloned()
                .ok_or_else(|| RepoError::FileNotFound(path.to_path_buf()))
        }
        async fn file_len(&self, path: &Path) -> Result<Option<u64>, RepoError> {
            Ok(self.0.lock().unwrap().get(path).map(|c| c.len() as u64))
        }
        async fn write_file(&self, path: &Path, content: &[u8]) -> Result<(), RepoError> {
            self.0
                .lock()
                .unwrap()
                .insert(path.to_path_buf(), content.to_vec());
            Ok(())
        }
        async fn snapshot(&self, _: &[PathBuf]) -> Result<RepoSnapshot, RepoError> {
            unimplemented!("not used by these tests")
        }
        async fn propose_change(&self, _: ChangeProposal) -> Result<(), RepoError> {
            unimplemented!("not used by these tests")
        }
        async fn commit(&self, _: ProposalId) -> Result<CommitId, RepoError> {
            unimplemented!("not used by these tests")
        }
        async fn rollback(&self, _: RepoSnapshot) -> Result<(), RepoError> {
            unimplemented!("not used by these tests")
        }
        async fn exists(&self, path: &Path) -> Result<bool, RepoError> {
            // A file, or a directory some file lies in.
            Ok(self
                .0
                .lock()
                .unwrap()
                .keys()
                .any(|key| key.starts_with(path)))
        }
        async fn glob(&self, _: &str) -> Result<Vec<PathBuf>, RepoError> {
            Ok(self.0.lock().unwrap().keys().cloned().collect())
        }
        async fn diff(&self, _: &SnapshotId, _: &SnapshotId) -> Result<Vec<FileChange>, RepoError> {
            unimplemented!("not used by these tests")
        }
    }

    /// Keeps each inverse it is handed.
    #[derive(Default)]
    struct Kept(Mutex<Vec<Vec<FileChange>>>);

    #[async_trait]
    impl LedgerSink for Kept {
        async fn changed(&self, undo: LedgerUndo) {
            self.0.lock().unwrap().push(undo.inverse);
        }
    }

    #[test]
    fn what_undo_cannot_take_back_is_noted_once_in_order() {
        let ledger = TurnLedger::new();
        let none = ledger.undo();
        assert!(none.untaken.is_empty() && !none.ran_command && none.inverse.is_empty());
        ledger.note_untaken("second");
        ledger.note_untaken("first");
        ledger.note_untaken("second");
        ledger.note_command();
        let undo = ledger.undo();
        assert_eq!(undo.untaken, ["second", "first"]);
        assert!(undo.ran_command);
        assert!(undo.inverse.is_empty());
    }

    /// I-099 S3: a size passes through, as a read does.
    #[tokio::test]
    async fn a_size_is_told_through_the_ledger_repository() {
        let files = Arc::new(Files::default());
        files
            .write_file(Path::new("a.txt"), b"hello")
            .await
            .unwrap();
        let repository = LedgerRepository::new(files, Arc::new(TurnLedger::new()));

        assert_eq!(
            repository.file_len(Path::new("a.txt")).await.unwrap(),
            Some(5)
        );
    }

    #[tokio::test]
    async fn a_write_lands_at_once_and_its_inverse_is_handed_on() {
        let files = Arc::new(Files::default());
        files
            .write_file(Path::new("a.rs"), b"before")
            .await
            .unwrap();
        let ledger = Arc::new(TurnLedger::new());
        let kept = Arc::new(Kept::default());
        assert!(ledger.set_sink(kept.clone()));
        let repository = LedgerRepository::new(files.clone(), ledger.clone());

        repository
            .write_file(Path::new("a.rs"), b"after")
            .await
            .unwrap();
        repository
            .write_file(Path::new("b.rs"), b"new")
            .await
            .unwrap();

        assert_eq!(files.read_file(Path::new("a.rs")).await.unwrap(), b"after");
        let handed = kept.0.lock().unwrap().clone();
        assert_eq!(handed.len(), 2, "one inverse after each write");
        assert_eq!(handed[0].len(), 1);
        let last: Vec<_> = handed[1].iter().map(change).collect();
        let now = ledger.inverse();
        assert_eq!(last, now.iter().map(change).collect::<Vec<_>>());
        assert_eq!(ledger.paths(), ["a.rs", "b.rs"]);
    }

    /// T-509: a write that made its directories left them behind, empty,
    /// when the turn was taken back.
    #[tokio::test]
    async fn the_directories_a_write_makes_are_noted_innermost_first() {
        let files = Arc::new(Files::default());
        files
            .write_file(Path::new("old/a.txt"), b"a")
            .await
            .unwrap();
        let ledger = Arc::new(TurnLedger::new());
        let repository = LedgerRepository::new(files, ledger.clone());

        for path in ["b.txt", "old/b.txt", "old/new/deep/c.txt", "old/new/d.txt"] {
            repository.write_file(Path::new(path), b"x").await.unwrap();
        }

        assert_eq!(
            ledger.undo().made_dirs,
            [PathBuf::from("old/new/deep"), PathBuf::from("old/new")]
        );
    }
}
