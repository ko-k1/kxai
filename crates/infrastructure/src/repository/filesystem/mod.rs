//! Transactional filesystem repository adapter.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use koteli_core::repository::{is_reserved_repository_path, validate_workspace_path};
use koteli_shared::error::RepoError;
use koteli_shared::id::{ProposalId, SnapshotId};

use crate::project_path::ProjectPathResolver;
use crate::repository::RepositoryStoreConfig;
use crate::repository::io_error;
use crate::repository::store::{
    ContentStore, FsContentStore, FsSnapshotStore, FsTreeStore, SnapshotStore, TreeId, TreeStore,
};

mod implementation;
mod recovery;

/// The store's directory when it sits beside the files it serves.
const LOCAL_STORE_DIR: &str = ".koteli/store";
/// The store's commit log.
const COMMIT_LOG_FILE: &str = "commits.jsonl";

pub use recovery::{RecoveredTransaction, RecoveryOutcome};

#[cfg(test)]
mod tests;

pub struct FilesystemRepository {
    base_path: PathBuf,
    /// Where commits and rollbacks stage: `base_path` or a directory that
    /// holds it ([`Self::with_staging_root`]).
    staging_root: PathBuf,
    /// `base_path` relative to `staging_root`; empty when they are the same.
    staging_prefix: PathBuf,
    paths: ProjectPathResolver,
    proposals: Mutex<HashMap<ProposalId, koteli_shared::event::ChangeProposal>>,
    snapshots: Mutex<HashMap<SnapshotId, koteli_shared::event::RepoSnapshot>>,
    snapshot_store: Arc<dyn SnapshotStore>,
    tree_store: Arc<dyn TreeStore>,
    content_store: Arc<dyn ContentStore>,
    snapshot_tree_map: Mutex<HashMap<SnapshotId, TreeId>>,
    snapshot_scopes: Mutex<HashMap<SnapshotId, Vec<PathBuf>>>,
    mutation_lock: tokio::sync::RwLock<()>,
    /// Test-only: the commit step at which to stop as a crash would, with
    /// no cleanup.
    #[cfg(test)]
    crash_at: Mutex<Option<String>>,
}

impl FilesystemRepository {
    pub fn new(
        base_path: PathBuf,
        snapshot_store: Arc<dyn SnapshotStore>,
        tree_store: Arc<dyn TreeStore>,
        content_store: Arc<dyn ContentStore>,
    ) -> Self {
        Self::try_new(base_path, snapshot_store, tree_store, content_store)
            .expect("failed to initialize filesystem repository")
    }

    /// Fallible constructor for application boundaries where initialization
    /// errors must be reported instead of terminating the process.
    pub fn try_new(
        base_path: PathBuf,
        snapshot_store: Arc<dyn SnapshotStore>,
        tree_store: Arc<dyn TreeStore>,
        content_store: Arc<dyn ContentStore>,
    ) -> Result<Self, RepoError> {
        std::fs::create_dir_all(&base_path)
            .map_err(|error| io_error("creating repository root", &base_path, error))?;
        let paths = ProjectPathResolver::new(&base_path).map_err(RepoError::from)?;
        let base_path = paths.root().to_path_buf();
        Self::ensure_no_interrupted_transactions(&base_path)?;

        Ok(Self {
            staging_root: base_path.clone(),
            staging_prefix: PathBuf::new(),
            base_path,
            paths,
            proposals: Mutex::new(HashMap::new()),
            snapshots: Mutex::new(HashMap::new()),
            snapshot_store,
            tree_store,
            content_store,
            snapshot_tree_map: Mutex::new(HashMap::new()),
            snapshot_scopes: Mutex::new(HashMap::new()),
            mutation_lock: tokio::sync::RwLock::new(()),
            #[cfg(test)]
            crash_at: Mutex::new(None),
        })
    }

