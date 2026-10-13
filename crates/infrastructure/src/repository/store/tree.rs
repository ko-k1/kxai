//! Content-addressed repository tree storage and diffing.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use koteli_core::repository::validate_workspace_path;
use koteli_shared::error::RepoError;
use koteli_shared::id::SnapshotId;
use serde::{Deserialize, Serialize};

use super::content::BlobId;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TreeId(pub String);

impl TreeId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TreeDiffEntry {
    pub path: PathBuf,
    pub kind: TreeDiffKind,
    pub old_blob: Option<BlobId>,
    pub new_blob: Option<BlobId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TreeDiffKind {
    Added,
    Removed,
    Modified,
}

#[async_trait]
pub trait TreeStore: Send + Sync {
    async fn store_tree(&self, entries: &BTreeMap<PathBuf, BlobId>) -> Result<TreeId, RepoError>;
    async fn load_tree(&self, id: &TreeId) -> Result<BTreeMap<PathBuf, BlobId>, RepoError>;
    async fn tree_exists(&self, id: &TreeId) -> Result<bool, RepoError>;
    async fn diff(&self, from: &TreeId, to: &TreeId) -> Result<Vec<TreeDiffEntry>, RepoError>;
}

fn canonical_json(entries: &BTreeMap<PathBuf, BlobId>) -> Result<Vec<u8>, RepoError> {
    let mut normalized = BTreeMap::new();
    for (path, blob_id) in entries {
        let path = validate_workspace_path(path)?;
        let serialized = normalize_path(&path);
        if normalized.insert(serialized.clone(), blob_id).is_some() {
            return Err(RepoError::InvalidPath {
                path,
                reason: "tree contains duplicate normalized paths".into(),
            });
        }
    }
    let pairs: Vec<SerializedEntry> = normalized
        .into_iter()
        .map(|(path, blob_id)| SerializedEntry {
            path,
            blob: blob_id.0.clone(),
        })
        .collect();
    serde_json::to_vec(&pairs).map_err(|e| {
        RepoError::FileNotFound(PathBuf::from(format!("tree serialization failed: {e}")))
    })
}

fn normalize_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn denormalize_path(s: &str) -> PathBuf {
    PathBuf::from(s)
}

#[derive(Serialize, Deserialize)]
struct SerializedEntry {
    path: String,
    blob: String,
}

fn parse_json(data: &[u8]) -> Result<BTreeMap<PathBuf, BlobId>, RepoError> {
    let pairs: Vec<SerializedEntry> = serde_json::from_slice(data).map_err(|e| {
        RepoError::FileNotFound(PathBuf::from(format!("tree deserialization failed: {e}")))
    })?;
    let mut map = BTreeMap::new();
    for entry in pairs {
        let serialized_path = denormalize_path(&entry.path);
        let path = validate_workspace_path(&serialized_path)?;
        if map.insert(path.clone(), BlobId(entry.blob)).is_some() {
            return Err(RepoError::InvalidPath {
                path,
                reason: "serialized tree contains duplicate normalized paths".into(),
            });
        }
    }
    Ok(map)
}

pub struct FsTreeStore {
    trees_path: PathBuf,
}

impl FsTreeStore {
    pub fn new(data_dir: PathBuf) -> std::io::Result<Self> {
        // WHY: created by the first tree written, not by opening the store.
        let trees_path = data_dir.join("trees");
        Ok(Self { trees_path })
    }

    fn tree_path(&self, id: &TreeId) -> Result<PathBuf, RepoError> {
        if id.0.len() != 64 || !id.0.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(RepoError::InvalidPath {
                path: PathBuf::from(&id.0),
                reason: "tree ID must be a 64-character hexadecimal hash".into(),
            });
        }
        Ok(self.trees_path.join(format!("{}.tree", id.0)))
    }
}

#[async_trait]
impl TreeStore for FsTreeStore {
    async fn store_tree(&self, entries: &BTreeMap<PathBuf, BlobId>) -> Result<TreeId, RepoError> {
        let json = canonical_json(entries)?;
        let hash = blake3::hash(&json);
        let id = TreeId(hash.to_hex().to_string());
        let path = self.tree_path(&id)?;
        if path.exists() {
            self.load_tree(&id).await?;
        } else {
            tokio::fs::create_dir_all(&self.trees_path)
                .await
                .map_err(|error| RepoError::Io {
                    operation: "creating tree store".into(),
                    path: self.trees_path.clone(),
                    reason: error.to_string(),
                })?;
            let temporary = self.trees_path.join(format!(".{}.tmp", SnapshotId::new()));
            crate::repository::write_durable(&temporary, &json)
                .await
                .map_err(|error| RepoError::Io {
                    operation: "writing temporary repository tree".into(),
                    path: temporary.clone(),
                    reason: error.to_string(),
                })?;
            if let Err(error) = tokio::fs::rename(&temporary, &path).await {
                let destination_exists = tokio::fs::symlink_metadata(&path).await.is_ok();
                let _ = tokio::fs::remove_file(&temporary).await;
                if destination_exists {
                    self.load_tree(&id).await?;
                } else {
                    return Err(RepoError::Io {
                        operation: "installing repository tree".into(),
                        path,
                        reason: error.to_string(),
                    });
                }
            }
        }
        Ok(id)
    }

