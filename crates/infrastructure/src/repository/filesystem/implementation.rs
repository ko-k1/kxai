//! Core repository-port implementation for [`super::FilesystemRepository`].

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use koteli_core::repository::{Repository, content_hash};
use koteli_core::validation::WorkspaceView;
use koteli_shared::error::RepoError;

use crate::repository::poisoned;
use koteli_shared::event::{ChangeProposal, ChangeType, FileChange, FileEntry, RepoSnapshot};
use koteli_shared::id::{CommitId, ProposalId, SnapshotId};

use crate::repository::io_error;
use crate::repository::store::{BlobId, TreeDiffKind};
use crate::repository::transaction::{
    TRANSACTIONS_DIR, create_staging_dir, remove_path_if_present, remove_staging_dir,
    restore_backups,
};

use super::FilesystemRepository;
use super::recovery::{
    DONE_FILE, MANIFEST_VERSION, ManifestChange, ManifestEntry, TransactionManifest,
    TransactionOperation, write_manifest,
};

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
                io_error("reading repository file", path, error)
            }
        })
    }

    async fn file_len(&self, path: &Path) -> Result<Option<u64>, RepoError> {
        let _guard = self.mutation_lock.read().await;
        let resolved = self.resolve(path)?;
        match tokio::fs::metadata(&resolved).await {
            Ok(metadata) if metadata.is_dir() => Err(RepoError::InvalidPath {
                path: path.to_path_buf(),
                reason: "path is a directory, not a file".into(),
            }),
            Ok(metadata) => Ok(Some(metadata.len())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Err(RepoError::FileNotFound(path.to_path_buf()))
            }
            Err(error) => Err(io_error("reading repository file size", path, error)),
        }
    }

    async fn write_file(&self, path: &Path, content: &[u8]) -> Result<(), RepoError> {
        let _guard = self.mutation_lock.write().await;
        let resolved = self.resolve(path)?;
        self.content_store.store_blob(content).await?;
        if let Some(parent) = resolved.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|error| io_error("creating repository file parent", parent, error))?;
        }
        let tmp_path = resolved.with_extension(format!("koteli-tmp-{}", SnapshotId::new()));
        crate::repository::write_durable(&tmp_path, content)
            .await
            .map_err(|error| io_error("writing temporary repository file", &tmp_path, error))?;
        if let Err(error) = tokio::fs::rename(&tmp_path, &resolved).await {
            let _ = tokio::fs::remove_file(&tmp_path).await;
            return Err(io_error(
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
            .map_err(poisoned("snapshot"))?
            .insert(snapshot.id, snapshot.clone());
        self.snapshot_tree_map
            .lock()
            .map_err(poisoned("snapshot tree"))?
            .insert(snapshot.id, tree_id);
        self.snapshot_scopes
            .lock()
            .map_err(poisoned("snapshot scope"))?
            .insert(snapshot.id, normalized_scope);

        Ok(snapshot)
    }

    async fn empty_snapshot(&self) -> Result<RepoSnapshot, RepoError> {
        let _guard = self.mutation_lock.read().await;
        let (snapshot_id, tree_id) = self.snapshot_store.empty_snapshot(&self.base_path).await?;
        let snapshot = RepoSnapshot {
            id: snapshot_id,
            parent: None,
            files: HashMap::new(),
        };

        self.snapshots
            .lock()
            .map_err(poisoned("snapshot"))?
            .insert(snapshot.id, snapshot.clone());
        self.snapshot_tree_map
            .lock()
            .map_err(poisoned("snapshot tree"))?
            .insert(snapshot.id, tree_id);
        self.snapshot_scopes
            .lock()
            .map_err(poisoned("snapshot scope"))?
            .insert(snapshot.id, Vec::new());

        Ok(snapshot)
    }

    async fn propose_change(&self, mut proposal: ChangeProposal) -> Result<(), RepoError> {
        let _guard = self.mutation_lock.read().await;
        let workspace = WorkspaceView::try_new(proposal.changes)?;
        for change in workspace.changes() {
            self.resolve(Path::new(&change.path))?;
        }
        proposal.changes = workspace.changes().to_vec();
        let mut proposals = self.proposals.lock().map_err(poisoned("proposal"))?;
        proposals.insert(proposal.id, proposal);
        Ok(())
    }

    async fn commit(&self, proposal_id: ProposalId) -> Result<CommitId, RepoError> {
        let _guard = self.mutation_lock.write().await;
        let proposal = {
            let proposals = self.proposals.lock().map_err(poisoned("proposal"))?;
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
                            io_error("reading repository file for conflict check", path, error)
                        })?;
                        let actual_hash = content_hash(&current);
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

        let transaction_dir = create_staging_dir(&self.staging_root)
            .await
            .map_err(|error| {
                io_error(
                    "creating commit transaction directory",
                    &self.staging_root.join(TRANSACTIONS_DIR),
                    error,
                )
            })?;

        // WHY before anything else: after a crash, the manifest is the only
        // record of which project path each `stage-<n>` and `backup-<n>`
        // belongs to, so recovery can undo the commit at the next start.
        let manifest = self.commit_manifest(&proposal_id, &resolved_changes).await;
        if let Err(error) = write_manifest(&transaction_dir, &manifest).await {
            let _ = remove_staging_dir(&self.staging_root, &transaction_dir).await;
            return Err(io_error(
                "writing commit transaction manifest",
                &transaction_dir,
                error,
            ));
        }
        self.crash_point("manifest")?;

        let mut staged = Vec::new();
        for (index, (change, path, resolved)) in resolved_changes.iter().enumerate() {
            if matches!(change.change_type, ChangeType::Create | ChangeType::Modify) {
                let stage_path = transaction_dir.join(format!("stage-{index}"));
                if let Err(error) =
                    crate::repository::write_durable(&stage_path, &change.new_content).await
                {
                    let _ = remove_staging_dir(&self.staging_root, &transaction_dir).await;
                    return Err(io_error("staging commit file", path, error));
                }
                staged.push((stage_path, resolved.clone()));
            }
        }
        self.crash_point("staged")?;

        let mut backups = Vec::new();
        for (index, (change, _, resolved)) in resolved_changes.iter().enumerate() {
            if matches!(change.change_type, ChangeType::Modify | ChangeType::Delete) {
                let backup_path = transaction_dir.join(format!("backup-{index}"));
                if let Err(error) = tokio::fs::rename(resolved, &backup_path).await {
                    let recovery = restore_backups(&backups).await;
                    if recovery.is_ok() {
                        let _ = remove_staging_dir(&self.staging_root, &transaction_dir).await;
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
                self.crash_point(&format!("backup-{index}"))?;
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
                        let recovery = restore_backups(&backups).await;
                        remove_empty_directories(&created_dirs).await;
                        if recovery.is_ok() {
                            let _ = remove_staging_dir(&self.staging_root, &transaction_dir).await;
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
                let recovery = restore_backups(&backups).await;
                remove_empty_directories(&created_dirs).await;
                if recovery.is_ok() {
                    let _ = remove_staging_dir(&self.staging_root, &transaction_dir).await;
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
            self.crash_point(&format!("install-{}", installed.len() - 1))?;
        }
        self.crash_point("installed")?;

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
                let recovery = restore_backups(&backups).await;
                remove_empty_directories(&created_dirs).await;
                if recovery.is_ok() {
                    let _ = remove_staging_dir(&self.staging_root, &transaction_dir).await;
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

        self.crash_point("recorded")?;
        // WHY a warning only: the commit log already records the commit, and
        // recovery treats a logged proposal as done even without the marker.
        if let Err(error) =
            crate::repository::write_durable(transaction_dir.join(DONE_FILE), b"").await
        {
            tracing::warn!(
                path = %transaction_dir.display(),
                "commit recorded but its done marker could not be written: {error}"
            );
        }
        self.crash_point("done")?;

        if let Err(error) = remove_staging_dir(&self.staging_root, &transaction_dir).await {
            tracing::warn!(
                path = %transaction_dir.display(),
                "commit succeeded but transaction cleanup failed: {error}"
            );
        }

        self.proposals
            .lock()
            .map_err(poisoned("proposal"))?
            .remove(&proposal_id);

        Ok(commit_id)
    }

    async fn rollback(&self, snapshot: RepoSnapshot) -> Result<(), RepoError> {
        let _guard = self.mutation_lock.write().await;
        let stored_snapshot = self
            .snapshots
            .lock()
            .map_err(poisoned("snapshot"))?
            .get(&snapshot.id)
            .cloned()
            .ok_or_else(|| RepoError::RollbackFailed {
                snapshot: snapshot.id,
                reason: "snapshot is unknown to this repository".into(),
            })?;
        let scope = self
            .snapshot_scopes
            .lock()
            .map_err(poisoned("snapshot scope"))?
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
            let mut current_hash = None;
            if resolved.is_file() {
                let current = tokio::fs::read(&resolved).await.map_err(|error| {
                    io_error("reading repository file during rollback", &path, error)
                })?;
                let hash = content_hash(&current);
                if hash == entry.hash {
                    continue;
                }
                current_hash = Some(hash);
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
            let actual_hash = content_hash(&content);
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
            restores.push((path, resolved, content, current_hash));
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

        let mut affected = Vec::new();
        for (_, resolved, _, _) in &restores {
            if tokio::fs::symlink_metadata(resolved).await.is_ok() {
                affected.push(resolved.clone());
            }
        }
        affected.extend(deletions.iter().map(|(_, absolute)| absolute.clone()));
        affected.sort_by_key(|path| path.components().count());
        affected.dedup();

        let manifest = self
            .rollback_manifest(&snapshot.id, &restores, &deletions, &affected)
            .await?;

        let transaction_dir = create_staging_dir(&self.staging_root)
            .await
            .map_err(|error| {
                io_error(
                    "creating rollback transaction directory",
                    &self.staging_root.join(TRANSACTIONS_DIR),
                    error,
                )
            })?;

        // WHY before anything else: as for a commit, the manifest is the only
        // record of which project path each `stage-<n>` and `backup-<n>`
        // belongs to, so recovery can undo the rollback at the next start.
        if let Some(manifest) = &manifest
            && let Err(error) = write_manifest(&transaction_dir, manifest).await
        {
            let _ = remove_staging_dir(&self.staging_root, &transaction_dir).await;
            return Err(io_error(
                "writing rollback transaction manifest",
                &transaction_dir,
                error,
            ));
        }
        self.crash_point("manifest")?;

        // Stage every restored file before moving or deleting an original.
        let mut staged = Vec::with_capacity(restores.len());
        for (index, (path, resolved, content, _)) in restores.iter().enumerate() {
            let stage_path = transaction_dir.join(format!("stage-{index}"));
            if let Err(error) = crate::repository::write_durable(&stage_path, content).await {
                let _ = remove_staging_dir(&self.staging_root, &transaction_dir).await;
                return Err(io_error("staging rollback file", path, error));
            }
            staged.push((stage_path, resolved.clone()));
        }
        self.crash_point("staged")?;

        // Preserve every affected original so any later filesystem failure can
        // restore the repository to its pre-rollback state.
        let mut backups = Vec::with_capacity(affected.len());
        for (index, original) in affected.into_iter().enumerate() {
            let backup = transaction_dir.join(format!("backup-{index}"));
            if let Err(error) = tokio::fs::rename(&original, &backup).await {
                let recovery = restore_backups(&backups).await;
                if recovery.is_ok() {
                    let _ = remove_staging_dir(&self.staging_root, &transaction_dir).await;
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
            self.crash_point(&format!("backup-{index}"))?;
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
                        let recovery = restore_backups(&backups).await;
                        remove_empty_directories(&created_dirs).await;
                        if recovery.is_ok() {
                            let _ = remove_staging_dir(&self.staging_root, &transaction_dir).await;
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
                let recovery = restore_backups(&backups).await;
                remove_empty_directories(&created_dirs).await;
                if recovery.is_ok() {
                    let _ = remove_staging_dir(&self.staging_root, &transaction_dir).await;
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
            self.crash_point(&format!("install-{}", installed.len() - 1))?;
        }
        self.crash_point("installed")?;

        if manifest.is_some()
            && let Err(error) =
                crate::repository::write_durable(transaction_dir.join(DONE_FILE), b"").await
        {
            // WHY a warning only: every file is installed; without the marker
            // a crash before the cleanup below would undo the rollback at the
            // next start, which leaves the project consistent, as before it.
            tracing::warn!(
                path = %transaction_dir.display(),
                "rollback finished but its done marker could not be written: {error}"
            );
        }
        self.crash_point("done")?;

        if let Err(error) = remove_staging_dir(&self.staging_root, &transaction_dir).await {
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
            .map_err(poisoned("snapshot tree"))?
            .get(from)
            .cloned()
            .ok_or_else(|| RepoError::FileNotFound(PathBuf::from("from snapshot not found")))?;
        let to_tree = self
            .snapshot_tree_map
            .lock()
            .map_err(poisoned("snapshot tree"))?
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
                        .load_blob(&diff_entry.new_blob.ok_or_else(|| RepoError::Io {
                            operation: "diffing snapshots".into(),
                            path: diff_entry.path.clone(),
                            reason: "added tree diff is missing new blob".into(),
                        })?)
                        .await?,
                    change_type: ChangeType::Create,
                },
                TreeDiffKind::Modified => FileChange {
                    path: diff_entry.path.to_string_lossy().to_string(),
                    old_hash: diff_entry.old_blob.map(|b| b.0),
                    new_content: self
                        .content_store
                        .load_blob(&diff_entry.new_blob.ok_or_else(|| RepoError::Io {
                            operation: "diffing snapshots".into(),
                            path: diff_entry.path.clone(),
                            reason: "modified tree diff is missing new blob".into(),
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

impl FilesystemRepository {
    /// The manifest of a commit about to start, with the directories its
    /// installs will create, parents first.
    async fn commit_manifest(
        &self,
        proposal_id: &ProposalId,
        changes: &[(&FileChange, PathBuf, PathBuf)],
    ) -> TransactionManifest {
        let mut entries = Vec::with_capacity(changes.len());
        let mut created_dirs: Vec<String> = Vec::new();
        for (index, (change, path, resolved)) in changes.iter().enumerate() {
            let writes = matches!(change.change_type, ChangeType::Create | ChangeType::Modify);
            let moves_original =
                matches!(change.change_type, ChangeType::Modify | ChangeType::Delete);
            entries.push(ManifestEntry {
                path: self
                    .staging_prefix
                    .join(path)
                    .to_string_lossy()
                    .replace('\\', "/"),
                change: match change.change_type {
                    ChangeType::Create => ManifestChange::Create,
                    ChangeType::Delete => ManifestChange::Delete,
                    // INVARIANT: rename was refused in preflight.
                    ChangeType::Modify | ChangeType::Rename => ManifestChange::Modify,
                },
                old_hash: change.old_hash.clone(),
                new_hash: writes.then(|| content_hash(&change.new_content)),
                stage: writes.then(|| format!("stage-{index}")),
                backup: moves_original.then(|| format!("backup-{index}")),
            });
            if writes {
                self.note_missing_dirs(resolved, &mut created_dirs).await;
            }
        }
        TransactionManifest {
            version: MANIFEST_VERSION,
            operation: TransactionOperation::Commit,
            proposal: proposal_id.to_string(),
            snapshot: None,
            entries,
            created_dirs,
        }
    }

    /// The manifest of a rollback about to start, or `None` when one of its
    /// paths is not a regular file or missing (a directory where the snapshot
    /// has a file, a link): the manifest's per-file undo cannot restore
    /// those, so such a rollback's residue stays refused at the next start.
    ///
    /// `restores` carry each file's current hash (`None`: nothing is there),
    /// and `affected` is every path the rollback backs up, in backup order.
    async fn rollback_manifest(
        &self,
        snapshot_id: &SnapshotId,
        restores: &[(PathBuf, PathBuf, Vec<u8>, Option<String>)],
        deletions: &[(PathBuf, PathBuf)],
        affected: &[PathBuf],
    ) -> Result<Option<TransactionManifest>, RepoError> {
        let backup_of = |resolved: &Path| {
            affected
                .iter()
                .position(|path| path == resolved)
                .map(|index| format!("backup-{index}"))
        };
        let entry_path = |relative: &Path| {
            self.staging_prefix
                .join(relative)
                .to_string_lossy()
                .replace('\\', "/")
        };
        let mut entries = Vec::with_capacity(restores.len() + deletions.len());
        let mut created_dirs: Vec<String> = Vec::new();
        for (index, (path, resolved, content, current_hash)) in restores.iter().enumerate() {
            let exists = tokio::fs::symlink_metadata(resolved).await.is_ok();
            let (change, backup) = match (current_hash, exists) {
                (Some(_), true) => (ManifestChange::Modify, backup_of(resolved)),
                (None, false) => (ManifestChange::Create, None),
                _ => return Ok(None),
            };
            entries.push(ManifestEntry {
                path: entry_path(path),
                change,
                old_hash: current_hash.clone(),
                new_hash: Some(content_hash(content)),
                stage: Some(format!("stage-{index}")),
                backup,
            });
            self.note_missing_dirs(resolved, &mut created_dirs).await;
        }
        for (relative, absolute) in deletions {
            if !tokio::fs::symlink_metadata(absolute)
                .await
                .is_ok_and(|metadata| metadata.is_file())
            {
                return Ok(None);
            }
            let current = tokio::fs::read(absolute).await.map_err(|error| {
                io_error("reading repository file during rollback", relative, error)
            })?;
            entries.push(ManifestEntry {
                path: entry_path(relative),
                change: ManifestChange::Delete,
                old_hash: Some(content_hash(&current)),
                new_hash: None,
                stage: None,
                backup: backup_of(absolute),
            });
        }
        Ok(Some(TransactionManifest {
            version: MANIFEST_VERSION,
            operation: TransactionOperation::Rollback,
            proposal: String::new(),
            snapshot: Some(snapshot_id.to_string()),
            entries,
            created_dirs,
        }))
    }

    /// Add the directories an install of `resolved` will create to
    /// `created_dirs`, parents first, relative to the staging root.
    async fn note_missing_dirs(&self, resolved: &Path, created_dirs: &mut Vec<String>) {
        let mut missing = Vec::new();
        let mut current = resolved.parent();
        while let Some(directory) = current {
            if !directory.starts_with(&self.base_path)
                || directory == self.base_path
                || tokio::fs::symlink_metadata(directory).await.is_ok()
            {
                break;
            }
            if let Ok(relative) = directory.strip_prefix(&self.staging_root) {
                missing.push(relative.to_string_lossy().replace('\\', "/"));
            }
            current = directory.parent();
        }
        for directory in missing.into_iter().rev() {
            if !created_dirs.contains(&directory) {
                created_dirs.push(directory);
            }
        }
    }

    /// Test-only: stop here as a crash would, leaving every file as it is.
    #[cfg(test)]
    fn crash_point(&self, point: &str) -> Result<(), RepoError> {
        let crash_at = self.crash_at.lock().map_err(poisoned("crash point"))?;
        if crash_at.as_deref() == Some(point) {
            return Err(RepoError::Io {
                operation: "simulated crash".into(),
                path: PathBuf::new(),
                reason: point.into(),
            });
        }
        Ok(())
    }

    #[cfg(not(test))]
    #[inline(always)]
    fn crash_point(&self, _point: &str) -> Result<(), RepoError> {
        Ok(())
    }
}
