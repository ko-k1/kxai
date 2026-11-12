//! Durable snapshot metadata and transaction-log storage.

use std::collections::{BTreeMap, HashMap};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use koteli_core::repository::{is_reserved_repository_path, validate_workspace_path};
use koteli_shared::error::RepoError;

use crate::repository::poisoned;
use koteli_shared::id::{CommitId, SnapshotId};
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;

use crate::project_path::{ProjectPathError, ProjectPathResolver};

use crate::repository::transaction::{
    TRANSACTIONS_DIR, create_staging_dir, remove_path_if_present, remove_staging_dir,
    restore_backups,
};

use super::content::ContentStore;
use super::tree::{TreeId, TreeStore};

#[derive(Clone)]
struct SnapshotRecord {
    tree_id: TreeId,
    base_path: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommitEntry {
    pub commit_id: CommitId,
    pub parent: Option<CommitId>,
    pub tree_id: TreeId,
    pub timestamp: DateTime<Utc>,
    pub label: String,
}

#[async_trait]
pub trait SnapshotStore: Send + Sync {
    async fn snapshot(
        &self,
        base_path: &Path,
        scope: &[PathBuf],
    ) -> Result<(SnapshotId, TreeId), RepoError>;

    /// Store an empty tree and register a real snapshot id.
    ///
    /// WHY: `snapshot(base_path, &[])` means the whole project; a policy that
    /// allows no files still needs a snapshot a later commit can reference.
    async fn empty_snapshot(&self, base_path: &Path) -> Result<(SnapshotId, TreeId), RepoError> {
        self.snapshot(base_path, &[]).await
    }

    async fn apply(&self, tree_id: &TreeId, base_path: &Path) -> Result<(), RepoError>;

    async fn commit(&self, tree_id: TreeId, label: String) -> Result<CommitId, RepoError>;

    async fn rollback(&self, snapshot_id: &SnapshotId) -> Result<(), RepoError>;

    async fn log(&self) -> Result<Vec<CommitEntry>, RepoError>;
}

pub struct FsSnapshotStore {
    content_store: Arc<dyn ContentStore>,
    tree_store: Arc<dyn TreeStore>,
    base_path: PathBuf,
    commits_path: PathBuf,
    snapshots: Mutex<HashMap<SnapshotId, SnapshotRecord>>,
    commits: Mutex<Vec<CommitEntry>>,
    commit_lock: tokio::sync::Mutex<()>,
    operation_lock: tokio::sync::RwLock<()>,
}

impl FsSnapshotStore {
    pub fn new(
        data_dir: PathBuf,
        content_store: Arc<dyn ContentStore>,
        tree_store: Arc<dyn TreeStore>,
    ) -> std::io::Result<Self> {
        // WHY: opening the store must not write anything. Both directories
        // come into being with the first commit, so a daemon started in a
        // directory it never changes leaves no `.koteli` behind.
        let snapshots_dir = data_dir.join("snapshots");
        let commits_path = data_dir.join("commits.jsonl");
        let commits = if commits_path.exists() {
            let content = std::fs::read_to_string(&commits_path).unwrap_or_default();
            content
                .lines()
                .filter_map(|line| {
                    if line.trim().is_empty() {
                        return None;
                    }
                    match serde_json::from_str::<CommitEntry>(line) {
                        Ok(entry) => Some(entry),
                        Err(e) => {
                            tracing::warn!("skipping corrupt commit entry: {e}");
                            None
                        }
                    }
                })
                .collect()
        } else {
            Vec::new()
        };
        Ok(Self {
            content_store,
            tree_store,
            base_path: snapshots_dir,
            commits_path,
            snapshots: Mutex::new(HashMap::new()),
            commits: Mutex::new(commits),
            commit_lock: tokio::sync::Mutex::new(()),
            operation_lock: tokio::sync::RwLock::new(()),
        })
    }

    pub fn base_path(&self) -> &Path {
        &self.base_path
    }

    fn normalize_relative(path: &Path) -> Result<PathBuf, RepoError> {
        validate_workspace_path(path)
    }

