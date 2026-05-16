use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use kxai_shared::error::RepoError;
use kxai_shared::event::{ChangeProposal, ChangeType, FileChange, FileEntry, RepoSnapshot};
use kxai_shared::id::{CommitId, ProposalId, SnapshotId};

use crate::repository::Repository;
use crate::sandbox::content_store::{ContentStore, FsContentStore};
use crate::sandbox::snapshot_store::{FsSnapshotStore, SnapshotStore};
use crate::sandbox::tree_store::{FsTreeStore, TreeStore};

pub struct FilesystemRepository {
    base_path: PathBuf,
    proposals: Mutex<HashMap<ProposalId, ChangeProposal>>,
    snapshots: Mutex<HashMap<SnapshotId, RepoSnapshot>>,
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

    fn resolve(&self, path: &Path) -> Result<PathBuf, RepoError> {
        let joined = self.base_path.join(path);

        match joined.canonicalize() {
            Ok(canonical) if canonical.starts_with(&self.base_path) => Ok(canonical),
            Ok(_) => Err(RepoError::FileNotFound(path.to_path_buf())),
            Err(_) => {
                let parent = joined.parent().unwrap_or(&self.base_path);
                match parent.canonicalize() {
                    Ok(canonical_parent) => {
                        let resolved = canonical_parent.join(joined.file_name().unwrap_or_default());
                        if resolved.starts_with(&self.base_path) {
                            Ok(resolved)
                        } else {
                            Err(RepoError::FileNotFound(path.to_path_buf()))
                        }
                    }
                    Err(_) => {
                        // Parent dir doesn't exist yet; verify structurally
                        if joined.starts_with(&self.base_path) {
                            Ok(joined)
                        } else {
                            Err(RepoError::FileNotFound(path.to_path_buf()))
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
            let Ok(entries) = std::fs::read_dir(&dir) else { continue };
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
}

#[async_trait]
impl Repository for FilesystemRepository {
    async fn read_file(&self, path: &PathBuf) -> Result<Vec<u8>, RepoError> {
        let resolved = self.resolve(path)?;
        tokio::fs::read(&resolved)
            .await
            .map_err(|_| RepoError::FileNotFound(path.clone()))
    }

    async fn write_file(&self, path: &PathBuf, content: &[u8]) -> Result<(), RepoError> {
        let resolved = self.resolve(path)?;
        if let Some(parent) = resolved.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|_| RepoError::FileNotFound(path.clone()))?;
        }
        let tmp_path = resolved.with_extension("kxai-tmp");
        tokio::fs::write(&tmp_path, content)
            .await
            .map_err(|_| RepoError::FileNotFound(path.clone()))?;
        tokio::fs::rename(&tmp_path, &resolved)
            .await
            .map_err(|_| RepoError::FileNotFound(path.clone()))?;

        self.content_store.store_blob(content).await?;
        Ok(())
    }

    async fn snapshot(&self, scope: &[PathBuf]) -> Result<RepoSnapshot, RepoError> {
        let (snapshot_id, tree_id) = self.snapshot_store.snapshot(&self.base_path, scope).await?;

        let tree_entries = self.tree_store.load_tree(&tree_id).await?;

        let mut entries = HashMap::new();
        for (rel_path, blob_id) in &tree_entries {
            let content = self.content_store.load_blob(blob_id).await?;
            entries.insert(
                rel_path.to_string_lossy().to_string(),
                FileEntry {
                    hash: blob_id.0.clone(),
                    size: content.len() as u64,
                },
            );
        }

        let snapshot = RepoSnapshot {
            id: snapshot_id,
            parent: None,
            files: entries,
        };

        self.snapshots
            .lock()
            .unwrap()
            .insert(snapshot.id, snapshot.clone());
        self.snapshot_tree_map
            .lock()
            .unwrap()
            .insert(snapshot.id, tree_id);

        Ok(snapshot)
    }

    async fn propose_change(&self, proposal: ChangeProposal) -> Result<(), RepoError> {
        let mut proposals = self.proposals.lock().unwrap();
        proposals.insert(proposal.id, proposal);
        Ok(())
    }

    async fn commit(&self, proposal_id: ProposalId) -> Result<CommitId, RepoError> {
        let proposal = {
            let proposals = self.proposals.lock().unwrap();
            proposals
                .get(&proposal_id)
                .cloned()
                .ok_or_else(|| RepoError::FileNotFound(PathBuf::from("proposal not found")))?
        };

        for change in &proposal.changes {
            let path = PathBuf::from(&change.path);
            let resolved = self.base_path.join(&path);

            match change.change_type {
                ChangeType::Create | ChangeType::Modify => {
                    if let Some(parent) = resolved.parent() {
                        tokio::fs::create_dir_all(parent)
                            .await
                            .map_err(|_| RepoError::FileNotFound(path.clone()))?;
                    }
                    let tmp_path = resolved.with_extension("kxai-tmp");
                    tokio::fs::write(&tmp_path, &change.new_content)
                        .await
                        .map_err(|_| RepoError::FileNotFound(path.clone()))?;
                    tokio::fs::rename(&tmp_path, &resolved)
                        .await
                        .map_err(|_| RepoError::FileNotFound(path.clone()))?;
                }
                ChangeType::Delete => {
                    if resolved.exists() {
                        tokio::fs::remove_file(&resolved)
                            .await
                            .map_err(|_| RepoError::FileNotFound(path))?;
                    }
                }
                ChangeType::Rename => {
                    return Err(RepoError::FileNotFound(path));
                }
            }
        }

        let commit_id = CommitId::new();

        if let Ok((_snap_id, _tree_id)) = self
            .snapshot_store
            .snapshot(&self.base_path, &[])
            .await
        {
            let _ = self
                .snapshot_store
                .commit(_tree_id, format!("proposal {}", proposal_id))
                .await;
        }

        Ok(commit_id)
    }

    async fn rollback(&self, snapshot: RepoSnapshot) -> Result<(), RepoError> {
        self.snapshot_store
            .rollback(&snapshot.id)
            .await
            .map_err(|_| RepoError::RollbackFailed {
                snapshot: snapshot.id,
                reason: "snapshot store rollback failed".into(),
            })?;

        for (path_str, entry) in &snapshot.files {
            let path = PathBuf::from(path_str);
            let resolved = self.base_path.join(&path);
            if resolved.exists() {
                let current = tokio::fs::read(&resolved).await.unwrap_or_default();
                let current_hash = Self::hash_content(&current);
                if current_hash == entry.hash {
                    continue;
                }
            }
            if let Ok(content) = self.content_store.load_blob(
                &crate::sandbox::content_store::BlobId(entry.hash.clone()),
            ).await {
                let tmp_path = resolved.with_extension("kxai-tmp");
                let _ = tokio::fs::write(&tmp_path, &content).await;
                let _ = tokio::fs::rename(&tmp_path, &resolved).await;
            }
        }

        let mut seen_paths: HashMap<PathBuf, bool> = HashMap::new();
        for path_str in snapshot.files.keys() {
            seen_paths.insert(PathBuf::from(path_str), true);
        }
        let all_files = self.walk_files(&self.base_path);
        for abs_path in all_files {
            if let Ok(rel) = abs_path.strip_prefix(&self.base_path) {
                if !seen_paths.contains_key(rel) {
                    let _ = tokio::fs::remove_file(&abs_path).await;
                }
            }
        }

        Ok(())
    }

    async fn exists(&self, path: &PathBuf) -> Result<bool, RepoError> {
        let resolved = self.resolve(path)?;
        Ok(resolved.exists())
    }

    async fn glob(&self, pattern: &str) -> Result<Vec<PathBuf>, RepoError> {
        let all_files = self.walk_files(&self.base_path);
        let globber = globset::Glob::new(pattern)
            .map_err(|_| RepoError::FileNotFound(PathBuf::from("invalid glob pattern")))?;
        let matcher = globber.compile_matcher();

        Ok(all_files
            .into_iter()
            .filter(|p| {
                let rel = p.strip_prefix(&self.base_path).unwrap_or(p);
                matcher.is_match(rel)
            })
            .map(|p| p.strip_prefix(&self.base_path).unwrap_or(&p).to_path_buf())
            .collect())
    }

    async fn diff(&self, from: &SnapshotId, to: &SnapshotId) -> Result<Vec<FileChange>, RepoError> {
        let from_tree = self
            .snapshot_tree_map
            .lock()
            .unwrap()
            .get(from)
            .cloned()
            .ok_or_else(|| RepoError::FileNotFound(PathBuf::from("from snapshot not found")))?;
        let to_tree = self
            .snapshot_tree_map
            .lock()
            .unwrap()
            .get(to)
            .cloned()
            .ok_or_else(|| RepoError::FileNotFound(PathBuf::from("to snapshot not found")))?;

        let tree_diffs = self.tree_store.diff(&from_tree, &to_tree).await?;

        let mut changes = Vec::new();
        for diff_entry in tree_diffs {
            let change = match diff_entry.kind {
                crate::sandbox::tree_store::TreeDiffKind::Added => FileChange {
                    path: diff_entry.path.to_string_lossy().to_string(),
                    old_hash: None,
                    new_content: self
                        .content_store
                        .load_blob(&diff_entry.new_blob.unwrap())
                        .await?,
                    change_type: ChangeType::Create,
                },
                crate::sandbox::tree_store::TreeDiffKind::Modified => FileChange {
                    path: diff_entry.path.to_string_lossy().to_string(),
                    old_hash: diff_entry.old_blob.map(|b| b.0),
                    new_content: self
                        .content_store
                        .load_blob(&diff_entry.new_blob.unwrap())
                        .await?,
                    change_type: ChangeType::Modify,
                },
                crate::sandbox::tree_store::TreeDiffKind::Removed => FileChange {
                    path: diff_entry.path.to_string_lossy().to_string(),
                    old_hash: diff_entry.old_blob.map(|b| b.0),
                    new_content: vec![],
                    change_type: ChangeType::Delete,
                },
            };
            changes.push(change);
        }

        Ok(changes)
    }
}

impl FilesystemRepository {
    pub fn base_path(&self) -> &Path {
        &self.base_path
    }

    pub fn create(base_path: PathBuf, sandbox: Option<crate::sandbox::SandboxConfig>) -> Self {
        let data_dir = base_path.join(".kxai-store");
        std::fs::create_dir_all(&data_dir).expect("failed to create .kxai-store");

        let max_blob_size = sandbox.and_then(|s| s.max_blob_size);
        let cs: Arc<dyn ContentStore> =
            Arc::new(FsContentStore::new(data_dir.join("blobs"), max_blob_size).expect("failed to create ContentStore"));
        let ts: Arc<dyn TreeStore> =
            Arc::new(FsTreeStore::new(data_dir.join("trees")).expect("failed to create TreeStore"));
        let ss: Arc<dyn SnapshotStore> =
            Arc::new(FsSnapshotStore::new(data_dir, cs.clone(), ts.clone()).expect("failed to create SnapshotStore"));

        Self::new(base_path, ss, ts, cs)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::sandbox::content_store::FsContentStore;
    use crate::sandbox::snapshot_store::FsSnapshotStore;
    use crate::sandbox::tree_store::FsTreeStore;

    use kxai_shared::capability::{Action, Capability, ResourcePattern};
    use kxai_shared::id::{AgentId, TaskId};

    use super::*;

    use crate::capability::CapabilityEnforcer;
    use crate::repository::Repository;

    fn test_repo() -> (tempfile::TempDir, FilesystemRepository) {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join(".kxai");
        std::fs::create_dir_all(&data_dir).unwrap();
        let base = dir.path().join("repo");
        std::fs::create_dir_all(&base).unwrap();

        let cs: Arc<dyn ContentStore> = Arc::new(FsContentStore::new(data_dir.join("blobs"), None).unwrap());
        let ts: Arc<dyn TreeStore> = Arc::new(
            FsTreeStore::new(data_dir.join("trees")).unwrap(),
        );
        let ss: Arc<dyn SnapshotStore> = Arc::new(
            FsSnapshotStore::new(data_dir, cs.clone(), ts.clone()).unwrap(),
        );

        let repo = FilesystemRepository::new(base, ss, ts, cs);
        (dir, repo)
    }

    #[tokio::test]
    async fn snapshot_and_rollback_restores_files() {
        let (_dir, repo) = test_repo();
        let path = PathBuf::from("test.txt");

        repo.write_file(&path, b"original").await.unwrap();
        let snap = repo.snapshot(&[path.clone()]).await.unwrap();

        repo.write_file(&path, b"modified").await.unwrap();

        let content_after_mod = repo.read_file(&path).await.unwrap();
        assert_eq!(content_after_mod, b"modified");

        repo.rollback(snap).await.unwrap();

        let content_after_rollback = repo.read_file(&path).await.unwrap();
        assert_eq!(content_after_rollback, b"original");
    }

    #[tokio::test]
    async fn atomic_write_uses_temp_rename() {
        let (_dir, repo) = test_repo();
        let path = PathBuf::from("atomic.txt");

        repo.write_file(&path, b"atomic content").await.unwrap();

        let content = repo.read_file(&path).await.unwrap();
        assert_eq!(content, b"atomic content");

        let resolved = repo.base_path().join(&path);
        let tmp_path = resolved.with_extension("kxai-tmp");
        assert!(!tmp_path.exists(), "temp file should be cleaned up after write");
    }

    #[tokio::test]
    async fn sandbox_full_lifecycle() {
        let (_dir, repo) = test_repo();

        repo.write_file(&PathBuf::from("src/main.rs"), b"fn main() {}")
            .await
            .unwrap();
        repo.write_file(&PathBuf::from("src/lib.rs"), b"pub fn helper() {}")
            .await
            .unwrap();

        let snap = repo
            .snapshot(&[
                PathBuf::from("src/main.rs"),
                PathBuf::from("src/lib.rs"),
            ])
            .await
            .unwrap();

        let proposal_id = ProposalId::new();
        let proposal = ChangeProposal {
            id: proposal_id,
            task_id: TaskId::new(),
            agent_id: AgentId::new(),
            based_on_snapshot: snap.id,
            changes: vec![
                FileChange {
                    path: "src/main.rs".into(),
                    old_hash: None,
                    new_content: b"fn main() { helper(); }".to_vec(),
                    change_type: ChangeType::Modify,
                },
                FileChange {
                    path: "src/lib.rs".into(),
                    old_hash: None,
                    new_content: b"pub fn helper() -> i32 { 42 }".to_vec(),
                    change_type: ChangeType::Modify,
                },
            ],
            reasoning: "add helper return value".into(),
        };
        repo.propose_change(proposal).await.unwrap();
        let _ = repo.commit(proposal_id).await.unwrap();

        assert_eq!(
            repo.read_file(&PathBuf::from("src/main.rs")).await.unwrap(),
            b"fn main() { helper(); }"
        );
        assert_eq!(
            repo.read_file(&PathBuf::from("src/lib.rs")).await.unwrap(),
            b"pub fn helper() -> i32 { 42 }"
        );

        repo.rollback(snap).await.unwrap();

        assert_eq!(
            repo.read_file(&PathBuf::from("src/main.rs")).await.unwrap(),
            b"fn main() {}"
        );
        assert_eq!(
            repo.read_file(&PathBuf::from("src/lib.rs")).await.unwrap(),
            b"pub fn helper() {}"
        );
    }

    #[tokio::test]
    async fn sandbox_capability_deny_on_real_fs() {
        let (_dir, repo) = test_repo();
        let repo: Arc<dyn Repository> = Arc::new(repo);

        let enforcer = CapabilityEnforcer::new(
            repo,
            AgentId::new(),
            vec![Capability {
                resource: ResourcePattern("src/**".into()),
                actions: vec![Action::Read, Action::Write],
            }],
        );

        enforcer
            .write_file(&PathBuf::from("src/lib.rs"), b"code")
            .await
            .unwrap();

        let result = enforcer
            .write_file(&PathBuf::from("Cargo.toml"), b"code")
            .await;
        assert!(matches!(result, Err(RepoError::WriteDenied { .. })));
    }

    #[tokio::test]
    async fn sandbox_rollback_cleans_orphans() {
        let (_dir, repo) = test_repo();

        repo.write_file(&PathBuf::from("a.txt"), b"a").await.unwrap();
        repo.write_file(&PathBuf::from("b.txt"), b"b").await.unwrap();

        let snap = repo
            .snapshot(&[PathBuf::from("a.txt"), PathBuf::from("b.txt")])
            .await
            .unwrap();

        repo.write_file(&PathBuf::from("c.txt"), b"c").await.unwrap();

        repo.rollback(snap).await.unwrap();

        assert!(repo.read_file(&PathBuf::from("c.txt")).await.is_err());
        assert_eq!(
            repo.read_file(&PathBuf::from("a.txt")).await.unwrap(),
            b"a"
        );
        assert_eq!(
            repo.read_file(&PathBuf::from("b.txt")).await.unwrap(),
            b"b"
        );
    }
}
