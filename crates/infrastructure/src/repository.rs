use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::sync::RwLock;

use async_trait::async_trait;
use kxai_shared::error::RepoError;
use kxai_shared::event::{ChangeProposal, FileChange, RepoSnapshot};
use kxai_shared::id::{CommitId, SnapshotId};

#[async_trait]
pub trait Repository: Send + Sync {
    async fn read_file(&self, path: &PathBuf) -> Result<Vec<u8>, RepoError>;
    async fn write_file(&self, path: &PathBuf, content: &[u8]) -> Result<(), RepoError>;
    async fn snapshot(&self, scope: &[PathBuf]) -> Result<RepoSnapshot, RepoError>;
    async fn propose_change(&self, proposal: ChangeProposal) -> Result<(), RepoError>;
    async fn commit(&self, proposal_id: kxai_shared::id::ProposalId) -> Result<CommitId, RepoError>;
    async fn rollback(&self, snapshot: RepoSnapshot) -> Result<(), RepoError>;
    async fn exists(&self, path: &PathBuf) -> Result<bool, RepoError>;
    async fn glob(&self, pattern: &str) -> Result<Vec<PathBuf>, RepoError>;
    async fn diff(&self, from: &SnapshotId, to: &SnapshotId) -> Result<Vec<FileChange>, RepoError>;
}

pub struct MockRepository {
    files: RwLock<HashMap<PathBuf, Vec<u8>>>,
}

impl MockRepository {
    pub fn new() -> Self {
        Self {
            files: RwLock::new(HashMap::new()),
        }
    }
}

#[async_trait]
impl Repository for MockRepository {
    async fn read_file(&self, path: &PathBuf) -> Result<Vec<u8>, RepoError> {
        let files = self.files.read().map_err(|e| RepoError::LockPoisoned(format!("read_file lock poisoned: {e:?}")))?;
        files
            .get(path)
            .cloned()
            .ok_or_else(|| RepoError::FileNotFound(path.clone()))
    }

    async fn write_file(&self, path: &PathBuf, content: &[u8]) -> Result<(), RepoError> {
        let mut files = self.files.write().map_err(|e| RepoError::LockPoisoned(format!("write_file lock poisoned: {e:?}")))?;
        files.insert(path.clone(), content.to_vec());
        Ok(())
    }

    async fn snapshot(&self, _scope: &[PathBuf]) -> Result<RepoSnapshot, RepoError> {
        let files = self.files.read().map_err(|e| RepoError::LockPoisoned(format!("snapshot lock poisoned: {e:?}")))?;
        let entries = files
            .iter()
            .map(|(path, content)| {
                let mut hasher = DefaultHasher::new();
                content.hash(&mut hasher);
                let hash = format!("{:x}", hasher.finish());
                (path.to_string_lossy().to_string(), kxai_shared::event::FileEntry {
                    hash,
                    size: content.len() as u64,
                })
            })
            .collect();

        Ok(RepoSnapshot {
            id: SnapshotId::new(),
            parent: None,
            files: entries,
        })
    }

    async fn propose_change(&self, proposal: ChangeProposal) -> Result<(), RepoError> {
        let mut files = self.files.write().map_err(|e| RepoError::LockPoisoned(format!("propose_change lock poisoned: {e:?}")))?;
        for change in &proposal.changes {
            let path = PathBuf::from(&change.path);
            match change.change_type {
                kxai_shared::event::ChangeType::Create | kxai_shared::event::ChangeType::Modify => {
                    files.insert(path, change.new_content.clone());
                }
                kxai_shared::event::ChangeType::Delete => {
                    files.remove(&path);
                }
                kxai_shared::event::ChangeType::Rename => {
                    return Err(RepoError::FileNotFound(path));
                }
            }
        }
        Ok(())
    }

    async fn commit(&self, _proposal_id: kxai_shared::id::ProposalId) -> Result<CommitId, RepoError> {
        Ok(CommitId::new())
    }

    async fn rollback(&self, _snapshot: RepoSnapshot) -> Result<(), RepoError> {
        Ok(())
    }

    async fn exists(&self, path: &PathBuf) -> Result<bool, RepoError> {
        let files = self.files.read().map_err(|e| RepoError::LockPoisoned(format!("exists lock poisoned: {e:?}")))?;
        Ok(files.contains_key(path))
    }

    async fn glob(&self, pattern: &str) -> Result<Vec<PathBuf>, RepoError> {
        let files = self.files.read().map_err(|e| RepoError::LockPoisoned(format!("glob lock poisoned: {e:?}")))?;
        let globber = globset::Glob::new(pattern)
            .map_err(|e| RepoError::InvalidGlobPattern(e.to_string()))?;
        let matcher = globber.compile_matcher();

        Ok(files.keys()
            .cloned()
            .filter(|path| matcher.is_match(path))
            .collect())
    }

    async fn diff(&self, _from: &SnapshotId, _to: &SnapshotId) -> Result<Vec<FileChange>, RepoError> {
        Ok(vec![])
    }
}
