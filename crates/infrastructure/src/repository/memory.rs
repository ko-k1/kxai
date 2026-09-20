//! Thread-safe in-memory repository adapter.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::RwLock;

use async_trait::async_trait;
use koteli_core::repository::{Repository, content_hash, validate_workspace_path};
use koteli_core::validation::WorkspaceView;
use koteli_shared::error::RepoError;
use koteli_shared::event::{ChangeProposal, ChangeType, FileChange, FileEntry, RepoSnapshot};
use koteli_shared::id::{CommitId, SnapshotId};

#[derive(Clone)]
struct StoredSnapshot {
    files: HashMap<PathBuf, Vec<u8>>,
    scope: Vec<PathBuf>,
}

/// Thread-safe in-memory repository adapter.
pub struct InMemoryRepository {
    files: RwLock<HashMap<PathBuf, Vec<u8>>>,
    proposals: RwLock<HashMap<koteli_shared::id::ProposalId, ChangeProposal>>,
    snapshots: RwLock<HashMap<SnapshotId, StoredSnapshot>>,
}

impl Default for InMemoryRepository {
    fn default() -> Self {
        Self::new()
    }
}

impl InMemoryRepository {
    pub fn new() -> Self {
        Self {
            files: RwLock::new(HashMap::new()),
            proposals: RwLock::new(HashMap::new()),
            snapshots: RwLock::new(HashMap::new()),
        }
    }

    fn normalized_scope(scope: &[PathBuf]) -> Result<Vec<PathBuf>, RepoError> {
        let mut normalized = Vec::with_capacity(scope.len());
        for path in scope {
            if path == Path::new(".") {
                return Ok(Vec::new());
            }
            normalized.push(validate_workspace_path(path)?);
        }
        Ok(normalized)
    }

    fn path_in_scope(path: &Path, scope: &[PathBuf]) -> bool {
        scope.is_empty()
            || scope
                .iter()
                .any(|target| path == target || path.starts_with(target))
    }
}

#[async_trait]
impl Repository for InMemoryRepository {
    async fn read_file(&self, path: &Path) -> Result<Vec<u8>, RepoError> {
        let path = validate_workspace_path(path)?;
        let files = self
            .files
            .read()
            .map_err(|e| RepoError::LockPoisoned(format!("read_file lock poisoned: {e:?}")))?;
        files
            .get(&path)
            .cloned()
            .ok_or(RepoError::FileNotFound(path))
    }

    async fn write_file(&self, path: &Path, content: &[u8]) -> Result<(), RepoError> {
        let path = validate_workspace_path(path)?;
        let mut files = self
            .files
            .write()
            .map_err(|e| RepoError::LockPoisoned(format!("write_file lock poisoned: {e:?}")))?;
        files.insert(path, content.to_vec());
        Ok(())
    }

    async fn snapshot(&self, scope: &[PathBuf]) -> Result<RepoSnapshot, RepoError> {
        let scope = Self::normalized_scope(scope)?;
        let selected: HashMap<PathBuf, Vec<u8>> = self
            .files
            .read()
            .map_err(|e| RepoError::LockPoisoned(format!("snapshot lock poisoned: {e:?}")))?
            .iter()
            .filter(|(path, _)| Self::path_in_scope(path, &scope))
            .map(|(path, content)| (path.clone(), content.clone()))
            .collect();
        let id = SnapshotId::new();
        let entries = selected
            .iter()
            .map(|(path, content)| {
                (
                    path.to_string_lossy().to_string(),
                    FileEntry {
                        hash: content_hash(content),
                        size: content.len() as u64,
                    },
                )
            })
            .collect();
        self.snapshots
            .write()
            .map_err(|error| {
                RepoError::LockPoisoned(format!("snapshot store lock poisoned: {error:?}"))
            })?
            .insert(
                id,
                StoredSnapshot {
                    files: selected,
                    scope,
                },
            );

        Ok(RepoSnapshot {
            id,
            parent: None,
            files: entries,
        })
    }

    async fn propose_change(&self, mut proposal: ChangeProposal) -> Result<(), RepoError> {
        let workspace = WorkspaceView::try_new(proposal.changes)?;
        proposal.changes = workspace.changes().to_vec();
        let mut proposals = self
            .proposals
            .write()
            .map_err(|e| RepoError::LockPoisoned(format!("propose_change lock poisoned: {e:?}")))?;
        proposals.insert(proposal.id, proposal);
        Ok(())
    }

