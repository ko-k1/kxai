//! Stable snapshot reads for task workers: before a commit writes, the
//! versions it replaces are pinned into every running task worker's
//! overlay, so a worker's reads stay on one version until its next model
//! turn ([`WorkspaceRepository::advance`]).
//!
//! WHY a wrapper around the shared repository: every task commit passes
//! through it, and it can read what a file holds before the write. A chat
//! turn under the daemon commits through a repository of its own, wrapped
//! the same way over the same registry ([`PinningRepository::for_chat`]),
//! which also tells the registry's [`CommitListener`] what it changed.
//! Edits made outside the daemon are not covered; `reads_unchanged` still
//! guards them.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use async_trait::async_trait;
use koteli_shared::error::RepoError;
use koteli_shared::event::{ChangeProposal, ChangeType, FileChange, RepoSnapshot};
use koteli_shared::id::{AgentId, CommitId, ProposalId, SnapshotId};
use tokio::sync::RwLock;

use crate::repository::{Repository, WorkspaceRepository, content_hash};
use crate::turn_checks::{KeptCheck, TurnChecks};

/// The overlays of running task workers, by agent: the ones a commit pins
/// its replaced versions into.
pub type PinnedOverlays = Arc<RwLock<HashMap<AgentId, Arc<WorkspaceRepository>>>>;

/// A file a commit changed (a chat turn's, or a task's as its record keeps
/// it): its project-relative, `/`-separated path and the hash of what it
/// held after the commit, `None` when the commit deleted it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommittedFile {
    pub path: String,
    pub hash: Option<String>,
}

/// Told of each chat turn's commit through the registry, after it lands.
///
/// WHY: a task's commit reaches the runtime as its task's outcome, and the
/// runtime tells running workers whose reads went stale; a chat turn's
/// commit has no task, so it is handed over here.
#[async_trait]
pub trait CommitListener: Send + Sync {
    /// The chat `session`'s turn committed `files`.
    async fn chat_committed(&self, session: String, files: Vec<CommittedFile>);
}

/// Told of every commit through the registry, task or chat, after it lands
/// (the Semantic World's version, I-055).
#[async_trait]
pub trait WorldObserver: Send + Sync {
    /// `commit` wrote `files`; `session` names the chat turn that made it,
    /// and `checks` the turn's runs of the project's validation commands on
    /// what it wrote (I-081 S3; empty for a task's commit).
    async fn committed(
        &self,
        commit: CommitId,
        files: Vec<CommittedFile>,
        session: Option<String>,
        checks: Vec<KeptCheck>,
    );

    /// Before a commit lands: each file it writes, project-relative, and the
    /// content it held then (`None` for a new file), so definitions koteli
    /// did not write are not credited to the commit that first touched
    /// their file (I-082 F18). The default ignores it.
    async fn before_commit(&self, _previous: &[(String, Option<Arc<[u8]>>)]) {}
}

/// Which overlays a commit pins into; shared by [`PinningRepository`] and
/// the runtime, which registers each task worker's overlay while it runs.
pub struct PinRegistry {
    overlays: PinnedOverlays,
    /// Told of chat-turn commits; set once by the daemon.
    listener: OnceLock<Arc<dyn CommitListener>>,
    /// Told of every commit; set once by the daemon.
    world: OnceLock<Arc<dyn WorldObserver>>,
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
            listener: OnceLock::new(),
            world: OnceLock::new(),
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

    /// Tell `listener` of every later chat-turn commit through this
    /// registry. Only the first listener is kept: returns `false` when one
    /// was already set.
    pub fn set_listener(&self, listener: Arc<dyn CommitListener>) -> bool {
        self.listener.set(listener).is_ok()
    }