    /// Undo every commit a crash interrupted under `base_path`, or keep it
    /// when it was already recorded; see [`recovery::recover_interrupted`].
    ///
    /// Call once at daemon start, holding the project's journal lock, before
    /// any instance of this repository commits.
    pub async fn recover_interrupted(
        base_path: &Path,
    ) -> Result<Vec<RecoveredTransaction>, RepoError> {
        let commit_log = base_path.join(LOCAL_STORE_DIR).join(COMMIT_LOG_FILE);
        recovery::recover_interrupted(base_path, &[commit_log]).await
    }

    /// [`Self::recover_interrupted`] for a repository whose store lives in
    /// `data_dir` ([`Self::try_create_with_store`]).
    ///
    /// WHY the local log too: a commit interrupted before the store moved
    /// out of the project was recorded beside the files, and must still be
    /// recognized as recorded rather than undone.
    pub async fn recover_interrupted_with_store(
        base_path: &Path,
        data_dir: &Path,
    ) -> Result<Vec<RecoveredTransaction>, RepoError> {
        let commit_logs = [
            data_dir.join(COMMIT_LOG_FILE),
            base_path.join(LOCAL_STORE_DIR).join(COMMIT_LOG_FILE),
        ];
        recovery::recover_interrupted(base_path, &commit_logs).await
    }

    /// Stage commits and rollbacks under `staging_root`, a directory that
    /// holds this repository's root, instead of under the root itself.
    ///
    /// WHY: recovery at daemon start looks at one directory, the project
    /// root. A repository rooted in a subdirectory (a chat turn started
    /// there) stages where that recovery finds it, and its manifest names
    /// each path relative to `staging_root`, as recovery resolves them.
    ///
    /// Refuses a `staging_root` that does not hold the root, one on another
    /// filesystem (Unix; a staged file installs by `rename`), and one whose
    /// staging directory holds an interrupted transaction.
    pub fn with_staging_root(mut self, staging_root: &Path) -> Result<Self, RepoError> {
        let staging_root = ProjectPathResolver::new(staging_root)
            .map_err(RepoError::from)?
            .root()
            .to_path_buf();
        let prefix = self
            .base_path
            .strip_prefix(&staging_root)
            .map_err(|_| RepoError::InvalidPath {
                path: self.base_path.clone(),
                reason: format!(
                    "the repository root is not inside the staging root {}",
                    staging_root.display()
                ),
            })?
            .to_path_buf();
        ensure_same_filesystem(&self.base_path, &staging_root)?;
        Self::ensure_no_interrupted_transactions(&staging_root)?;
        self.staging_root = staging_root;
        self.staging_prefix = prefix;
        Ok(self)
    }

    fn ensure_no_interrupted_transactions(base_path: &Path) -> Result<(), RepoError> {
        let transaction_root = base_path.join(crate::repository::transaction::TRANSACTIONS_DIR);
        let mut entries = match std::fs::read_dir(&transaction_root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => {
                return Err(io_error(
                    "inspecting repository transactions",
                    &transaction_root,
                    error,
                ));
            }
        };
        match entries.next() {
            None => Ok(()),
            Some(Ok(entry)) => Err(RepoError::InterruptedTransaction { path: entry.path() }),
            Some(Err(error)) => Err(io_error(
                "reading repository transaction entry",
                &transaction_root,
                error,
            )),
        }
    }

    fn normalize_relative(path: &Path) -> Result<PathBuf, RepoError> {
        validate_workspace_path(path)
    }

    pub fn resolve(&self, path: &Path) -> Result<PathBuf, RepoError> {
        self.paths
            .resolve_without_links(path)
            .map_err(RepoError::from)
    }

    fn walk_files(&self, dir: &Path) -> Result<Vec<PathBuf>, RepoError> {
        let mut files = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(dir) = stack.pop() {
            let entries = std::fs::read_dir(&dir)
                .map_err(|error| io_error("reading repository directory", &dir, error))?;
            for entry in entries {
                let entry = entry
                    .map_err(|error| io_error("reading repository directory entry", &dir, error))?;
                let path = entry.path();
                let relative =
                    path.strip_prefix(&self.base_path)
                        .map_err(|error| RepoError::InvalidPath {
                            path: path.clone(),
                            reason: format!("repository entry escaped root: {error}"),
                        })?;
                if is_reserved_repository_path(relative) {
                    continue;
                }
                let file_type = entry.file_type().map_err(|error| {
                    io_error("inspecting repository directory entry", &path, error)
                })?;
                if file_type.is_symlink() {
                    continue;
                }
                if file_type.is_dir() {
                    stack.push(path);
                } else if file_type.is_file() {
                    files.push(path);
                }
            }
        }
        Ok(files)
    }