    fn walk_files(base: &Path, scope: &[PathBuf]) -> Result<Vec<(PathBuf, PathBuf)>, RepoError> {
        let resolver = ProjectPathResolver::new(base).map_err(RepoError::from)?;
        let mut files = Vec::new();
        if scope.is_empty() {
            Self::walk_dir(&resolver, resolver.root(), &mut files)?;
        } else {
            for rel in scope {
                if rel == Path::new(".") {
                    Self::walk_dir(&resolver, resolver.root(), &mut files)?;
                    continue;
                }
                let rel = Self::normalize_relative(rel)?;
                if is_snapshot_reserved(&rel) {
                    continue;
                }
                let abs = resolver
                    .resolve_without_links(&rel)
                    .map_err(RepoError::from)?;
                match std::fs::symlink_metadata(&abs) {
                    Ok(metadata) if metadata.is_dir() => {
                        Self::walk_dir(&resolver, &abs, &mut files)?;
                    }
                    Ok(metadata) if metadata.is_file() => files.push((rel, abs)),
                    Ok(_) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => {
                        return Err(RepoError::Io {
                            operation: "inspecting snapshot scope".into(),
                            path: abs,
                            reason: error.to_string(),
                        });
                    }
                }
            }
        }
        Ok(files)
    }

    fn walk_dir(
        resolver: &ProjectPathResolver,
        dir: &Path,
        files: &mut Vec<(PathBuf, PathBuf)>,
    ) -> Result<(), RepoError> {
        let entries = std::fs::read_dir(dir).map_err(|error| RepoError::Io {
            operation: "reading snapshot directory".into(),
            path: dir.to_path_buf(),
            reason: error.to_string(),
        })?;
        for entry in entries {
            let entry = entry.map_err(|error| RepoError::Io {
                operation: "reading snapshot directory entry".into(),
                path: dir.to_path_buf(),
                reason: error.to_string(),
            })?;
            let path = entry.path();
            let rel = path
                .strip_prefix(resolver.root())
                .map_err(|error| RepoError::InvalidPath {
                    path: path.clone(),
                    reason: format!("snapshot entry escaped repository root: {error}"),
                })?
                .to_path_buf();
            if is_snapshot_reserved(&rel) {
                continue;
            }
            let path = match resolver.resolve_without_links(&rel) {
                Ok(path) => path,
                Err(
                    ProjectPathError::InvalidPath { .. } | ProjectPathError::EscapesRoot { .. },
                ) => continue,
                Err(error) => return Err(error.into()),
            };
            let file_type = entry.file_type().map_err(|error| RepoError::Io {
                operation: "inspecting snapshot directory entry".into(),
                path: path.clone(),
                reason: error.to_string(),
            })?;
            if file_type.is_dir() {
                Self::walk_dir(resolver, &path, files)?;
            } else if file_type.is_file() {
                files.push((rel, path));
            }
        }
        Ok(())
    }
}

/// VCS/runtime metadata that a snapshot must never read into the content
/// store. The agent policy already hides these paths; a direct snapshot
/// (worker, undo, rollback) does not pass through that policy.
fn is_snapshot_reserved(path: &Path) -> bool {
    if is_reserved_repository_path(path) {
        return true;
    }
    path.components().next().is_some_and(|component| {
        matches!(component, Component::Normal(name)
            if name.eq_ignore_ascii_case(".git") || name.eq_ignore_ascii_case(".koteli"))
    })
}

#[async_trait]
impl SnapshotStore for FsSnapshotStore {
    async fn snapshot(
        &self,
        base_path: &Path,
        scope: &[PathBuf],
    ) -> Result<(SnapshotId, TreeId), RepoError> {
        let _guard = self.operation_lock.read().await;
        let files = Self::walk_files(base_path, scope)?;

        let mut entries = BTreeMap::new();
        for (rel_path, abs_path) in &files {
            let content = tokio::fs::read(abs_path)
                .await
                .map_err(|_| RepoError::FileNotFound(abs_path.clone()))?;
            let blob_id = self.content_store.store_blob(&content).await?;
            entries.insert(rel_path.clone(), blob_id);
        }

        let tree_id = self.tree_store.store_tree(&entries).await?;
        let snapshot_id = SnapshotId::new();

        self.snapshots
            .lock()
            .map_err(poisoned("snapshot store"))?
            .insert(
                snapshot_id,
                SnapshotRecord {
                    tree_id: tree_id.clone(),
                    base_path: base_path.to_path_buf(),
                },
            );

        Ok((snapshot_id, tree_id))
    }