    /// Tell `observer` of every later commit through this registry. Only
    /// the first is kept: returns `false` when one was already set.
    pub fn set_world_observer(&self, observer: Arc<dyn WorldObserver>) -> bool {
        self.world.set(observer).is_ok()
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

/// The chat turn a [`PinningRepository`] commits for.
struct ChatTurn {
    session: String,
    /// The turn's root relative to the project root, which the task
    /// workers' paths are relative to.
    prefix: PathBuf,
}

/// The shared repository, pinning what each commit replaces into the
/// registry's overlays before it writes.
pub struct PinningRepository {
    inner: Arc<dyn Repository>,
    registry: Arc<PinRegistry>,
    /// Set when this repository commits a chat turn's changes.
    chat: Option<ChatTurn>,
    /// The chat turn's runs of the project's validation commands, read at
    /// its commit (I-081 S3).
    checks: Option<Arc<TurnChecks>>,
    /// The files of each proposal not yet committed.
    proposals: Mutex<HashMap<ProposalId, ProposedFiles>>,
}

/// A proposal's paths, each with the hash it will hold (`None`: deleted).
type ProposedFiles = Vec<(PathBuf, Option<String>)>;

impl PinningRepository {
    pub fn new(inner: Arc<dyn Repository>, registry: Arc<PinRegistry>) -> Self {
        Self {
            inner,
            registry,
            chat: None,
            checks: None,
            proposals: Mutex::new(HashMap::new()),
        }
    }

    /// A chat turn's repository: `inner` is rooted at the turn's root,
    /// `prefix` below the project root (empty when they are the same).
    /// Each commit pins under `prefix` and, once it lands, tells the
    /// registry's listener which files of `session`'s turn changed.
    pub fn for_chat(
        inner: Arc<dyn Repository>,
        registry: Arc<PinRegistry>,
        session: String,
        prefix: PathBuf,
    ) -> Self {
        Self {
            chat: Some(ChatTurn { session, prefix }),
            ..Self::new(inner, registry)
        }
    }

    /// Hand each commit the runs of the project's validation commands
    /// `checks` kept that ran on what it wrote (I-081 S3).
    pub fn with_checks(mut self, checks: Arc<TurnChecks>) -> Self {
        self.checks = Some(checks);
        self
    }

    /// `path` as the task workers name it: below the chat turn's prefix.
    fn project_path(&self, path: &Path) -> PathBuf {
        match &self.chat {
            Some(turn) => turn.prefix.join(path),
            None => path.to_path_buf(),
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
    async fn file_len(&self, path: &Path) -> Result<Option<u64>, RepoError> {
        self.inner.file_len(path).await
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
            .map(|change| {
                let hash = (change.change_type != ChangeType::Delete)
                    .then(|| content_hash(&change.new_content));
                (PathBuf::from(&change.path), hash)
            })
            .collect();
        self.inner.propose_change(proposal).await?;
        self.proposals
            .lock()
            .map_err(lock_error("proposal"))?
            .insert(id, paths);
        Ok(())
    }

    async fn commit(&self, proposal_id: ProposalId) -> Result<CommitId, RepoError> {
        let commits = self.registry.commits.lock().await;
        let changes = self
            .proposals
            .lock()
            .map_err(lock_error("proposal"))?
            .remove(&proposal_id)
            .unwrap_or_default();
        let paths: Vec<PathBuf> = changes.iter().map(|(path, _)| path.clone()).collect();
        let versions: Vec<_> = self
            .current_versions(&paths)
            .await
            .into_iter()
            .map(|(path, content)| (self.project_path(&path), content))
            .collect();
        let commit = self.registry.pin(&versions).await;
        if let Some(world) = self.registry.world.get()
            && !versions.is_empty()
        {
            let previous: Vec<(String, Option<Arc<[u8]>>)> = versions
                .iter()
                .map(|(path, content)| (path.to_string_lossy().replace('\\', "/"), content.clone()))
                .collect();
            world.before_commit(&previous).await;
        }
        let result = self.inner.commit(proposal_id).await;
        if result.is_err() {
            self.registry.unpin(commit).await;
        }
        // WHY after the lock: the listener hands the commit to the runtime,
        // whose own commits wait on this lock.
        drop(commits);
        let Ok(commit_id) = &result else {
            return result;
        };
        if changes.is_empty() {
            return result;
        }
        let written: Vec<(String, Option<String>)> = changes
            .iter()
            .map(|(path, hash)| (path.to_string_lossy().replace('\\', "/"), hash.clone()))
            .collect();
        let checks = self.checks.as_ref().map_or_else(Vec::new, |checks| {
            checks.kept_for(&written, |path| {
                self.project_path(Path::new(path))
                    .to_string_lossy()
                    .replace('\\', "/")
            })
        });
        let files: Vec<CommittedFile> = changes
            .into_iter()
            .map(|(path, hash)| CommittedFile {
                path: self
                    .project_path(&path)
                    .to_string_lossy()
                    .replace('\\', "/"),
                hash,
            })
            .collect();
        if let Some(world) = self.registry.world.get() {
            let session = self.chat.as_ref().map(|turn| turn.session.clone());
            world
                .committed(*commit_id, files.clone(), session, checks)
                .await;
        }
        if let (Some(turn), Some(listener)) = (&self.chat, self.registry.listener.get()) {
            listener.chat_committed(turn.session.clone(), files).await;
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

    use super::{CommitListener, CommittedFile, PinRegistry, PinningRepository};
    use crate::repository::{PIN_BYTES_CAP, Repository, WorkspaceRepository, content_hash};
    use crate::turn_checks::{TurnCheckRun, TurnChecks};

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
        async fn file_len(&self, path: &Path) -> Result<Option<u64>, RepoError> {
            Ok(self.files.lock().unwrap().get(path).map(|c| c.len() as u64))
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

    /// I-099 S3: a size passes through, as a read does.
    #[tokio::test]
    async fn a_size_is_told_through_the_pinning_repository() {
        let pinning =
            PinningRepository::new(Files::with(&[("src/a.rs", "abcd")]), PinRegistry::new());

        assert_eq!(
            pinning.file_len(Path::new("src/a.rs")).await.unwrap(),
            Some(4)
        );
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

    /// Records each chat-turn commit it is told of.
    #[derive(Default)]
    struct HeardCommits(Mutex<Vec<(String, Vec<CommittedFile>)>>);

    #[async_trait]
    impl CommitListener for HeardCommits {
        async fn chat_committed(&self, session: String, files: Vec<CommittedFile>) {
            self.0.lock().unwrap().push((session, files));
        }
    }

    /// A project holding `files`, one registered worker overlay over it, and
    /// a chat turn rooted at `prefix` below it, committing through the
    /// same registry, whose listener is returned.
    async fn chat_turn_beside_worker(
        files: &[(&str, &str)],
        prefix: &str,
    ) -> (
        PinningRepository,
        PinningRepository,
        Arc<WorkspaceRepository>,
        Arc<HeardCommits>,
    ) {
        let project = Files::with(files);
        let registry = PinRegistry::new();
        let heard = Arc::new(HeardCommits::default());
        assert!(registry.set_listener(heard.clone()));
        assert!(!registry.set_listener(Arc::new(HeardCommits::default())));
        let overlay = Arc::new(WorkspaceRepository::new(project.clone()));
        registry
            .overlays()
            .write()
            .await
            .insert(AgentId::new(), overlay.clone());
        let turn_files: Vec<(String, &str)> = files
            .iter()
            .filter_map(|(path, content)| {
                Path::new(path)
                    .strip_prefix(prefix)
                    .ok()
                    .map(|rest| (rest.to_string_lossy().into_owned(), *content))
            })
            .collect();
        let turn_root = Files::with(
            &turn_files
                .iter()
                .map(|(path, content)| (path.as_str(), *content))
                .collect::<Vec<_>>(),
        );
        let chat = PinningRepository::for_chat(
            turn_root,
            registry.clone(),
            "chat-1".into(),
            PathBuf::from(prefix),
        );
        let shared = PinningRepository::new(project, registry);
        (chat, shared, overlay, heard)
    }

    #[tokio::test]
    async fn a_chat_turn_commit_pins_under_its_root_and_is_heard_once_it_lands() {
        let (chat, _shared, overlay, heard) = chat_turn_beside_worker(
            &[("crates/x/src/a.rs", "a1"), ("crates/x/gone.rs", "g1")],
            "crates/x",
        )
        .await;
        commit(
            &chat,
            vec![
                change("src/a.rs", Some("a1"), Some("a2")),
                change("gone.rs", Some("g1"), None),
            ],
        )
        .await
        .unwrap();

        // The worker names files from the project root; the pins are there.
        assert_eq!(overlay.advance().unwrap().dropped, 2);
        let heard = heard.0.lock().unwrap().clone();
        assert_eq!(
            heard,
            [(
                "chat-1".to_string(),
                vec![
                    CommittedFile {
                        path: "crates/x/src/a.rs".into(),
                        hash: Some(content_hash(b"a2")),
                    },
                    CommittedFile {
                        path: "crates/x/gone.rs".into(),
                        hash: None,
                    },
                ]
            )]
        );
    }

    #[tokio::test]
    async fn a_chat_turn_commit_pins_what_a_running_worker_reads_until_it_advances() {
        let (chat, _shared, overlay, _heard) =
            chat_turn_beside_worker(&[("src/a.rs", "a1")], "").await;
        assert_eq!(read(&overlay, "src/a.rs").await.as_deref(), Some("a1"));
        commit(&chat, vec![change("src/a.rs", Some("a1"), Some("a2"))])
            .await
            .unwrap();
        // The worker's base is a separate copy here, so only the pin can
        // show it the old bytes; it shows them until the worker advances.
        assert_eq!(read(&overlay, "src/a.rs").await.as_deref(), Some("a1"));
        assert_eq!(overlay.advance().unwrap().read, ["src/a.rs"]);
    }

    #[tokio::test]
    async fn a_refused_chat_commit_and_a_task_commit_are_not_heard() {
        let (chat, shared, overlay, heard) =
            chat_turn_beside_worker(&[("src/a.rs", "a1")], "").await;
        let refused = commit(&chat, vec![change("src/a.rs", Some("stale"), Some("a2"))]).await;
        assert!(refused.is_err());
        assert_eq!(overlay.advance().unwrap(), Default::default());

        commit(&shared, vec![change("src/a.rs", Some("a1"), Some("a2"))])
            .await
            .unwrap();
        assert!(heard.0.lock().unwrap().is_empty());
    }

    /// Records each commit it is told of.
    #[derive(Default)]
    struct WorldHeard(
        Mutex<Vec<(Vec<String>, Option<String>)>>,
        Mutex<Vec<crate::turn_checks::KeptCheck>>,
    );

    #[async_trait]
    impl super::WorldObserver for WorldHeard {
        async fn committed(
            &self,
            _: CommitId,
            files: Vec<CommittedFile>,
            session: Option<String>,
            checks: Vec<crate::turn_checks::KeptCheck>,
        ) {
            let paths = files.into_iter().map(|file| file.path).collect();
            self.0.lock().unwrap().push((paths, session));
            self.1.lock().unwrap().extend(checks);
        }
    }

    #[tokio::test]
    async fn the_world_hears_every_landed_commit_task_or_chat_and_no_refused_one() {
        let (chat, shared, _overlay, _heard) =
            chat_turn_beside_worker(&[("src/a.rs", "a1")], "").await;
        let world = Arc::new(WorldHeard::default());
        assert!(shared.registry.set_world_observer(world.clone()));
        assert!(
            !shared
                .registry
                .set_world_observer(Arc::new(WorldHeard::default()))
        );

        commit(&shared, vec![change("src/a.rs", Some("a1"), Some("a2"))])
            .await
            .unwrap();
        assert!(
            commit(&chat, vec![change("src/a.rs", Some("stale"), Some("a3"))])
                .await
                .is_err()
        );
        // WHY a1: the turn commits to its own copy of the project here.
        commit(&chat, vec![change("src/a.rs", Some("a1"), Some("a3"))])
            .await
            .unwrap();

        assert_eq!(
            world.0.lock().unwrap().clone(),
            [
                (vec!["src/a.rs".to_owned()], None),
                (vec!["src/a.rs".to_owned()], Some("chat-1".to_owned())),
            ]
        );
    }

    #[tokio::test]
    async fn a_chat_commit_hands_the_world_the_checks_that_ran_on_what_it_wrote() {
        let (chat, shared, _overlay, _heard) = chat_turn_beside_worker(
            &[("crate/src/a.rs", "a1"), ("crate/src/b.rs", "b1")],
            "crate",
        )
        .await;
        let world = Arc::new(WorldHeard::default());
        assert!(shared.registry.set_world_observer(world.clone()));
        let log = Arc::new(TurnChecks::new(vec![(
            "Tests".into(),
            "cargo test --quiet".into(),
        )]));
        let chat = chat.with_checks(log.clone());
        let saw = |a: &str, b: &str| TurnCheckRun {
            check: "Tests".into(),
            command: "cargo test --quiet".into(),
            exit_code: 0,
            files: [
                ("src/a.rs".to_owned(), content_hash(a.as_bytes())),
                ("src/b.rs".to_owned(), content_hash(b.as_bytes())),
            ]
            .into(),
        };
        // Run on the bytes the turn commits for a.rs, then on b.rs's old ones.
        log.record(saw("a2", "b1"));
        log.record(saw("a1", "b1"));

        commit(
            &chat,
            vec![
                change("src/a.rs", Some("a1"), Some("a2")),
                change("src/b.rs", Some("b1"), Some("b2")),
            ],
        )
        .await
        .unwrap();

        let heard = world.1.lock().unwrap().clone();
        assert_eq!(heard.len(), 1, "{heard:?}");
        assert_eq!(heard[0].files, ["crate/src/a.rs"]);
        assert_eq!(heard[0].command, "cargo test --quiet");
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
