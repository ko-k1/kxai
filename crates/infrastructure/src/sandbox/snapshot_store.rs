use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use kxai_shared::error::RepoError;
use kxai_shared::id::{CommitId, SnapshotId};
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;

use super::content_store::ContentStore;
use super::tree_store::{TreeId, TreeStore};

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
}

impl FsSnapshotStore {
    pub fn new(
        data_dir: PathBuf,
        content_store: Arc<dyn ContentStore>,
        tree_store: Arc<dyn TreeStore>,
    ) -> std::io::Result<Self> {
        let snapshots_dir = data_dir.join("snapshots");
        std::fs::create_dir_all(&snapshots_dir)?;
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
                            eprintln!("warning: skipping corrupt commit entry: {e}");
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
        })
    }

    pub fn base_path(&self) -> &Path {
        &self.base_path
    }

    fn walk_files(base: &Path, scope: &[PathBuf]) -> Vec<(PathBuf, PathBuf)> {
        let mut files = Vec::new();
        if scope.is_empty() {
            Self::walk_dir(base, base, &mut files);
        } else {
            for rel in scope {
                let abs = if rel.is_absolute() {
                    rel.clone()
                } else {
                    base.join(rel)
                };
                if abs.is_dir() {
                    Self::walk_dir(base, &abs, &mut files);
                } else if abs.exists() {
                    let rel_path = abs.strip_prefix(base).unwrap_or(&abs).to_path_buf();
                    files.push((rel_path, abs));
                }
            }
        }
        files
    }

    fn walk_dir(base: &Path, dir: &Path, files: &mut Vec<(PathBuf, PathBuf)>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                Self::walk_dir(base, &path, files);
            } else if path.is_file() {
                let rel = path.strip_prefix(base).unwrap_or(&path).to_path_buf();
                files.push((rel, path));
            }
        }
    }
}

#[async_trait]
impl SnapshotStore for FsSnapshotStore {
    async fn snapshot(
        &self,
        base_path: &Path,
        scope: &[PathBuf],
    ) -> Result<(SnapshotId, TreeId), RepoError> {
        let files = Self::walk_files(base_path, scope);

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

        self.snapshots.lock().unwrap().insert(
            snapshot_id,
            SnapshotRecord {
                tree_id: tree_id.clone(),
                base_path: base_path.to_path_buf(),
            },
        );

        Ok((snapshot_id, tree_id))
    }

    async fn apply(&self, tree_id: &TreeId, base_path: &Path) -> Result<(), RepoError> {
        let entries = self.tree_store.load_tree(tree_id).await?;

        let mut pending: Vec<(PathBuf, Vec<u8>)> = Vec::new();
        for (rel_path, blob_id) in &entries {
            let content = self.content_store.load_blob(blob_id).await?;
            let abs_path = base_path.join(rel_path);
            pending.push((abs_path, content));
        }

        for (abs_path, content) in &pending {
            if let Some(parent) = abs_path.parent() {
                tokio::fs::create_dir_all(parent)
                    .await
                    .map_err(|e| RepoError::FileNotFound(PathBuf::from(e.to_string())))?;
            }
            let tmp_path = abs_path.with_extension("kxai-tmp");
            tokio::fs::write(&tmp_path, content)
                .await
                .map_err(|e| RepoError::FileNotFound(PathBuf::from(e.to_string())))?;
        }

        for (abs_path, _) in &pending {
            let tmp_path = abs_path.with_extension("kxai-tmp");
            tokio::fs::rename(&tmp_path, abs_path).await.map_err(|e| {
                RepoError::FileNotFound(PathBuf::from(format!("atomic rename failed: {e}")))
            })?;
        }

        Ok(())
    }

    async fn commit(&self, tree_id: TreeId, label: String) -> Result<CommitId, RepoError> {
        let parent = {
            let commits = self.commits.lock().unwrap();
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

        let line =
            serde_json::to_string(&entry).map_err(|e| RepoError::LockPoisoned(e.to_string()))?;
        let mut file = tokio::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.commits_path)
            .await
            .map_err(|e| RepoError::FileNotFound(PathBuf::from(e.to_string())))?;
        file.write_all(line.as_bytes())
            .await
            .map_err(|e| RepoError::FileNotFound(PathBuf::from(e.to_string())))?;
        file.write_all(b"\n")
            .await
            .map_err(|e| RepoError::FileNotFound(PathBuf::from(e.to_string())))?;
        file.flush()
            .await
            .map_err(|e| RepoError::FileNotFound(PathBuf::from(e.to_string())))?;

        self.commits.lock().unwrap().push(entry);
        Ok(commit_id)
    }

    async fn rollback(&self, snapshot_id: &SnapshotId) -> Result<(), RepoError> {
        let record = self
            .snapshots
            .lock()
            .unwrap()
            .get(snapshot_id)
            .cloned()
            .ok_or_else(|| RepoError::RollbackFailed {
                snapshot: *snapshot_id,
                reason: "snapshot not found".into(),
            })?;

        self.apply(&record.tree_id, &record.base_path).await
    }

    async fn log(&self) -> Result<Vec<CommitEntry>, RepoError> {
        let commits = self.commits.lock().unwrap();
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
            crate::sandbox::content_store::FsContentStore::new(data_dir.join("cs"), None).unwrap(),
        );
        let ts: Arc<dyn TreeStore> =
            Arc::new(crate::sandbox::tree_store::FsTreeStore::new(data_dir.join("ts")).unwrap());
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
            crate::sandbox::content_store::FsContentStore::new(data_dir.join("cs"), None).unwrap(),
        );
        let ts: Arc<dyn TreeStore> =
            Arc::new(crate::sandbox::tree_store::FsTreeStore::new(data_dir.join("ts")).unwrap());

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
