//! Core repository-port implementation for [`super::FilesystemRepository`].

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use koteli_core::repository::Repository;
use koteli_core::validation::WorkspaceView;
use koteli_shared::error::RepoError;
use koteli_shared::event::{ChangeProposal, ChangeType, FileChange, FileEntry, RepoSnapshot};
use koteli_shared::id::{CommitId, ProposalId, SnapshotId};

use crate::repository::store::{BlobId, TreeDiffKind};

use super::FilesystemRepository;

async fn remove_path_if_present(path: &Path) -> std::io::Result<()> {
    match tokio::fs::symlink_metadata(path).await {
        Ok(metadata) if metadata.is_dir() => tokio::fs::remove_dir_all(path).await,
        Ok(_) => tokio::fs::remove_file(path).await,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

async fn restore_transaction_backups(backups: &[(PathBuf, PathBuf)]) -> Result<(), std::io::Error> {
    for (original, backup) in backups.iter().rev() {
        if tokio::fs::symlink_metadata(backup).await.is_err() {
            continue;
        }
        remove_path_if_present(original).await?;
        if let Some(parent) = original.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        tokio::fs::rename(backup, original).await?;
    }
    Ok(())
}

async fn remove_empty_directories(paths: &[PathBuf]) {
    for path in paths.iter().rev() {
        match tokio::fs::remove_dir(path).await {
            Ok(()) => {}
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::DirectoryNotEmpty
                ) => {}
            Err(error) => {
                tracing::warn!(path = %path.display(), "failed to clean transaction directory: {error}");
            }
        }
    }
}

#[async_trait]
impl Repository for FilesystemRepository {
    async fn read_file(&self, path: &Path) -> Result<Vec<u8>, RepoError> {
        let _guard = self.mutation_lock.read().await;
        let resolved = self.resolve(path)?;
        tokio::fs::read(&resolved).await.map_err(|error| {
            // WHY: the `Repository` contract reports a missing file as
            // `FileNotFound`; a worker reads that as a target it may create,
            // and any other I/O error as a failure.
            if error.kind() == std::io::ErrorKind::NotFound {
                RepoError::FileNotFound(path.to_path_buf())
            } else {
                Self::io_error("reading repository file", path, error)
            }
        })
    }

    async fn write_file(&self, path: &Path, content: &[u8]) -> Result<(), RepoError> {
        let _guard = self.mutation_lock.write().await;
        let resolved = self.resolve(path)?;
        self.content_store.store_blob(content).await?;
        if let Some(parent) = resolved.parent() {
            tokio::fs::create_dir_all(parent).await.map_err(|error| {
                Self::io_error("creating repository file parent", parent, error)
            })?;
        }
        let tmp_path = resolved.with_extension(format!("koteli-tmp-{}", SnapshotId::new()));
        tokio::fs::write(&tmp_path, content)
            .await
            .map_err(|error| {
                Self::io_error("writing temporary repository file", &tmp_path, error)
            })?;
        if let Err(error) = tokio::fs::rename(&tmp_path, &resolved).await {
            let _ = tokio::fs::remove_file(&tmp_path).await;
            return Err(Self::io_error(
                "atomically replacing repository file",
                &resolved,
                error,
            ));
        }

        Ok(())
    }

    async fn snapshot(&self, scope: &[PathBuf]) -> Result<RepoSnapshot, RepoError> {
        let _guard = self.mutation_lock.read().await;
        let mut normalized_scope = Vec::with_capacity(scope.len());
        for path in scope {
            if path == Path::new(".") {
                normalized_scope.clear();
                break;
            }
            let normalized = Self::normalize_relative(path)?;
            self.resolve(&normalized)?;
            normalized_scope.push(normalized);
        }

        let (snapshot_id, tree_id) = self
            .snapshot_store
            .snapshot(&self.base_path, &normalized_scope)
            .await?;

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
            .map_err(|error| RepoError::LockPoisoned(format!("snapshot lock poisoned: {error}")))?
            .insert(snapshot.id, snapshot.clone());
        self.snapshot_tree_map
            .lock()
            .map_err(|error| {
                RepoError::LockPoisoned(format!("snapshot tree lock poisoned: {error}"))
            })?
            .insert(snapshot.id, tree_id);
        self.snapshot_scopes
            .lock()
            .map_err(|error| {
                RepoError::LockPoisoned(format!("snapshot scope lock poisoned: {error}"))
            })?
            .insert(snapshot.id, normalized_scope);

        Ok(snapshot)
    }

    async fn propose_change(&self, mut proposal: ChangeProposal) -> Result<(), RepoError> {
        let _guard = self.mutation_lock.read().await;
        let workspace = WorkspaceView::try_new(proposal.changes)?;
        for change in workspace.changes() {
            self.resolve(Path::new(&change.path))?;
        }
        proposal.changes = workspace.changes().to_vec();
        let mut proposals = self
            .proposals
            .lock()
            .map_err(|error| RepoError::LockPoisoned(format!("proposal lock poisoned: {error}")))?;
        proposals.insert(proposal.id, proposal);
        Ok(())
    }

    async fn commit(&self, proposal_id: ProposalId) -> Result<CommitId, RepoError> {
        let _guard = self.mutation_lock.write().await;
        let proposal = {
            let proposals = self.proposals.lock().map_err(|error| {
                RepoError::LockPoisoned(format!("proposal lock poisoned: {error}"))
            })?;
            proposals
                .get(&proposal_id)
                .cloned()
                .ok_or(RepoError::ProposalNotFound(proposal_id))?
        };

        let mut seen_paths = HashSet::new();
        let mut resolved_changes = Vec::with_capacity(proposal.changes.len());
        for change in &proposal.changes {
            let path = PathBuf::from(&change.path);
            let resolved = self.resolve(&path)?;
            if !seen_paths.insert(resolved.clone()) {
                return Err(RepoError::InvalidPath {
                    path,
                    reason: "proposal contains the same path more than once".into(),
                });
            }
            resolved_changes.push((change, path, resolved));
        }

        // Validate all optimistic hashes and content limits before mutating any file.
        for (change, path, resolved) in &resolved_changes {
            match change.change_type {
                ChangeType::Create => {
                    if tokio::fs::symlink_metadata(resolved).await.is_ok() {
                        return Err(RepoError::MergeConflict {
                            path: path.clone(),
                            details: "create target already exists".into(),
                        });
                    }
                }
                ChangeType::Modify | ChangeType::Delete => {
                    if !resolved.is_file() {
                        return Err(RepoError::MergeConflict {
                            path: path.clone(),
                            details: "modify/delete target is missing or is not a file".into(),
                        });
                    }
                    if let Some(expected_hash) = &change.old_hash {
                        let current = tokio::fs::read(resolved).await.map_err(|error| {
                            Self::io_error(
                                "reading repository file for conflict check",
                                path,
                                error,
                            )
                        })?;
                        let actual_hash = Self::hash_content(&current);
                        if actual_hash != *expected_hash {
                            return Err(RepoError::MergeConflict {
                                path: path.clone(),
                                details: format!(
                                    "content changed since snapshot (expected {expected_hash}, found {actual_hash})"
                                ),
                            });
                        }
                    }
                }
                ChangeType::Rename => {
                    return Err(RepoError::InvalidPath {
                        path: path.clone(),
                        reason: "rename changes are not supported".into(),
                    });
                }
            }
            if matches!(change.change_type, ChangeType::Create | ChangeType::Modify) {
                self.content_store.store_blob(&change.new_content).await?;
            }
        }

        let transaction_dir = self
            .base_path
            .join(".koteli/store/transactions")
            .join(SnapshotId::new().to_string());
        tokio::fs::create_dir_all(&transaction_dir)
            .await
            .map_err(|error| {
                Self::io_error(
                    "creating commit transaction directory",
                    &transaction_dir,
                    error,
                )
            })?;

        let mut staged = Vec::new();
        for (index, (change, path, resolved)) in resolved_changes.iter().enumerate() {
            if matches!(change.change_type, ChangeType::Create | ChangeType::Modify) {
                let stage_path = transaction_dir.join(format!("stage-{index}"));
                if let Err(error) = tokio::fs::write(&stage_path, &change.new_content).await {
                    let _ = tokio::fs::remove_dir_all(&transaction_dir).await;
                    return Err(Self::io_error("staging commit file", path, error));
                }
                staged.push((stage_path, resolved.clone()));
            }
        }

        let mut backups = Vec::new();
        for (index, (change, _, resolved)) in resolved_changes.iter().enumerate() {
            if matches!(change.change_type, ChangeType::Modify | ChangeType::Delete) {
                let backup_path = transaction_dir.join(format!("backup-{index}"));
                if let Err(error) = tokio::fs::rename(resolved, &backup_path).await {
                    let recovery = restore_transaction_backups(&backups).await;
                    if recovery.is_ok() {
                        let _ = tokio::fs::remove_dir_all(&transaction_dir).await;
                    }
                    return Err(RepoError::MergeConflict {
                        path: resolved.clone(),
                        details: match recovery {
                            Ok(()) => format!("failed to preserve original file: {error}"),
                            Err(recovery_error) => format!(
                                "failed to preserve original file: {error}; recovery also failed: {recovery_error}; backups retained at {}",
                                transaction_dir.display()
                            ),
                        },
                    });
                }
                backups.push((resolved.clone(), backup_path));
            }
        }

        let mut created_dirs = Vec::new();
        let mut installed: Vec<PathBuf> = Vec::new();
        for (stage_path, target) in staged {
            if let Some(parent) = target.parent() {
                let mut missing = Vec::new();
                let mut current = parent;
                while current.starts_with(&self.base_path)
                    && current != self.base_path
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
                        for installed_path in installed.iter().rev() {
                            let _ = remove_path_if_present(installed_path).await;
                        }
                        let recovery = restore_transaction_backups(&backups).await;
                        remove_empty_directories(&created_dirs).await;
                        if recovery.is_ok() {
                            let _ = tokio::fs::remove_dir_all(&transaction_dir).await;
                        }
                        return Err(RepoError::Io {
                            operation: "creating commit target directory".into(),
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

            if let Err(error) = tokio::fs::rename(&stage_path, &target).await {
                for installed_path in installed.iter().rev() {
                    let _ = remove_path_if_present(installed_path).await;
                }
                let recovery = restore_transaction_backups(&backups).await;
                remove_empty_directories(&created_dirs).await;
                if recovery.is_ok() {
                    let _ = tokio::fs::remove_dir_all(&transaction_dir).await;
                }
                return Err(RepoError::Io {
                    operation: "installing committed file".into(),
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

        let commit_result = async {
            let (_, tree_id) = self.snapshot_store.snapshot(&self.base_path, &[]).await?;
            self.snapshot_store
                .commit(tree_id, format!("proposal {proposal_id}"))
                .await
        }
        .await;
        let commit_id = match commit_result {
            Ok(commit_id) => commit_id,
            Err(error) => {
                for installed_path in installed.iter().rev() {
                    let _ = remove_path_if_present(installed_path).await;
                }
                let recovery = restore_transaction_backups(&backups).await;
                remove_empty_directories(&created_dirs).await;
                if recovery.is_ok() {
                    let _ = tokio::fs::remove_dir_all(&transaction_dir).await;
                }
                return Err(match recovery {
                    Ok(()) => error,
                    Err(recovery_error) => RepoError::Io {
                        operation: "recording commit and recovering repository".into(),
                        path: transaction_dir.clone(),
                        reason: format!(
                            "commit metadata failed: {error}; recovery also failed: {recovery_error}; backups retained"
                        ),
                    },
                });
            }
        };

        if let Err(error) = tokio::fs::remove_dir_all(&transaction_dir).await {
            tracing::warn!(
                path = %transaction_dir.display(),
                "commit succeeded but transaction cleanup failed: {error}"
            );
        }

        self.proposals
            .lock()
            .map_err(|error| RepoError::LockPoisoned(format!("proposal lock poisoned: {error}")))?
            .remove(&proposal_id);

        Ok(commit_id)
    }

    async fn rollback(&self, snapshot: RepoSnapshot) -> Result<(), RepoError> {
        let _guard = self.mutation_lock.write().await;
        let stored_snapshot = self
            .snapshots
            .lock()
            .map_err(|error| RepoError::LockPoisoned(format!("snapshot lock poisoned: {error}")))?
            .get(&snapshot.id)
            .cloned()
            .ok_or_else(|| RepoError::RollbackFailed {
                snapshot: snapshot.id,
                reason: "snapshot is unknown to this repository".into(),
            })?;
        let scope = self
            .snapshot_scopes
            .lock()
            .map_err(|error| {
                RepoError::LockPoisoned(format!("snapshot scope lock poisoned: {error}"))
            })?
            .get(&snapshot.id)
            .cloned()
            .ok_or_else(|| RepoError::RollbackFailed {
                snapshot: snapshot.id,
                reason: "snapshot scope is unavailable".into(),
            })?;

        let expected_paths = stored_snapshot
            .files
            .keys()
            .map(|path| Self::normalize_relative(Path::new(path)))
            .collect::<Result<HashSet<_>, RepoError>>()?;

        // Load and verify every blob before making any repository mutation.
        let mut restores = Vec::new();
        let mut replaced_directories = Vec::new();
        for (path_str, entry) in &stored_snapshot.files {
            let path = Self::normalize_relative(Path::new(path_str))?;
            let resolved = self.resolve(&path)?;
            if resolved.is_file() {
                let current = tokio::fs::read(&resolved).await.map_err(|error| {
                    Self::io_error("reading repository file during rollback", &path, error)
                })?;
                if Self::hash_content(&current) == entry.hash {
                    continue;
                }
            } else if resolved.is_dir() {
                replaced_directories.push(resolved.clone());
            }

            let content = self
                .content_store
                .load_blob(&BlobId(entry.hash.clone()))
                .await
                .map_err(|error| RepoError::RollbackFailed {
                    snapshot: snapshot.id,
                    reason: format!(
                        "failed to load snapshot blob for {}: {error}",
                        path.display()
                    ),
                })?;
            let actual_hash = Self::hash_content(&content);
            if actual_hash != entry.hash {
                return Err(RepoError::RollbackFailed {
                    snapshot: snapshot.id,
                    reason: format!(
                        "snapshot blob for {} is corrupt (expected {}, found {actual_hash})",
                        path.display(),
                        entry.hash
                    ),
                });
            }
            restores.push((path, resolved, content));
        }

        // Identify files introduced inside the original snapshot scope. A targeted
        // rollback must never touch unrelated repository files. Descendants of a
        // directory being replaced are covered by that directory's single backup.
        let mut deletions = Vec::new();
        for absolute in self.walk_files(&self.base_path)? {
            let relative = absolute.strip_prefix(&self.base_path).map_err(|error| {
                RepoError::RollbackFailed {
                    snapshot: snapshot.id,
                    reason: format!("failed to relativize {}: {error}", absolute.display()),
                }
            })?;
            let in_scope = scope.is_empty()
                || scope
                    .iter()
                    .any(|scope_path| relative == scope_path || relative.starts_with(scope_path));
            let covered_by_replaced_directory = replaced_directories
                .iter()
                .any(|directory| absolute.starts_with(directory));
            if in_scope && !expected_paths.contains(relative) && !covered_by_replaced_directory {
                deletions.push((relative.to_path_buf(), absolute));
            }
        }

        let transaction_dir = self
            .base_path
            .join(".koteli/store/transactions")
            .join(SnapshotId::new().to_string());
        tokio::fs::create_dir_all(&transaction_dir)
            .await
            .map_err(|error| {
                Self::io_error(
                    "creating rollback transaction directory",
                    &transaction_dir,
                    error,
                )
            })?;

        // Stage every restored file before moving or deleting an original.
        let mut staged = Vec::with_capacity(restores.len());
        for (index, (path, resolved, content)) in restores.iter().enumerate() {
            let stage_path = transaction_dir.join(format!("stage-{index}"));
            if let Err(error) = tokio::fs::write(&stage_path, content).await {
                let _ = tokio::fs::remove_dir_all(&transaction_dir).await;
                return Err(Self::io_error("staging rollback file", path, error));
            }
            staged.push((stage_path, resolved.clone()));
        }

        let mut affected = Vec::new();
        for (_, resolved, _) in &restores {
            if tokio::fs::symlink_metadata(resolved).await.is_ok() {
                affected.push(resolved.clone());
            }
        }
        affected.extend(deletions.iter().map(|(_, absolute)| absolute.clone()));
        affected.sort_by_key(|path| path.components().count());
        affected.dedup();

        // Preserve every affected original so any later filesystem failure can
        // restore the repository to its pre-rollback state.
        let mut backups = Vec::with_capacity(affected.len());
        for (index, original) in affected.into_iter().enumerate() {
            let backup = transaction_dir.join(format!("backup-{index}"));
            if let Err(error) = tokio::fs::rename(&original, &backup).await {
                let recovery = restore_transaction_backups(&backups).await;
                if recovery.is_ok() {
                    let _ = tokio::fs::remove_dir_all(&transaction_dir).await;
                }
                return Err(RepoError::RollbackFailed {
                    snapshot: snapshot.id,
                    reason: match recovery {
                        Ok(()) => format!(
                            "failed to back up {} during rollback: {error}",
                            original.display()
                        ),
                        Err(recovery_error) => format!(
                            "failed to back up {}: {error}; recovery also failed: {recovery_error}; backups retained at {}",
                            original.display(),
                            transaction_dir.display()
                        ),
                    },
                });
            }
            backups.push((original, backup));
        }

        let mut created_dirs = Vec::new();
        let mut installed: Vec<PathBuf> = Vec::with_capacity(staged.len());
        for (stage_path, target) in staged {
            if let Some(parent) = target.parent() {
                let mut missing = Vec::new();
                let mut current = parent;
                while current.starts_with(&self.base_path)
                    && current != self.base_path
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
                        for installed_path in installed.iter().rev() {
                            let _ = remove_path_if_present(installed_path).await;
                        }
                        let recovery = restore_transaction_backups(&backups).await;
                        remove_empty_directories(&created_dirs).await;
                        if recovery.is_ok() {
                            let _ = tokio::fs::remove_dir_all(&transaction_dir).await;
                        }
                        return Err(RepoError::RollbackFailed {
                            snapshot: snapshot.id,
                            reason: match recovery {
                                Ok(()) => format!(
                                    "failed to create rollback directory {}: {error}",
                                    directory.display()
                                ),
                                Err(recovery_error) => format!(
                                    "failed to create rollback directory {}: {error}; recovery also failed: {recovery_error}; backups retained at {}",
                                    directory.display(),
                                    transaction_dir.display()
                                ),
                            },
                        });
                    }
                    created_dirs.push(directory);
                }
            }
            if let Err(error) = tokio::fs::rename(&stage_path, &target).await {
                for installed_path in installed.iter().rev() {
                    let _ = remove_path_if_present(installed_path).await;
                }
                let recovery = restore_transaction_backups(&backups).await;
                remove_empty_directories(&created_dirs).await;
                if recovery.is_ok() {
                    let _ = tokio::fs::remove_dir_all(&transaction_dir).await;
                }
                return Err(RepoError::RollbackFailed {
                    snapshot: snapshot.id,
                    reason: match recovery {
                        Ok(()) => format!(
                            "failed to install rollback file {}: {error}",
                            target.display()
                        ),
                        Err(recovery_error) => format!(
                            "failed to install {}: {error}; recovery also failed: {recovery_error}; backups retained at {}",
                            target.display(),
                            transaction_dir.display()
                        ),
                    },
                });
            }
            installed.push(target);
        }

        if let Err(error) = tokio::fs::remove_dir_all(&transaction_dir).await {
            tracing::warn!(
                path = %transaction_dir.display(),
                "rollback succeeded but transaction cleanup failed: {error}"
            );
        }

        Ok(())
    }

    async fn exists(&self, path: &Path) -> Result<bool, RepoError> {
        let _guard = self.mutation_lock.read().await;
        let resolved = self.resolve(path)?;
        Ok(resolved.exists())
    }

    async fn glob(&self, pattern: &str) -> Result<Vec<PathBuf>, RepoError> {
        let _guard = self.mutation_lock.read().await;
        let all_files = self.walk_files(&self.base_path)?;
        let globber = globset::Glob::new(pattern)
            .map_err(|error| RepoError::InvalidGlobPattern(error.to_string()))?;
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
            .map_err(|error| {
                RepoError::LockPoisoned(format!("snapshot tree lock poisoned: {error}"))
            })?
            .get(from)
            .cloned()
            .ok_or_else(|| RepoError::FileNotFound(PathBuf::from("from snapshot not found")))?;
        let to_tree = self
            .snapshot_tree_map
            .lock()
            .map_err(|error| {
                RepoError::LockPoisoned(format!("snapshot tree lock poisoned: {error}"))
            })?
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
                        .load_blob(&diff_entry.new_blob.ok_or_else(|| {
                            RepoError::LockPoisoned("added tree diff is missing new blob".into())
                        })?)
                        .await?,
                    change_type: ChangeType::Create,
                },
                TreeDiffKind::Modified => FileChange {
                    path: diff_entry.path.to_string_lossy().to_string(),
                    old_hash: diff_entry.old_blob.map(|b| b.0),
                    new_content: self
                        .content_store
                        .load_blob(&diff_entry.new_blob.ok_or_else(|| {
                            RepoError::LockPoisoned("modified tree diff is missing new blob".into())
                        })?)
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