    async fn empty_snapshot(&self, base_path: &Path) -> Result<(SnapshotId, TreeId), RepoError> {
        let _guard = self.operation_lock.read().await;
        let tree_id = self.tree_store.store_tree(&BTreeMap::new()).await?;
        let snapshot_id = SnapshotId::new();
        self.snapshots
            .lock()
            .map_err(poisoned("snapshot store"))?
            .insert(
                snapshot_id,
                SnapshotRecord {
                    tree_id: tree_id.clone(),
                    base_path: base_path.to_path_buf(),
                },
            );
        Ok((snapshot_id, tree_id))
    }

    async fn apply(&self, tree_id: &TreeId, base_path: &Path) -> Result<(), RepoError> {
        let _guard = self.operation_lock.write().await;
        let entries = self.tree_store.load_tree(tree_id).await?;
        let paths = ProjectPathResolver::new(base_path).map_err(RepoError::from)?;
        let base_path = paths.root().to_path_buf();

        let mut pending: Vec<(PathBuf, Vec<u8>)> = Vec::new();
        for (rel_path, blob_id) in &entries {
            let rel_path = Self::normalize_relative(rel_path)?;
            let content = self.content_store.load_blob(blob_id).await?;
            let abs_path = paths
                .resolve_without_links(&rel_path)
                .map_err(RepoError::from)?;
            pending.push((abs_path, content));
        }

        let transaction_dir =
            create_staging_dir(&base_path)
                .await
                .map_err(|error| RepoError::Io {
                    operation: "creating snapshot transaction directory".into(),
                    path: base_path.join(TRANSACTIONS_DIR),
                    reason: error.to_string(),
                })?;

        let mut staged = Vec::with_capacity(pending.len());
        for (index, (abs_path, content)) in pending.iter().enumerate() {
            let stage_path = transaction_dir.join(format!("stage-{index}"));
            if let Err(error) = crate::repository::write_durable(&stage_path, content).await {
                let _ = remove_staging_dir(&base_path, &transaction_dir).await;
                return Err(RepoError::Io {
                    operation: "staging snapshot file".into(),
                    path: abs_path.clone(),
                    reason: error.to_string(),
                });
            }
            staged.push((stage_path, abs_path.clone()));
        }

        let mut backups = Vec::new();
        for (index, (_, target)) in staged.iter().enumerate() {
            if tokio::fs::symlink_metadata(target).await.is_ok() {
                let backup = transaction_dir.join(format!("backup-{index}"));
                if let Err(error) = tokio::fs::rename(target, &backup).await {
                    let recovery = restore_backups(&backups).await;
                    if recovery.is_ok() {
                        let _ = remove_staging_dir(&base_path, &transaction_dir).await;
                    }
                    return Err(RepoError::Io {
                        operation: "backing up snapshot target".into(),
                        path: target.clone(),
                        reason: match recovery {
                            Ok(()) => error.to_string(),
                            Err(recovery_error) => format!(
                                "{error}; recovery also failed: {recovery_error}; backups retained at {}",
                                transaction_dir.display()
                            ),
                        },
                    });
                }
                backups.push((target.clone(), backup));
            }
        }

        let mut created_dirs: Vec<PathBuf> = Vec::new();
        let mut installed: Vec<PathBuf> = Vec::new();
        for (stage, target) in staged {
            if let Some(parent) = target.parent() {
                let mut missing = Vec::new();
                let mut current = parent;
                while current.starts_with(&base_path)
                    && current != base_path
                    && tokio::fs::symlink_metadata(current).await.is_err()
                {
                    missing.push(current.to_path_buf());
                    let Some(next) = current.parent() else {
                        break;
                    };
                    current = next;
                }
                for directory in missing.into_iter().rev() {
                    if let Err(error) = tokio::fs::create_dir(&directory).await {
                        for path in installed.iter().rev() {
                            let _ = remove_path_if_present(path).await;
                        }
                        let recovery = restore_backups(&backups).await;
                        for path in created_dirs.iter().rev() {
                            let _ = tokio::fs::remove_dir(path).await;
                        }
                        if recovery.is_ok() {
                            let _ = remove_staging_dir(&base_path, &transaction_dir).await;
                        }
                        return Err(RepoError::Io {
                            operation: "creating snapshot target directory".into(),
                            path: directory,
                            reason: match recovery {
                                Ok(()) => error.to_string(),
                                Err(recovery_error) => format!(
                                    "{error}; recovery also failed: {recovery_error}; backups retained at {}",
                                    transaction_dir.display()
                                ),
                            },
                        });
                    }
                    created_dirs.push(directory);
                }
            }
            if let Err(error) = tokio::fs::rename(&stage, &target).await {
                for path in installed.iter().rev() {
                    let _ = remove_path_if_present(path).await;
                }
                let recovery = restore_backups(&backups).await;
                for path in created_dirs.iter().rev() {
                    let _ = tokio::fs::remove_dir(path).await;
                }
                if recovery.is_ok() {
                    let _ = remove_staging_dir(&base_path, &transaction_dir).await;
                }
                return Err(RepoError::Io {
                    operation: "installing snapshot target".into(),
                    path: target,
                    reason: match recovery {
                        Ok(()) => error.to_string(),
                        Err(recovery_error) => format!(
                            "{error}; recovery also failed: {recovery_error}; backups retained at {}",
                            transaction_dir.display()
                        ),
                    },
                });
            }
            installed.push(target);
        }

        if let Err(error) = remove_staging_dir(&base_path, &transaction_dir).await {
            tracing::warn!(
                path = %transaction_dir.display(),
                "snapshot applied but transaction cleanup failed: {error}"
            );
        }

        Ok(())
    }

