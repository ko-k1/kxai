//! Stable snapshot reads for task workers: before a commit writes, the
//! versions it replaces are pinned into every running task worker's
//! overlay, so a worker's reads stay on one version until its next model
//! turn ([`WorkspaceRepository::advance`]).
//!
//! WHY a wrapper around the shared repository: every task commit passes
//! through it, and it can read what a file holds before the write. Chat
//! turns commit through repositories of their own and are not covered;
//! neither are edits made outside the daemon. `reads_unchanged` still
//! guards both.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use koteli_shared::error::RepoError;
use koteli_shared::event::{ChangeProposal, FileChange, RepoSnapshot};
use koteli_shared::id::{AgentId, CommitId, ProposalId, SnapshotId};
use tokio::sync::RwLock;

use crate::repository::{Repository, WorkspaceRepository};

/// The overlays of running task workers, by agent: the ones a commit pins
/// its replaced versions into.
pub type PinnedOverlays = Arc<RwLock<HashMap<AgentId, Arc<WorkspaceRepository>>>>;

/// Which overlays a commit pins into; shared by [`PinningRepository`] and
/// the runtime, which registers each task worker's overlay while it runs.
pub struct PinRegistry {
    overlays: PinnedOverlays,
    next_commit: AtomicU64,
    /// Held across a commit's pinning and writing.
    ///
    /// WHY: two commits pinning and writing interleaved could pin a version
    /// the other already replaced; commits are rare and short.
    commits: tokio::sync::Mutex<()>,
}

impl Default for PinRegistry {
    fn default() -> Self {
        Self {
            overlays: Arc::new(RwLock::new(HashMap::new())),
            next_commit: AtomicU64::new(1),
            commits: tokio::sync::Mutex::new(()),
        }
    }
}

impl PinRegistry {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// The overlay map itself, for the runtime to register and remove
    /// overlays in.
    pub fn overlays(&self) -> PinnedOverlays {
        self.overlays.clone()
    }

    /// Pin each of `versions` into every registered overlay under a new
    /// commit number, which it returns.
    async fn pin(&self, versions: &[(PathBuf, Option<Arc<[u8]>>)]) -> u64 {
        let commit = self.next_commit.fetch_add(1, Ordering::Relaxed);
        for (agent, overlay) in self.overlays.read().await.iter() {
            for (path, content) in versions {
                if let Err(error) = overlay.pin(commit, path, content.clone()) {
                    tracing::warn!(%agent, path = %path.display(), "pin failed: {error}");
                }
            }
        }
        commit
    }

    async fn unpin(&self, commit: u64) {
        for (agent, overlay) in self.overlays.read().await.iter() {
            if let Err(error) = overlay.unpin(commit) {
                tracing::warn!(%agent, "unpin failed: {error}");
            }
        }
    }
}

/// The shared repository, pinning what each commit replaces into the
/// registry's overlays before it writes.
pub struct PinningRepository {
    inner: Arc<dyn Repository>,
    registry: Arc<PinRegistry>,
    /// The paths of each proposal not yet committed.
    proposals: Mutex<HashMap<ProposalId, Vec<PathBuf>>>,
}

impl PinningRepository {
    pub fn new(inner: Arc<dyn Repository>, registry: Arc<PinRegistry>) -> Self {
        Self {
            inner,
            registry,
            proposals: Mutex::new(HashMap::new()),
        }
    }

    /// What each of `paths` holds now: its bytes, or `None` when it does
    /// not exist. A path that cannot be read is left out, so it is not
    /// pinned.
    async fn current_versions(&self, paths: &[PathBuf]) -> Vec<(PathBuf, Option<Arc<[u8]>>)> {
        let mut versions = Vec::with_capacity(paths.len());
        for path in paths {
            match self.inner.read_file(path).await {
                Ok(content) => versions.push((path.clone(), Some(Arc::from(content)))),
                Err(RepoError::FileNotFound(_)) => versions.push((path.clone(), None)),
                Err(error) => {
                    tracing::warn!(path = %path.display(), "not pinned, unreadable: {error}");
                }
            }
        }
        versions
    }
}

fn lock_error<T>(what: &'static str) -> impl Fn(std::sync::PoisonError<T>) -> RepoError {
    move |_| RepoError::LockPoisoned(format!("pinning repository {what} lock poisoned"))
}

#[async_trait]
impl Repository for PinningRepository {
    async fn read_file(&self, path: &Path) -> Result<Vec<u8>, RepoError> {
        self.inner.read_file(path).await
    }

