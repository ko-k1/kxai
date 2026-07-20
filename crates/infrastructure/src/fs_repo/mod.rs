use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

use kxai_shared::error::RepoError;
use kxai_shared::id::{ProposalId, SnapshotId};

use crate::sandbox::content_store::{ContentStore, FsContentStore};
use crate::sandbox::snapshot_store::{FsSnapshotStore, SnapshotStore};
use crate::sandbox::tree_store::{FsTreeStore, TreeStore};

mod repository_impl;

#[cfg(test)]
mod tests;

pub struct FilesystemRepository {
    base_path: PathBuf,
    proposals: Mutex<HashMap<ProposalId, kxai_shared::event::ChangeProposal>>,
    snapshots: Mutex<HashMap<SnapshotId, kxai_shared::event::RepoSnapshot>>,
    snapshot_store: Arc<dyn SnapshotStore>,
    tree_store: Arc<dyn TreeStore>,
    content_store: Arc<dyn ContentStore>,
    snapshot_tree_map: Mutex<HashMap<SnapshotId, crate::sandbox::tree_store::TreeId>>,
    snapshot_scopes: Mutex<HashMap<SnapshotId, Vec<PathBuf>>>,
    mutation_lock: tokio::sync::RwLock<()>,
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
            .map_err(|error| Self::io_error("creating repository root", &base_path, error))?;
        let base_path = base_path
            .canonicalize()
            .map_err(|error| Self::io_error("canonicalizing repository root", &base_path, error))?;
        if !base_path.is_dir() {
            return Err(RepoError::InvalidPath {
                path: base_path,
                reason: "repository root is not a directory".into(),
            });
        }

        Ok(Self {
            base_path,
            proposals: Mutex::new(HashMap::new()),
            snapshots: Mutex::new(HashMap::new()),
            snapshot_store,
            tree_store,
            content_store,
            snapshot_tree_map: Mutex::new(HashMap::new()),
            snapshot_scopes: Mutex::new(HashMap::new()),
            mutation_lock: tokio::sync::RwLock::new(()),
        })
    }

    fn io_error(operation: &str, path: &Path, error: std::io::Error) -> RepoError {
        RepoError::Io {
            operation: operation.into(),
            path: path.to_path_buf(),
            reason: error.to_string(),
        }
    }

    fn normalize_relative(path: &Path) -> Result<PathBuf, RepoError> {
        let mut normalized = PathBuf::new();
        for component in path.components() {
            match component {
                Component::Normal(part) => normalized.push(part),
                Component::CurDir => {}
                Component::ParentDir => {
                    return Err(RepoError::InvalidPath {
                        path: path.to_path_buf(),
                        reason: "parent-directory components are not allowed".into(),
                    });
                }
                Component::RootDir | Component::Prefix(_) => {
                    return Err(RepoError::InvalidPath {
                        path: path.to_path_buf(),
                        reason: "absolute paths are not allowed".into(),
                    });
                }
            }
        }
        if normalized.starts_with(Path::new(".kxai/store")) {
            return Err(RepoError::InvalidPath {
                path: path.to_path_buf(),
                reason: "the internal .kxai/store directory is not part of the repository".into(),
            });
        }
        Ok(normalized)
    }

    pub fn resolve(&self, path: &Path) -> Result<PathBuf, RepoError> {
        let relative = Self::normalize_relative(path)?;
        if relative.as_os_str().is_empty() {
            return Err(RepoError::InvalidPath {
                path: path.to_path_buf(),
                reason: "repository root is not a file path".into(),
            });
        }
        let mut resolved = self.base_path.clone();

        for component in relative.components() {
            let Component::Normal(part) = component else {
                continue;
            };
            resolved.push(part);
            match std::fs::symlink_metadata(&resolved) {
                Ok(metadata) if metadata.file_type().is_symlink() => {
                    return Err(RepoError::InvalidPath {
                        path: path.to_path_buf(),
                        reason: format!(
                            "symbolic links are not allowed in repository paths ({})",
                            resolved.display()
                        ),
                    });
                }
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(Self::io_error(
                        "inspecting repository path",
                        &resolved,
                        error,
                    ));
                }
            }
        }

        Ok(resolved)
    }

    fn hash_content(content: &[u8]) -> String {
        blake3::hash(content).to_hex().to_string()
    }

    fn walk_files(&self, dir: &Path) -> Result<Vec<PathBuf>, RepoError> {
        let mut files = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(dir) = stack.pop() {
            let entries = std::fs::read_dir(&dir)
                .map_err(|error| Self::io_error("reading repository directory", &dir, error))?;
            for entry in entries {
                let entry = entry.map_err(|error| {
                    Self::io_error("reading repository directory entry", &dir, error)
                })?;
                let path = entry.path();
                if path == self.base_path.join(".kxai/store") {
                    continue;
                }
                let file_type = entry.file_type().map_err(|error| {
                    Self::io_error("inspecting repository directory entry", &path, error)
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

    pub fn create(base_path: PathBuf, sandbox: Option<crate::sandbox::SandboxConfig>) -> Self {
        Self::try_create(base_path, sandbox)
            .expect("failed to initialize filesystem repository and content store")
    }

    /// Create a repository and its content-addressed stores without panicking.
    pub fn try_create(
        base_path: PathBuf,
        sandbox: Option<crate::sandbox::SandboxConfig>,
    ) -> Result<Self, RepoError> {
        let data_dir = base_path.join(".kxai/store");
        std::fs::create_dir_all(&data_dir)
            .map_err(|error| Self::io_error("creating repository store", &data_dir, error))?;

        let max_blob_size = sandbox.and_then(|s| s.max_blob_size);
        let blobs_path = data_dir.join("blobs");
        let cs: Arc<dyn ContentStore> = Arc::new(
            FsContentStore::new(blobs_path.clone(), max_blob_size)
                .map_err(|error| Self::io_error("creating content store", &blobs_path, error))?,
        );
        let trees_path = data_dir.join("trees");
        let ts: Arc<dyn TreeStore> = Arc::new(
            FsTreeStore::new(trees_path.clone())
                .map_err(|error| Self::io_error("creating tree store", &trees_path, error))?,
        );
        let ss: Arc<dyn SnapshotStore> = Arc::new(
            FsSnapshotStore::new(data_dir.clone(), cs.clone(), ts.clone())
                .map_err(|error| Self::io_error("creating snapshot store", &data_dir, error))?,
        );

        Self::try_new(base_path, ss, ts, cs)
    }
}
