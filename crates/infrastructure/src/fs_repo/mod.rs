use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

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
}

impl FilesystemRepository {
    pub fn new(
        base_path: PathBuf,
        snapshot_store: Arc<dyn SnapshotStore>,
        tree_store: Arc<dyn TreeStore>,
        content_store: Arc<dyn ContentStore>,
    ) -> Self {
        std::fs::create_dir_all(&base_path).expect("failed to create base_path");
        Self {
            base_path: base_path
                .canonicalize()
                .expect("base_path must be a valid directory"),
            proposals: Mutex::new(HashMap::new()),
            snapshots: Mutex::new(HashMap::new()),
            snapshot_store,
            tree_store,
            content_store,
            snapshot_tree_map: Mutex::new(HashMap::new()),
        }
    }

    pub fn resolve(&self, path: &Path) -> Result<PathBuf, kxai_shared::error::RepoError> {
        let joined = self.base_path.join(path);

        match joined.canonicalize() {
            Ok(canonical) if canonical.starts_with(&self.base_path) => Ok(canonical),
            Ok(_) => Err(kxai_shared::error::RepoError::FileNotFound(
                path.to_path_buf(),
            )),
            Err(_) => {
                let parent = joined.parent().unwrap_or(&self.base_path);
                match parent.canonicalize() {
                    Ok(canonical_parent) => {
                        let resolved =
                            canonical_parent.join(joined.file_name().unwrap_or_default());
                        if resolved.starts_with(&self.base_path) {
                            Ok(resolved)
                        } else {
                            Err(kxai_shared::error::RepoError::FileNotFound(
                                path.to_path_buf(),
                            ))
                        }
                    }
                    Err(_) => {
                        if joined.starts_with(&self.base_path) {
                            Ok(joined)
                        } else {
                            Err(kxai_shared::error::RepoError::FileNotFound(
                                path.to_path_buf(),
                            ))
                        }
                    }
                }
            }
        }
    }

    fn hash_content(content: &[u8]) -> String {
        blake3::hash(content).to_hex().to_string()
    }

    fn walk_files(&self, dir: &Path) -> Vec<PathBuf> {
        let mut files = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.is_file() {
                    files.push(path);
                }
            }
        }
        files
    }

    pub fn base_path(&self) -> &Path {
        &self.base_path
    }

    pub fn create(base_path: PathBuf, sandbox: Option<crate::sandbox::SandboxConfig>) -> Self {
        let data_dir = base_path.join(".kxai/store");
        std::fs::create_dir_all(&data_dir).expect("failed to create .kxai/store");

        let max_blob_size = sandbox.and_then(|s| s.max_blob_size);
        let cs: Arc<dyn ContentStore> = Arc::new(
            FsContentStore::new(data_dir.join("blobs"), max_blob_size)
                .expect("failed to create ContentStore"),
        );
        let ts: Arc<dyn TreeStore> =
            Arc::new(FsTreeStore::new(data_dir.join("trees")).expect("failed to create TreeStore"));
        let ss: Arc<dyn SnapshotStore> = Arc::new(
            FsSnapshotStore::new(data_dir, cs.clone(), ts.clone())
                .expect("failed to create SnapshotStore"),
        );

        Self::new(base_path, ss, ts, cs)
    }
}