    async fn commit(
        &self,
        proposal_id: koteli_shared::id::ProposalId,
    ) -> Result<CommitId, RepoError> {
        let proposal = {
            let proposals = self.proposals.read().map_err(|e| {
                RepoError::LockPoisoned(format!("commit proposal lock poisoned: {e:?}"))
            })?;
            proposals
                .get(&proposal_id)
                .cloned()
                .ok_or(RepoError::ProposalNotFound(proposal_id))?
        };
        let mut files = self
            .files
            .write()
            .map_err(|e| RepoError::LockPoisoned(format!("commit file lock poisoned: {e:?}")))?;
        let changes = proposal
            .changes
            .iter()
            .map(|change| {
                validate_workspace_path(Path::new(&change.path)).map(|path| (change, path))
            })
            .collect::<Result<Vec<_>, _>>()?;
        for (change, path) in &changes {
            match change.change_type {
                ChangeType::Create if files.contains_key(path) => {
                    return Err(RepoError::MergeConflict {
                        path: path.clone(),
                        details: "create target already exists".into(),
                    });
                }
                ChangeType::Modify | ChangeType::Delete if !files.contains_key(path) => {
                    return Err(RepoError::MergeConflict {
                        path: path.clone(),
                        details: "modify/delete target is missing".into(),
                    });
                }
                ChangeType::Modify | ChangeType::Delete => {
                    if let Some(expected) = &change.old_hash {
                        let actual = content_hash(&files[path]);
                        if actual != *expected {
                            return Err(RepoError::MergeConflict {
                                path: path.clone(),
                                details: format!(
                                    "content changed since snapshot (expected {expected}, found {actual})"
                                ),
                            });
                        }
                    }
                }
                ChangeType::Rename => unreachable!("rename rejected during proposal"),
                ChangeType::Create => {}
            }
        }
        for (change, path) in changes {
            match change.change_type {
                ChangeType::Create | ChangeType::Modify => {
                    files.insert(path, change.new_content.clone());
                }
                ChangeType::Delete => {
                    files.remove(&path);
                }
                ChangeType::Rename => unreachable!("rename rejected during proposal"),
            }
        }
        drop(files);
        self.proposals
            .write()
            .map_err(|error| {
                RepoError::LockPoisoned(format!("commit proposal lock poisoned: {error:?}"))
            })?
            .remove(&proposal_id);
        Ok(CommitId::new())
    }

    async fn rollback(&self, snapshot: RepoSnapshot) -> Result<(), RepoError> {
        let stored = self
            .snapshots
            .read()
            .map_err(|error| {
                RepoError::LockPoisoned(format!("rollback snapshot lock poisoned: {error:?}"))
            })?
            .get(&snapshot.id)
            .cloned()
            .ok_or_else(|| RepoError::RollbackFailed {
                snapshot: snapshot.id,
                reason: "snapshot is unknown to this repository".into(),
            })?;
        let mut files = self.files.write().map_err(|error| {
            RepoError::LockPoisoned(format!("rollback file lock poisoned: {error:?}"))
        })?;
        files.retain(|path, _| !Self::path_in_scope(path, &stored.scope));
        files.extend(stored.files);
        Ok(())
    }

    async fn exists(&self, path: &Path) -> Result<bool, RepoError> {
        let path = validate_workspace_path(path)?;
        let files = self
            .files
            .read()
            .map_err(|e| RepoError::LockPoisoned(format!("exists lock poisoned: {e:?}")))?;
        Ok(files.contains_key(&path))
    }

    async fn glob(&self, pattern: &str) -> Result<Vec<PathBuf>, RepoError> {
        let files = self
            .files
            .read()
            .map_err(|e| RepoError::LockPoisoned(format!("glob lock poisoned: {e:?}")))?;
        let globber = globset::Glob::new(pattern)
            .map_err(|e| RepoError::InvalidGlobPattern(e.to_string()))?;
        let matcher = globber.compile_matcher();

        let mut paths: Vec<_> = files
            .keys()
            .filter(|&path| matcher.is_match(path))
            .cloned()
            .collect();
        paths.sort();
        Ok(paths)
    }

    async fn diff(&self, from: &SnapshotId, to: &SnapshotId) -> Result<Vec<FileChange>, RepoError> {
        let snapshots = self.snapshots.read().map_err(|error| {
            RepoError::LockPoisoned(format!("diff snapshot lock poisoned: {error:?}"))
        })?;
        let from_files = &snapshots
            .get(from)
            .ok_or_else(|| RepoError::FileNotFound(PathBuf::from("from snapshot not found")))?
            .files;
        let to_files = &snapshots
            .get(to)
            .ok_or_else(|| RepoError::FileNotFound(PathBuf::from("to snapshot not found")))?
            .files;
        let paths: BTreeSet<_> = from_files.keys().chain(to_files.keys()).cloned().collect();
        let mut changes = Vec::new();
        for path in paths {
            match (from_files.get(&path), to_files.get(&path)) {
                (None, Some(content)) => changes.push(FileChange {
                    path: path.to_string_lossy().to_string(),
                    old_hash: None,
                    new_content: content.clone(),
                    change_type: ChangeType::Create,
                }),
                (Some(content), None) => changes.push(FileChange {
                    path: path.to_string_lossy().to_string(),
                    old_hash: Some(content_hash(content)),
                    new_content: Vec::new(),
                    change_type: ChangeType::Delete,
                }),
                (Some(old), Some(new)) if old != new => changes.push(FileChange {
                    path: path.to_string_lossy().to_string(),
                    old_hash: Some(content_hash(old)),
                    new_content: new.clone(),
                    change_type: ChangeType::Modify,
                }),
                _ => {}
            }
        }
        Ok(changes)
    }
}