    pub fn base_path(&self) -> &Path {
        &self.base_path
    }

    pub fn create(base_path: PathBuf, store: Option<RepositoryStoreConfig>) -> Self {
        Self::try_create(base_path, store)
            .expect("failed to initialize filesystem repository and content store")
    }

    /// Create a repository whose store sits beside the files, in
    /// `<base_path>/.koteli/store`, without panicking.
    ///
    /// A process that serves a user's project keeps the store outside it
    /// with [`Self::try_create_with_store`]; this layout is for tools and
    /// tests that own the directory they work in.
    pub fn try_create(
        base_path: PathBuf,
        store: Option<RepositoryStoreConfig>,
    ) -> Result<Self, RepoError> {
        let data_dir = base_path.join(LOCAL_STORE_DIR);
        Self::try_create_with_store(base_path, data_dir, store)
    }

    /// Create a repository over the files in `base_path` whose blobs, trees,
    /// snapshots, and commit log live in `data_dir`.
    ///
    /// WHY a separate directory: working in a project is not a reason to
    /// keep state in it. Only the staging directory of a commit, rollback,
    /// or snapshot apply appears under `base_path`, while it runs.
    pub fn try_create_with_store(
        base_path: PathBuf,
        data_dir: PathBuf,
        store: Option<RepositoryStoreConfig>,
    ) -> Result<Self, RepoError> {
        // WHY: opening a repository is not a reason to write anything. The
        // store's directories are created by the first blob, tree, or
        // commit.
        let max_blob_size = store.and_then(|config| config.max_blob_size);
        let blobs_path = data_dir.join("blobs");
        let cs: Arc<dyn ContentStore> = Arc::new(
            FsContentStore::new(blobs_path.clone(), max_blob_size)
                .map_err(|error| io_error("creating content store", &blobs_path, error))?,
        );
        let trees_path = data_dir.join("trees");
        let ts: Arc<dyn TreeStore> = Arc::new(
            FsTreeStore::new(trees_path.clone())
                .map_err(|error| io_error("creating tree store", &trees_path, error))?,
        );
        let ss: Arc<dyn SnapshotStore> = Arc::new(
            FsSnapshotStore::new(data_dir.clone(), cs.clone(), ts.clone())
                .map_err(|error| io_error("creating snapshot store", &data_dir, error))?,
        );

        Self::try_new(base_path, ss, ts, cs)
    }
}

/// Refuse a repository root on another filesystem than its staging root.
///
/// WHY: a commit installs each staged file by `rename`, which cannot cross
/// filesystems; refusing at open stages nothing it could not install.
#[cfg(unix)]
fn ensure_same_filesystem(base_path: &Path, staging_root: &Path) -> Result<(), RepoError> {
    use std::os::unix::fs::MetadataExt;
    let device = |path: &Path| {
        std::fs::metadata(path)
            .map(|metadata| metadata.dev())
            .map_err(|error| io_error("inspecting repository filesystem", path, error))
    };
    if device(base_path)? == device(staging_root)? {
        return Ok(());
    }
    Err(RepoError::InvalidPath {
        path: base_path.to_path_buf(),
        reason: format!(
            "the repository root is on another filesystem than the staging root {}; a commit could not install its files there",
            staging_root.display()
        ),
    })
}

/// WHY no check off Unix: the standard library exposes no volume identity
/// there. A cross-volume install fails its `rename`, and the commit restores
/// its backups as on any failed install.
#[cfg(not(unix))]
fn ensure_same_filesystem(_base_path: &Path, _staging_root: &Path) -> Result<(), RepoError> {
    Ok(())
}