    async fn load_tree(&self, id: &TreeId) -> Result<BTreeMap<PathBuf, BlobId>, RepoError> {
        let path = self.tree_path(id)?;
        let data = tokio::fs::read(&path).await.map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                RepoError::FileNotFound(path.clone())
            } else {
                RepoError::Io {
                    operation: "reading repository tree".into(),
                    path: path.clone(),
                    reason: error.to_string(),
                }
            }
        })?;
        let actual = blake3::hash(&data).to_hex().to_string();
        if actual != id.0 {
            return Err(RepoError::CorruptTree {
                id: id.0.clone(),
                actual,
            });
        }
        parse_json(&data)
    }

    async fn tree_exists(&self, id: &TreeId) -> Result<bool, RepoError> {
        Ok(self.tree_path(id)?.exists())
    }

    async fn diff(&self, from: &TreeId, to: &TreeId) -> Result<Vec<TreeDiffEntry>, RepoError> {
        let from_entries = self.load_tree(from).await?;
        let to_entries = self.load_tree(to).await?;

        let mut diffs = Vec::new();

        for (path, from_blob) in &from_entries {
            match to_entries.get(path) {
                Some(to_blob) if to_blob != from_blob => {
                    diffs.push(TreeDiffEntry {
                        path: path.clone(),
                        kind: TreeDiffKind::Modified,
                        old_blob: Some(from_blob.clone()),
                        new_blob: Some(to_blob.clone()),
                    });
                }
                None => {
                    diffs.push(TreeDiffEntry {
                        path: path.clone(),
                        kind: TreeDiffKind::Removed,
                        old_blob: Some(from_blob.clone()),
                        new_blob: None,
                    });
                }
                _ => {}
            }
        }

        for (path, to_blob) in &to_entries {
            if !from_entries.contains_key(path) {
                diffs.push(TreeDiffEntry {
                    path: path.clone(),
                    kind: TreeDiffKind::Added,
                    old_blob: None,
                    new_blob: Some(to_blob.clone()),
                });
            }
        }

        diffs.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(diffs)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    fn test_store() -> (tempfile::TempDir, FsTreeStore) {
        let dir = tempfile::tempdir().unwrap();
        let ts = FsTreeStore::new(dir.path().to_path_buf()).unwrap();
        (dir, ts)
    }

    #[tokio::test]
    async fn store_and_load_tree() {
        let (_dir, ts) = test_store();
        let mut entries = BTreeMap::new();
        entries.insert(PathBuf::from("src/lib.rs"), BlobId::new(b"hello"));
        entries.insert(PathBuf::from("Cargo.toml"), BlobId::new(b"world"));

        let id = ts.store_tree(&entries).await.unwrap();
        let loaded = ts.load_tree(&id).await.unwrap();
        assert_eq!(entries, loaded);
    }

    #[tokio::test]
    async fn deterministic_tree_id() {
        let (_dir, ts) = test_store();
        let mut entries = BTreeMap::new();
        entries.insert(PathBuf::from("a.txt"), BlobId::new(b"x"));
        entries.insert(PathBuf::from("b.txt"), BlobId::new(b"y"));

        let id1 = ts.store_tree(&entries).await.unwrap();
        let id2 = ts.store_tree(&entries).await.unwrap();
        assert_eq!(id1, id2);
    }

    #[tokio::test]
    async fn rejects_malformed_tree_id_before_filesystem_access() {
        let (_dir, store) = test_store();

        let error = store
            .load_tree(&TreeId("../outside".into()))
            .await
            .unwrap_err();

        assert!(matches!(error, RepoError::InvalidPath { .. }));
    }

    #[tokio::test]
    async fn rejects_escaping_and_reserved_tree_entries() {
        let (_dir, store) = test_store();
        for path in ["../outside", ".KOTELI/STORE/blob"] {
            let mut entries = BTreeMap::new();
            entries.insert(PathBuf::from(path), BlobId::new(b"value"));

            let error = store.store_tree(&entries).await.unwrap_err();

            assert!(matches!(error, RepoError::InvalidPath { .. }), "{path}");
        }
    }

    #[tokio::test]
    async fn detects_corrupt_tree_content() {
        let (dir, store) = test_store();
        let id = store.store_tree(&BTreeMap::new()).await.unwrap();
        std::fs::write(
            dir.path().join("trees").join(format!("{}.tree", id.0)),
            b"[] ",
        )
        .unwrap();

        let error = store.load_tree(&id).await.unwrap_err();

        assert!(matches!(error, RepoError::CorruptTree { .. }));
    }

    #[tokio::test]
    async fn diff_detects_add_remove_modify() {
        let (_dir, ts) = test_store();

        let mut from = BTreeMap::new();
        from.insert(PathBuf::from("keep.txt"), BlobId::new(b"same"));
        from.insert(PathBuf::from("remove.txt"), BlobId::new(b"bye"));
        from.insert(PathBuf::from("modify.txt"), BlobId::new(b"old"));

        let from_id = ts.store_tree(&from).await.unwrap();

        let mut to = BTreeMap::new();
        to.insert(PathBuf::from("keep.txt"), BlobId::new(b"same"));
        to.insert(PathBuf::from("add.txt"), BlobId::new(b"new"));
        to.insert(PathBuf::from("modify.txt"), BlobId::new(b"new"));

        let to_id = ts.store_tree(&to).await.unwrap();

        let diffs = ts.diff(&from_id, &to_id).await.unwrap();
        assert_eq!(diffs.len(), 3);

        let kinds: Vec<&str> = diffs
            .iter()
            .map(|d| match d.kind {
                TreeDiffKind::Added => "add",
                TreeDiffKind::Removed => "remove",
                TreeDiffKind::Modified => "modify",
            })
            .collect();

        assert!(kinds.contains(&"add"));
        assert!(kinds.contains(&"remove"));
        assert!(kinds.contains(&"modify"));
    }
}