    async fn commit(&self, tree_id: TreeId, label: String) -> Result<CommitId, RepoError> {
        let _guard = self.commit_lock.lock().await;
        self.tree_store.load_tree(&tree_id).await?;
        let parent = {
            let commits = self.commits.lock().map_err(poisoned("commit log"))?;
            commits.last().map(|c| c.commit_id)
        };

        let entry = CommitEntry {
            commit_id: CommitId::new(),
            parent,
            tree_id,
            timestamp: Utc::now(),
            label,
        };
        let commit_id = entry.commit_id;

        let mut line = serde_json::to_vec(&entry).map_err(|error| RepoError::Io {
            operation: "encoding commit log entry".into(),
            path: self.commits_path.clone(),
            reason: error.to_string(),
        })?;
        line.push(b'\n');
        if let Some(parent) = self.commits_path.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|error| RepoError::Io {
                    operation: "creating commit log directory".into(),
                    path: parent.to_path_buf(),
                    reason: error.to_string(),
                })?;
        }
        let mut file = tokio::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.commits_path)
            .await
            .map_err(|error| RepoError::Io {
                operation: "opening commit log".into(),
                path: self.commits_path.clone(),
                reason: error.to_string(),
            })?;
        file.write_all(&line).await.map_err(|error| RepoError::Io {
            operation: "writing commit log".into(),
            path: self.commits_path.clone(),
            reason: error.to_string(),
        })?;
        file.flush().await.map_err(|error| RepoError::Io {
            operation: "flushing commit log".into(),
            path: self.commits_path.clone(),
            reason: error.to_string(),
        })?;
        // WHY: the commit is reported as made once this returns; without a
        // sync a crash can lose the entry, or leave it half-written.
        file.sync_data().await.map_err(|error| RepoError::Io {
            operation: "syncing commit log".into(),
            path: self.commits_path.clone(),
            reason: error.to_string(),
        })?;

        self.commits
            .lock()
            .map_err(poisoned("commit log"))?
            .push(entry);
        Ok(commit_id)
    }

    async fn rollback(&self, snapshot_id: &SnapshotId) -> Result<(), RepoError> {
        let record = self
            .snapshots
            .lock()
            .map_err(poisoned("snapshot store"))?
            .get(snapshot_id)
            .cloned()
            .ok_or_else(|| RepoError::RollbackFailed {
                snapshot: *snapshot_id,
                reason: "snapshot not found".into(),
            })?;

        self.apply(&record.tree_id, &record.base_path).await
    }

    async fn log(&self) -> Result<Vec<CommitEntry>, RepoError> {
        let commits = self.commits.lock().map_err(poisoned("commit log"))?;
        Ok(commits.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_store() -> (tempfile::TempDir, FsSnapshotStore) {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();

        let cs: Arc<dyn ContentStore> = Arc::new(
            crate::repository::store::FsContentStore::new(data_dir.join("cs"), None).unwrap(),
        );
        let ts: Arc<dyn TreeStore> =
            Arc::new(crate::repository::store::FsTreeStore::new(data_dir.join("ts")).unwrap());
        let ss = FsSnapshotStore::new(data_dir, cs, ts).unwrap();
        (dir, ss)
    }

    #[tokio::test]
    async fn snapshot_and_apply_roundtrip() {
        let (dir, ss) = test_store();
        let work = dir.path().join("work");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("hello.txt"), b"world").unwrap();

        let (snap_id, _tree_id) = ss.snapshot(&work, &[]).await.unwrap();

        std::fs::write(work.join("hello.txt"), b"modified").unwrap();
        ss.rollback(&snap_id).await.unwrap();

        let content = std::fs::read(work.join("hello.txt")).unwrap();
        assert_eq!(content, b"world");
    }

    #[tokio::test]
    async fn snapshot_skips_vcs_and_runtime_metadata() {
        let (dir, ss) = test_store();
        let work = dir.path().join("work");
        std::fs::create_dir_all(work.join("src")).unwrap();
        std::fs::create_dir_all(work.join(".git")).unwrap();
        std::fs::create_dir_all(work.join(".koteli")).unwrap();
        std::fs::write(work.join("src/main.rs"), b"fn main() {}").unwrap();
        std::fs::write(work.join(".git/config"), b"[core]").unwrap();
        std::fs::write(work.join(".koteli/agents.toml"), b"[default]").unwrap();

        ss.snapshot(&work, &[]).await.unwrap();

        let tree_dir = dir.path().join("data/ts/trees");
        let tree = std::fs::read_dir(tree_dir)
            .unwrap()
            .next()
            .expect("the snapshot wrote a tree")
            .unwrap()
            .path();
        let tree = std::fs::read_to_string(tree).unwrap();
        assert!(!tree.contains(".git/"), "{tree}");
        assert!(!tree.contains(".koteli/"), "{tree}");
        assert!(tree.contains("src/main.rs"), "{tree}");
    }

    #[tokio::test]
    async fn commit_chain() {
        let (dir, ss) = test_store();
        let work = dir.path().join("work");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("f.txt"), b"v1").unwrap();

        let (_snap_id, tree_id) = ss.snapshot(&work, &[]).await.unwrap();
        let c1 = ss.commit(tree_id.clone(), "first".into()).await.unwrap();

        std::fs::write(work.join("f.txt"), b"v2").unwrap();
        let (_snap_id2, tree_id2) = ss.snapshot(&work, &[]).await.unwrap();
        let c2 = ss.commit(tree_id2, "second".into()).await.unwrap();

        let log = ss.log().await.unwrap();
        assert_eq!(log.len(), 2);
        assert_eq!(log[0].commit_id, c1);
        assert_eq!(log[1].commit_id, c2);
        assert_eq!(log[1].parent, Some(c1));
    }

    #[tokio::test]
    async fn commits_persist_across_store_instances() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();

        let cs: Arc<dyn ContentStore> = Arc::new(
            crate::repository::store::FsContentStore::new(data_dir.join("cs"), None).unwrap(),
        );
        let ts: Arc<dyn TreeStore> =
            Arc::new(crate::repository::store::FsTreeStore::new(data_dir.join("ts")).unwrap());

        let ss1 = FsSnapshotStore::new(data_dir.clone(), cs.clone(), ts.clone()).unwrap();
        let work = dir.path().join("work");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("f.txt"), b"v1").unwrap();
        let (_snap, tree) = ss1.snapshot(&work, &[]).await.unwrap();
        let c1 = ss1.commit(tree, "persistent".into()).await.unwrap();
        drop(ss1);

        let ss2 = FsSnapshotStore::new(data_dir, cs, ts).unwrap();
        let log = ss2.log().await.unwrap();
        assert_eq!(log.len(), 1);
        assert_eq!(log[0].commit_id, c1);
        assert_eq!(log[0].label, "persistent");
    }
}
