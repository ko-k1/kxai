use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;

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
    files: HashMap<PathBuf, Vec<u8>>,
}

impl MockRepository {
    pub fn new() -> Self {
        Self {
            files: HashMap::new(),
        }
    }
}

#[async_trait]
impl Repository for MockRepository {
    async fn read_file(&self, path: &PathBuf) -> Result<Vec<u8>, RepoError> {
        self.files
            .get(path)
            .cloned()
            .ok_or_else(|| RepoError::FileNotFound(path.clone()))
    }

    async fn write_file(&self, _path: &PathBuf, _content: &[u8]) -> Result<(), RepoError> {
        // Note: in a real impl this would need interior mutability
        Ok(())
    }

    async fn snapshot(&self, _scope: &[PathBuf]) -> Result<RepoSnapshot, RepoError> {
        let files = self
            .files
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
            files,
        })
    }

    async fn propose_change(&self, _proposal: ChangeProposal) -> Result<(), RepoError> {
        Ok(())
    }

    async fn commit(&self, _proposal_id: kxai_shared::id::ProposalId) -> Result<CommitId, RepoError> {
        Ok(CommitId::new())
    }

    async fn rollback(&self, _snapshot: RepoSnapshot) -> Result<(), RepoError> {
        Ok(())
    }

    async fn exists(&self, path: &PathBuf) -> Result<bool, RepoError> {
        Ok(self.files.contains_key(path))
    }

    async fn glob(&self, _pattern: &str) -> Result<Vec<PathBuf>, RepoError> {
        Ok(self.files.keys().cloned().collect())
    }

    async fn diff(&self, _from: &SnapshotId, _to: &SnapshotId) -> Result<Vec<FileChange>, RepoError> {
        Ok(vec![])
    }
}
