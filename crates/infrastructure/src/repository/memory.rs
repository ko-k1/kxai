//! Thread-safe in-memory repository adapter.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::RwLock;

use async_trait::async_trait;
use koteli_core::repository::{Repository, content_hash, validate_workspace_path};
use koteli_core::validation::WorkspaceView;
use koteli_shared::error::RepoError;

use crate::repository::poisoned;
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
        let files = self.files.read().map_err(poisoned("read_file"))?;
        files
            .get(&path)
            .cloned()
            .ok_or(RepoError::FileNotFound(path))
    }

    async fn file_len(&self, path: &Path) -> Result<Option<u64>, RepoError> {
        let path = validate_workspace_path(path)?;
        let files = self.files.read().map_err(poisoned("file_len"))?;
        files
            .get(&path)
            .map(|content| Some(content.len() as u64))
            .ok_or(RepoError::FileNotFound(path))
    }

    async fn write_file(&self, path: &Path, content: &[u8]) -> Result<(), RepoError> {
        let path = validate_workspace_path(path)?;
        let mut files = self.files.write().map_err(poisoned("write_file"))?;
        files.insert(path, content.to_vec());
        Ok(())
    }

    async fn snapshot(&self, scope: &[PathBuf]) -> Result<RepoSnapshot, RepoError> {
        let scope = Self::normalized_scope(scope)?;
        let selected: HashMap<PathBuf, Vec<u8>> = self
            .files
            .read()
            .map_err(poisoned("snapshot"))?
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
            .map_err(poisoned("snapshot store"))?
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

    async fn empty_snapshot(&self) -> Result<RepoSnapshot, RepoError> {
        let snapshot = RepoSnapshot {
            id: SnapshotId::new(),
            parent: None,
            files: HashMap::new(),
        };
        self.snapshots
            .write()
            .map_err(poisoned("snapshot store"))?
            .insert(
                snapshot.id,
                StoredSnapshot {
                    files: HashMap::new(),
                    scope: Vec::new(),
                },
            );
        Ok(snapshot)
    }

    async fn propose_change(&self, mut proposal: ChangeProposal) -> Result<(), RepoError> {
        let workspace = WorkspaceView::try_new(proposal.changes)?;
        proposal.changes = workspace.changes().to_vec();
        let mut proposals = self.proposals.write().map_err(poisoned("propose_change"))?;
        proposals.insert(proposal.id, proposal);
        Ok(())
    }

    async fn commit(
        &self,
        proposal_id: koteli_shared::id::ProposalId,
    ) -> Result<CommitId, RepoError> {
        let proposal = {
            let proposals = self.proposals.read().map_err(poisoned("commit proposal"))?;
            proposals
                .get(&proposal_id)
                .cloned()
                .ok_or(RepoError::ProposalNotFound(proposal_id))?
        };
        let mut files = self.files.write().map_err(poisoned("commit file"))?;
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
            .map_err(poisoned("commit proposal"))?
            .remove(&proposal_id);
        Ok(CommitId::new())
    }

    async fn rollback(&self, snapshot: RepoSnapshot) -> Result<(), RepoError> {
        let stored = self
            .snapshots
            .read()
            .map_err(poisoned("rollback snapshot"))?
            .get(&snapshot.id)
            .cloned()
            .ok_or_else(|| RepoError::RollbackFailed {
                snapshot: snapshot.id,
                reason: "snapshot is unknown to this repository".into(),
            })?;
        let mut files = self.files.write().map_err(poisoned("rollback file"))?;
        files.retain(|path, _| !Self::path_in_scope(path, &stored.scope));
        files.extend(stored.files);
        Ok(())
    }

    async fn exists(&self, path: &Path) -> Result<bool, RepoError> {
        let path = validate_workspace_path(path)?;
        let files = self.files.read().map_err(poisoned("exists"))?;
        Ok(files.contains_key(&path))
    }

    async fn glob(&self, pattern: &str) -> Result<Vec<PathBuf>, RepoError> {
        let files = self.files.read().map_err(poisoned("glob"))?;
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
        let snapshots = self.snapshots.read().map_err(poisoned("diff snapshot"))?;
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

#[cfg(test)]
mod staged_base_tests {
    use std::path::Path;
    use std::sync::Arc;

    use koteli_core::repository::{Repository, StagedBase};
    use koteli_shared::error::RepoError;
    use koteli_shared::event::{ChangeType, FileChange};

    use super::InMemoryRepository;

    fn change(path: &str, content: &[u8], change_type: ChangeType) -> FileChange {
        FileChange {
            path: path.into(),
            old_hash: None,
            new_content: content.to_vec(),
            change_type,
        }
    }

    /// I-099 S3: a worker's overlay tells a staged file's size, a pinned
    /// version's, a deleted file's as missing, and the base's for the rest,
    /// without reading any of them.
    #[tokio::test]
    async fn a_workspace_overlay_tells_staged_pinned_and_base_sizes() {
        use koteli_core::repository::WorkspaceRepository;

        let project = Arc::new(InMemoryRepository::new());
        for (path, content) in [
            ("src/base.rs", "base"),
            ("src/edit.rs", "old"),
            ("src/gone.rs", "gone"),
            ("src/pinned.rs", "current version"),
        ] {
            project
                .write_file(Path::new(path), content.as_bytes())
                .await
                .unwrap();
        }
        let overlay = WorkspaceRepository::new(project.clone());
        overlay
            .write_file(Path::new("src/edit.rs"), b"staged edit")
            .await
            .unwrap();
        overlay.delete_file(Path::new("src/gone.rs")).await.unwrap();
        assert!(
            overlay
                .pin(1, Path::new("src/pinned.rs"), Some(Arc::from(&b"old"[..])))
                .unwrap()
        );

        assert_eq!(
            overlay.file_len(Path::new("src/base.rs")).await.unwrap(),
            Some(4)
        );
        assert_eq!(
            overlay.file_len(Path::new("src/edit.rs")).await.unwrap(),
            Some(11)
        );
        assert_eq!(
            overlay.file_len(Path::new("src/pinned.rs")).await.unwrap(),
            Some(3)
        );
        assert!(matches!(
            overlay.file_len(Path::new("src/gone.rs")).await,
            Err(RepoError::FileNotFound(_))
        ));
    }

    /// I-099 S3: the in-memory store tells a file's size, and a staged base
    /// tells a staged file's, a deleted one's as missing, and the project's
    /// for the rest.
    #[tokio::test]
    async fn sizes_are_told_from_staged_and_stored_content() {
        let project = Arc::new(InMemoryRepository::new());
        project
            .write_file(Path::new("src/defs.rs"), b"old defs")
            .await
            .unwrap();
        project
            .write_file(Path::new("src/gone.rs"), b"to delete")
            .await
            .unwrap();
        project
            .write_file(Path::new("src/user.rs"), b"user")
            .await
            .unwrap();
        let base = StagedBase::new(
            project.clone(),
            &[
                change("src/defs.rs", b"new defs!", ChangeType::Modify),
                change("src/gone.rs", b"", ChangeType::Delete),
            ],
        );

        assert_eq!(
            project.file_len(Path::new("src/defs.rs")).await.unwrap(),
            Some(8)
        );
        assert!(matches!(
            project.file_len(Path::new("src/none.rs")).await,
            Err(RepoError::FileNotFound(_))
        ));
        assert_eq!(
            base.file_len(Path::new("src/defs.rs")).await.unwrap(),
            Some(9)
        );
        assert_eq!(
            base.file_len(Path::new("src/user.rs")).await.unwrap(),
            Some(4)
        );
        assert!(matches!(
            base.file_len(Path::new("src/gone.rs")).await,
            Err(RepoError::FileNotFound(_))
        ));
    }

    /// A step that waits for others reads their staged files over the
    /// project, and everything else from it (I-051 S4b).
    #[tokio::test]
    async fn a_staged_base_serves_earlier_steps_changes_over_the_project() {
        let project = Arc::new(InMemoryRepository::new());
        project
            .write_file(Path::new("src/defs.rs"), b"old defs")
            .await
            .unwrap();
        project
            .write_file(Path::new("src/gone.rs"), b"to delete")
            .await
            .unwrap();
        project
            .write_file(Path::new("src/user.rs"), b"user")
            .await
            .unwrap();
        let base = StagedBase::new(
            project.clone(),
            &[
                change("src/defs.rs", b"new defs", ChangeType::Modify),
                change("src/added.rs", b"added", ChangeType::Create),
                change("src/gone.rs", b"", ChangeType::Delete),
            ],
        );

        assert_eq!(
            base.read_file(Path::new("src/defs.rs")).await.unwrap(),
            b"new defs"
        );
        assert_eq!(
            base.read_file(Path::new("src/added.rs")).await.unwrap(),
            b"added"
        );
        assert_eq!(
            base.read_file(Path::new("src/user.rs")).await.unwrap(),
            b"user"
        );
        assert!(matches!(
            base.read_file(Path::new("src/gone.rs")).await,
            Err(RepoError::FileNotFound(_))
        ));
        assert!(!base.exists(Path::new("src/gone.rs")).await.unwrap());
        assert!(base.exists(Path::new("src/added.rs")).await.unwrap());
        let listed: Vec<String> = base
            .glob("src/*.rs")
            .await
            .unwrap()
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect();
        assert_eq!(listed, ["src/added.rs", "src/defs.rs", "src/user.rs"]);
        assert_eq!(
            project.read_file(Path::new("src/defs.rs")).await.unwrap(),
            b"old defs",
            "the project is untouched"
        );
    }
}