    async fn write_file(&self, path: &Path, content: &[u8]) -> Result<(), RepoError> {
        self.inner.write_file(path, content).await
    }

    async fn snapshot(&self, scope: &[PathBuf]) -> Result<RepoSnapshot, RepoError> {
        self.inner.snapshot(scope).await
    }

    async fn empty_snapshot(&self) -> Result<RepoSnapshot, RepoError> {
        self.inner.empty_snapshot().await
    }

    async fn propose_change(&self, proposal: ChangeProposal) -> Result<(), RepoError> {
        let id = proposal.id;
        let paths = proposal
            .changes
            .iter()
            .map(|change| PathBuf::from(&change.path))
            .collect();
        self.inner.propose_change(proposal).await?;
        self.proposals
            .lock()
            .map_err(lock_error("proposal"))?
            .insert(id, paths);
        Ok(())
    }

    async fn commit(&self, proposal_id: ProposalId) -> Result<CommitId, RepoError> {
        let _commits = self.registry.commits.lock().await;
        let paths = self
            .proposals
            .lock()
            .map_err(lock_error("proposal"))?
            .remove(&proposal_id)
            .unwrap_or_default();
        let versions = self.current_versions(&paths).await;
        let commit = self.registry.pin(&versions).await;
        let result = self.inner.commit(proposal_id).await;
        if result.is_err() {
            self.registry.unpin(commit).await;
        }
        result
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
    use std::collections::{BTreeMap, HashMap};
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};

    use async_trait::async_trait;
    use koteli_shared::error::RepoError;
    use koteli_shared::event::{ChangeProposal, ChangeType, FileChange, RepoSnapshot};
    use koteli_shared::id::{AgentId, CommitId, ProposalId, SnapshotId, TaskId};

    use super::{PinRegistry, PinningRepository};
    use crate::repository::{PIN_BYTES_CAP, Repository, WorkspaceRepository, content_hash};

    /// Files in memory; a commit applies its proposal unless a change's
    /// `old_hash` no longer matches.
    #[derive(Default)]
    struct Files {
        files: Mutex<BTreeMap<PathBuf, Vec<u8>>>,
        proposals: Mutex<HashMap<ProposalId, ChangeProposal>>,
    }

    impl Files {
        fn with(files: &[(&str, &str)]) -> Arc<Self> {
            let repo = Self::default();
            for (path, content) in files {
                repo.files
                    .lock()
                    .unwrap()
                    .insert(PathBuf::from(path), content.as_bytes().to_vec());
            }
            Arc::new(repo)
        }
    }

    #[async_trait]
    impl Repository for Files {
        async fn read_file(&self, path: &Path) -> Result<Vec<u8>, RepoError> {
            self.files
                .lock()
                .unwrap()
                .get(path)
                .cloned()
                .ok_or_else(|| RepoError::FileNotFound(path.to_path_buf()))
        }
        async fn write_file(&self, path: &Path, content: &[u8]) -> Result<(), RepoError> {
            self.files
                .lock()
                .unwrap()
                .insert(path.to_path_buf(), content.to_vec());
            Ok(())
        }
        async fn snapshot(&self, _scope: &[PathBuf]) -> Result<RepoSnapshot, RepoError> {
            Ok(RepoSnapshot {
                id: SnapshotId::new(),
                parent: None,
                files: HashMap::new(),
            })
        }
        async fn propose_change(&self, proposal: ChangeProposal) -> Result<(), RepoError> {
            self.proposals.lock().unwrap().insert(proposal.id, proposal);
            Ok(())
        }
        async fn commit(&self, proposal_id: ProposalId) -> Result<CommitId, RepoError> {
            let proposal = self
                .proposals
                .lock()
                .unwrap()
                .remove(&proposal_id)
                .ok_or(RepoError::ProposalNotFound(proposal_id))?;
            let mut files = self.files.lock().unwrap();
            for change in &proposal.changes {
                let path = PathBuf::from(&change.path);
                let current = files.get(&path).map(|content| content_hash(content));
                if current != change.old_hash {
                    return Err(RepoError::MergeConflict {
                        path,
                        details: "moved on".into(),
                    });
                }
            }
            for change in proposal.changes {
                let path = PathBuf::from(&change.path);
                match change.change_type {
                    ChangeType::Delete => {
                        files.remove(&path);
                    }
                    _ => {
                        files.insert(path, change.new_content);
                    }
                }
            }
            Ok(CommitId::new())
        }
        async fn rollback(&self, _snapshot: RepoSnapshot) -> Result<(), RepoError> {
            Ok(())
        }
        async fn exists(&self, path: &Path) -> Result<bool, RepoError> {
            Ok(self.files.lock().unwrap().contains_key(path))
        }
        async fn glob(&self, pattern: &str) -> Result<Vec<PathBuf>, RepoError> {
            let matcher = globset::Glob::new(pattern).unwrap().compile_matcher();
            Ok(self
                .files
                .lock()
                .unwrap()
                .keys()
                .filter(|path| matcher.is_match(path))
                .cloned()
                .collect())
        }
        async fn diff(
            &self,
            _from: &SnapshotId,
            _to: &SnapshotId,
        ) -> Result<Vec<FileChange>, RepoError> {
            Ok(Vec::new())
        }
    }

