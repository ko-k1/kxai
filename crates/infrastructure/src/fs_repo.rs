use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use async_trait::async_trait;
use kxai_shared::error::RepoError;
use kxai_shared::event::{ChangeProposal, ChangeType, FileChange, FileEntry, RepoSnapshot};
use kxai_shared::id::{CommitId, ProposalId, SnapshotId};

use crate::repository::Repository;

pub struct FilesystemRepository {
    base_path: PathBuf,
    proposals: Mutex<HashMap<ProposalId, ChangeProposal>>,
    snapshots: Mutex<HashMap<SnapshotId, RepoSnapshot>>,
    commits: Mutex<Vec<(ProposalId, CommitId)>>,
}

impl FilesystemRepository {
    pub fn new(base_path: PathBuf) -> Self {
        std::fs::create_dir_all(&base_path).expect("failed to create base_path");
        Self {
            base_path: base_path
                .canonicalize()
                .expect("base_path must be a valid directory"),
            proposals: Mutex::new(HashMap::new()),
            snapshots: Mutex::new(HashMap::new()),
            commits: Mutex::new(Vec::new()),
        }
    }

    fn resolve(&self, path: &Path) -> Result<PathBuf, RepoError> {
        let joined = self.base_path.join(path);

        match joined.canonicalize() {
            Ok(canonical) if canonical.starts_with(&self.base_path) => Ok(canonical),
            Ok(_) => Err(RepoError::FileNotFound(path.to_path_buf())),
            Err(_) => {
                let parent = joined.parent().unwrap_or(&self.base_path);
                let canonical_parent = parent
                    .canonicalize()
                    .map_err(|_| RepoError::FileNotFound(path.to_path_buf()))?;
                let resolved = canonical_parent.join(joined.file_name().unwrap_or_default());
                if resolved.starts_with(&self.base_path) {
                    Ok(resolved)
                } else {
                    Err(RepoError::FileNotFound(path.to_path_buf()))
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
        tokio::fs::write(&resolved, content)
            .await
            .map_err(|_| RepoError::FileNotFound(path.clone()))
    }

    async fn snapshot(&self, scope: &[PathBuf]) -> Result<RepoSnapshot, RepoError> {
        let files = if scope.is_empty() {
            self.walk_files(&self.base_path)
        } else {
            scope
                .iter()
                .map(|p| self.base_path.join(p))
                .filter(|p| p.exists())
                .flat_map(|p| {
                    if p.is_dir() {
                        self.walk_files(&p)
                    } else {
                        vec![p]
                    }
                })
                .collect()
        };

        let mut entries = HashMap::new();
        for path in files {
            let rel = path
                .strip_prefix(&self.base_path)
                .unwrap_or(&path)
                .to_path_buf();
            let content = tokio::fs::read(&path)
                .await
                .map_err(|_| RepoError::FileNotFound(rel.clone()))?;
            entries.insert(
                rel.to_string_lossy().to_string(),
                FileEntry {
                    hash: Self::hash_content(&content),
                    size: content.len() as u64,
                },
            );
        }

        let snapshot = RepoSnapshot {
            id: SnapshotId::new(),
            parent: None,
            files: entries,
        };

        let mut snapshots = self.snapshots.lock().unwrap();
        snapshots.insert(snapshot.id, snapshot.clone());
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
                    tokio::fs::write(&resolved, &change.new_content)
                        .await
                        .map_err(|_| RepoError::FileNotFound(path))?;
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
        let mut commits = self.commits.lock().unwrap();
        commits.push((proposal_id, commit_id));
        Ok(commit_id)
    }

    async fn rollback(&self, _snapshot: RepoSnapshot) -> Result<(), RepoError> {
        Err(RepoError::RollbackFailed {
            snapshot: _snapshot.id,
            reason: "rollback not implemented".into(),
        })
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
        let (from_files, to_files) = {
            let snapshots = self.snapshots.lock().unwrap();
            let from_snap = snapshots
                .get(from)
                .ok_or_else(|| RepoError::FileNotFound(PathBuf::from("from snapshot not found")))?;
            let to_snap = snapshots
                .get(to)
                .ok_or_else(|| RepoError::FileNotFound(PathBuf::from("to snapshot not found")))?;
            (from_snap.files.clone(), to_snap.files.clone())
        };

        let mut changes = Vec::new();

        for (path, from_entry) in &from_files {
            match to_files.get(path) {
                Some(to_entry) if to_entry.hash != from_entry.hash => {
                    let resolved = self.base_path.join(path);
                    let content = tokio::fs::read(&resolved)
                        .await
                        .map_err(|_| RepoError::FileNotFound(PathBuf::from(path.clone())))?;
                    changes.push(FileChange {
                        path: path.clone(),
                        old_hash: Some(from_entry.hash.clone()),
                        new_content: content,
                        change_type: ChangeType::Modify,
                    });
                }
                None => {
                    changes.push(FileChange {
                        path: path.clone(),
                        old_hash: Some(from_entry.hash.clone()),
                        new_content: vec![],
                        change_type: ChangeType::Delete,
                    });
                }
                _ => {}
            }
        }

        for path in to_files.keys() {
            if !from_files.contains_key(path) {
                let resolved = self.base_path.join(path);
                let content = tokio::fs::read(&resolved)
                    .await
                    .map_err(|_| RepoError::FileNotFound(PathBuf::from(path.clone())))?;
                changes.push(FileChange {
                    path: path.clone(),
                    old_hash: None,
                    new_content: content,
                    change_type: ChangeType::Create,
                });
            }
        }

        Ok(changes)
    }
}
