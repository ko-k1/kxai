use std::collections::HashMap;
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use kxai_shared::error::RepoError;
use kxai_shared::event::{ChangeProposal, ChangeType, FileChange, FileEntry, RepoSnapshot};
use kxai_shared::id::{CommitId, ProposalId, SnapshotId};

use crate::repository::Repository;
use crate::sandbox::tree_store::TreeDiffKind;

use super::FilesystemRepository;

#[async_trait]
impl Repository for FilesystemRepository {
    async fn read_file(&self, path: &Path) -> Result<Vec<u8>, RepoError> {
        let resolved = self.resolve(path)?;
        tokio::fs::read(&resolved)
            .await
            .map_err(|_| RepoError::FileNotFound(path.to_path_buf()))
    }

    async fn write_file(&self, path: &Path, content: &[u8]) -> Result<(), RepoError> {
        let resolved = self.resolve(path)?;
        if let Some(parent) = resolved.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|_| RepoError::FileNotFound(path.to_path_buf()))?;
        }
        let tmp_path = resolved.with_extension("kxai-tmp");
        tokio::fs::write(&tmp_path, content)
            .await
            .map_err(|_| RepoError::FileNotFound(path.to_path_buf()))?;
        tokio::fs::rename(&tmp_path, &resolved)
            .await
            .map_err(|_| RepoError::FileNotFound(path.to_path_buf()))?;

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

        if let Ok((_snap_id, _tree_id)) = self.snapshot_store.snapshot(&self.base_path, &[]).await {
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
            if let Ok(content) = self
                .content_store
                .load_blob(&crate::sandbox::content_store::BlobId(entry.hash.clone()))
                .await
            {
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
            if let Ok(rel) = abs_path.strip_prefix(&self.base_path)
                && !seen_paths.contains_key(rel)
            {
                let _ = tokio::fs::remove_file(&abs_path).await;
            }
        }

        Ok(())
    }

    async fn exists(&self, path: &Path) -> Result<bool, RepoError> {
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
                TreeDiffKind::Added => FileChange {
                    path: diff_entry.path.to_string_lossy().to_string(),
                    old_hash: None,
                    new_content: self
                        .content_store
                        .load_blob(&diff_entry.new_blob.unwrap())
                        .await?,
                    change_type: ChangeType::Create,
                },
                TreeDiffKind::Modified => FileChange {
                    path: diff_entry.path.to_string_lossy().to_string(),
                    old_hash: diff_entry.old_blob.map(|b| b.0),
                    new_content: self
                        .content_store
                        .load_blob(&diff_entry.new_blob.unwrap())
                        .await?,
                    change_type: ChangeType::Modify,
                },
                TreeDiffKind::Removed => FileChange {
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