    fn change(path: &str, old: Option<&str>, new: Option<&str>) -> FileChange {
        FileChange {
            path: path.into(),
            old_hash: old.map(|content| content_hash(content.as_bytes())),
            new_content: new.unwrap_or_default().as_bytes().to_vec(),
            change_type: match (old, new) {
                (None, _) => ChangeType::Create,
                (_, None) => ChangeType::Delete,
                _ => ChangeType::Modify,
            },
        }
    }

    /// Another task's commit of `changes` through `repo`.
    async fn commit(repo: &PinningRepository, changes: Vec<FileChange>) -> Result<(), RepoError> {
        let id = ProposalId::new();
        repo.propose_change(ChangeProposal {
            id,
            task_id: TaskId::new(),
            agent_id: AgentId::new(),
            based_on_snapshot: SnapshotId::new(),
            changes,
            reasoning: String::new(),
        })
        .await?;
        repo.commit(id).await.map(|_| ())
    }

    /// A shared repository holding `files`, wrapped for pinning, and one
    /// registered worker overlay reading through it.
    async fn running_worker(
        files: &[(&str, &str)],
    ) -> (Arc<Files>, PinningRepository, Arc<WorkspaceRepository>) {
        let base = Files::with(files);
        let registry = PinRegistry::new();
        let shared = PinningRepository::new(base.clone(), registry.clone());
        let overlay = Arc::new(WorkspaceRepository::new(base.clone()));
        registry
            .overlays()
            .write()
            .await
            .insert(AgentId::new(), overlay.clone());
        (base, shared, overlay)
    }

    async fn read(overlay: &WorkspaceRepository, path: &str) -> Option<String> {
        overlay
            .read_file(Path::new(path))
            .await
            .ok()
            .map(|content| String::from_utf8(content).unwrap())
    }

    async fn glob(overlay: &WorkspaceRepository) -> Vec<String> {
        overlay
            .glob("src/*.rs")
            .await
            .unwrap()
            .into_iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect()
    }

    #[tokio::test]
    async fn a_running_worker_keeps_reading_what_a_commit_replaced_until_it_advances() {
        let (_base, shared, overlay) =
            running_worker(&[("src/a.rs", "a1"), ("src/gone.rs", "g1")]).await;
        assert_eq!(read(&overlay, "src/a.rs").await.as_deref(), Some("a1"));

        commit(
            &shared,
            vec![
                change("src/a.rs", Some("a1"), Some("a2")),
                change("src/gone.rs", Some("g1"), None),
                change("src/new.rs", None, Some("n2")),
            ],
        )
        .await
        .unwrap();

        // The turn still sees the version it started on, read or not.
        assert_eq!(read(&overlay, "src/a.rs").await.as_deref(), Some("a1"));
        assert_eq!(read(&overlay, "src/gone.rs").await.as_deref(), Some("g1"));
        assert_eq!(read(&overlay, "src/new.rs").await, None);
        assert!(overlay.exists(Path::new("src/gone.rs")).await.unwrap());
        assert!(!overlay.exists(Path::new("src/new.rs")).await.unwrap());
        assert_eq!(glob(&overlay).await, ["src/a.rs", "src/gone.rs"]);

        let advanced = overlay.advance().unwrap();
        assert_eq!(advanced.dropped, 3);
        // Only the pinned files it read after the commit are named.
        assert_eq!(advanced.read, ["src/a.rs", "src/gone.rs"]);
        assert_eq!(read(&overlay, "src/a.rs").await.as_deref(), Some("a2"));
        assert_eq!(read(&overlay, "src/gone.rs").await, None);
        assert_eq!(read(&overlay, "src/new.rs").await.as_deref(), Some("n2"));
        assert_eq!(glob(&overlay).await, ["src/a.rs", "src/new.rs"]);
    }

    #[tokio::test]
    async fn a_read_of_a_pinned_version_still_fails_reads_unchanged_at_commit() {
        let (_base, shared, overlay) = running_worker(&[("src/a.rs", "a1")]).await;
        commit(&shared, vec![change("src/a.rs", Some("a1"), Some("a2"))])
            .await
            .unwrap();
        read(&overlay, "src/a.rs").await;

        // Rule S: the change would be built on a version that is gone.
        let reads = overlay.unstaged_reads().unwrap();
        assert_eq!(reads.len(), 1);
        assert_eq!(reads[0].hash, content_hash(b"a1"));
    }

    #[tokio::test]
    async fn a_write_is_based_on_the_pinned_version() {
        let (_base, shared, overlay) = running_worker(&[("src/a.rs", "a1")]).await;
        commit(&shared, vec![change("src/a.rs", Some("a1"), Some("a2"))])
            .await
            .unwrap();
        overlay
            .write_file(Path::new("src/a.rs"), b"mine")
            .await
            .unwrap();

        let pending = overlay.pending_changes().unwrap();
        assert_eq!(pending[0].old_hash, Some(content_hash(b"a1")));
    }

    #[tokio::test]
    async fn a_staged_or_already_pinned_path_keeps_what_it_has() {
        let (_base, shared, overlay) =
            running_worker(&[("src/a.rs", "a1"), ("src/b.rs", "b1")]).await;
        overlay
            .write_file(Path::new("src/b.rs"), b"mine")
            .await
            .unwrap();
        commit(
            &shared,
            vec![
                change("src/a.rs", Some("a1"), Some("a2")),
                change("src/b.rs", Some("b1"), Some("b2")),
            ],
        )
        .await
        .unwrap();
        commit(&shared, vec![change("src/a.rs", Some("a2"), Some("a3"))])
            .await
            .unwrap();

        assert_eq!(read(&overlay, "src/a.rs").await.as_deref(), Some("a1"));
        assert_eq!(read(&overlay, "src/b.rs").await.as_deref(), Some("mine"));
    }

    #[tokio::test]
    async fn a_failed_commit_leaves_nothing_pinned() {
        let (base, shared, overlay) = running_worker(&[("src/a.rs", "a1")]).await;
        let refused = commit(&shared, vec![change("src/a.rs", Some("stale"), Some("a2"))]).await;
        assert!(refused.is_err());

        assert_eq!(overlay.advance().unwrap(), Default::default());
        base.write_file(Path::new("src/a.rs"), b"outside")
            .await
            .unwrap();
        // Outside edits are not pinned: the worker sees them live.
        assert_eq!(read(&overlay, "src/a.rs").await.as_deref(), Some("outside"));
    }

    #[tokio::test]
    async fn an_unregistered_overlay_is_not_pinned() {
        let base = Files::with(&[("src/a.rs", "a1")]);
        let shared = PinningRepository::new(base.clone(), PinRegistry::new());
        let chat_turn = WorkspaceRepository::new(base.clone());
        commit(&shared, vec![change("src/a.rs", Some("a1"), Some("a2"))])
            .await
            .unwrap();
        assert_eq!(read(&chat_turn, "src/a.rs").await.as_deref(), Some("a2"));
    }

    #[tokio::test]
    async fn pins_past_the_cap_are_dropped_so_the_worker_sees_the_current_files() {
        let big = "x".repeat(PIN_BYTES_CAP / 2 + 1);
        let (_base, shared, overlay) =
            running_worker(&[("src/a.rs", big.as_str()), ("src/b.rs", big.as_str())]).await;
        commit(&shared, vec![change("src/a.rs", Some(&big), Some("a2"))])
            .await
            .unwrap();
        assert_eq!(
            read(&overlay, "src/a.rs").await.as_deref(),
            Some(big.as_str())
        );

        commit(&shared, vec![change("src/b.rs", Some(&big), Some("b2"))])
            .await
            .unwrap();
        // a.rs's pin went to make room; b.rs is pinned on its own.
        assert_eq!(read(&overlay, "src/a.rs").await.as_deref(), Some("a2"));
        assert_eq!(
            read(&overlay, "src/b.rs").await.as_deref(),
            Some(big.as_str())
        );
    }
}
