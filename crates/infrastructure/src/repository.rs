use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::RwLock;

use async_trait::async_trait;
use kxai_shared::error::RepoError;
use kxai_shared::event::{ChangeProposal, FileChange, RepoSnapshot};
use kxai_shared::id::{CommitId, SnapshotId};

#[async_trait]
pub trait Repository: Send + Sync {
    async fn read_file(&self, path: &Path) -> Result<Vec<u8>, RepoError>;
    async fn write_file(&self, path: &Path, content: &[u8]) -> Result<(), RepoError>;
    async fn snapshot(&self, scope: &[PathBuf]) -> Result<RepoSnapshot, RepoError>;
    async fn propose_change(&self, proposal: ChangeProposal) -> Result<(), RepoError>;
    async fn commit(&self, proposal_id: kxai_shared::id::ProposalId)
    -> Result<CommitId, RepoError>;
    async fn rollback(&self, snapshot: RepoSnapshot) -> Result<(), RepoError>;
    async fn exists(&self, path: &Path) -> Result<bool, RepoError>;
    async fn glob(&self, pattern: &str) -> Result<Vec<PathBuf>, RepoError>;
    async fn diff(&self, from: &SnapshotId, to: &SnapshotId) -> Result<Vec<FileChange>, RepoError>;
}

pub struct MockRepository {
    files: RwLock<HashMap<PathBuf, Vec<u8>>>,
    proposals: RwLock<HashMap<kxai_shared::id::ProposalId, ChangeProposal>>,
}

impl Default for MockRepository {
    fn default() -> Self {
        Self::new()
    }
}

impl MockRepository {
    pub fn new() -> Self {
        Self {
            files: RwLock::new(HashMap::new()),
            proposals: RwLock::new(HashMap::new()),
        }
    }
}

#[async_trait]
impl Repository for MockRepository {
    async fn read_file(&self, path: &Path) -> Result<Vec<u8>, RepoError> {
        let files = self
            .files
            .read()
            .map_err(|e| RepoError::LockPoisoned(format!("read_file lock poisoned: {e:?}")))?;
        files
            .get(path)
            .cloned()
            .ok_or_else(|| RepoError::FileNotFound(path.to_path_buf()))
    }

    async fn write_file(&self, path: &Path, content: &[u8]) -> Result<(), RepoError> {
        let mut files = self
            .files
            .write()
            .map_err(|e| RepoError::LockPoisoned(format!("write_file lock poisoned: {e:?}")))?;
        files.insert(path.to_path_buf(), content.to_vec());
        Ok(())
    }

    async fn snapshot(&self, _scope: &[PathBuf]) -> Result<RepoSnapshot, RepoError> {
        let files = self
            .files
            .read()
            .map_err(|e| RepoError::LockPoisoned(format!("snapshot lock poisoned: {e:?}")))?;
        let entries = files
            .iter()
            .map(|(path, content)| {
                let mut hasher = DefaultHasher::new();
                content.hash(&mut hasher);
                let hash = format!("{:x}", hasher.finish());
                (
                    path.to_string_lossy().to_string(),
                    kxai_shared::event::FileEntry {
                        hash,
                        size: content.len() as u64,
                    },
                )
            })
            .collect();

        Ok(RepoSnapshot {
            id: SnapshotId::new(),
            parent: None,
            files: entries,
        })
    }

    async fn propose_change(&self, proposal: ChangeProposal) -> Result<(), RepoError> {
        let mut proposals = self
            .proposals
            .write()
            .map_err(|e| RepoError::LockPoisoned(format!("propose_change lock poisoned: {e:?}")))?;
        proposals.insert(proposal.id, proposal);
        Ok(())
    }

    async fn commit(
        &self,
        proposal_id: kxai_shared::id::ProposalId,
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
        Ok(CommitId::new())
    }

    async fn rollback(&self, _snapshot: RepoSnapshot) -> Result<(), RepoError> {
        Ok(())
    }

    async fn exists(&self, path: &Path) -> Result<bool, RepoError> {
        let files = self
            .files
            .read()
            .map_err(|e| RepoError::LockPoisoned(format!("exists lock poisoned: {e:?}")))?;
        Ok(files.contains_key(path))
    }

    async fn glob(&self, pattern: &str) -> Result<Vec<PathBuf>, RepoError> {
        let files = self
            .files
            .read()
            .map_err(|e| RepoError::LockPoisoned(format!("glob lock poisoned: {e:?}")))?;
        let globber = globset::Glob::new(pattern)
            .map_err(|e| RepoError::InvalidGlobPattern(e.to_string()))?;
        let matcher = globber.compile_matcher();

        Ok(files
            .keys()
            .filter(|&path| matcher.is_match(path))
            .cloned()
            .collect())
    }

    async fn diff(
        &self,
        _from: &SnapshotId,
        _to: &SnapshotId,
    ) -> Result<Vec<FileChange>, RepoError> {
        Ok(vec![])
    }
}

pub fn enforce_task_scope(
    task: &kxai_shared::task::Task,
    changes: &[kxai_shared::event::FileChange],
    agent_id: kxai_shared::id::AgentId,
) -> Result<(), RepoError> {
    let writable: HashSet<PathBuf> = task.writable_paths().into_iter().collect();
    for change in changes {
        let path = PathBuf::from(&change.path);
        if !writable.contains(&path) {
            return Err(RepoError::WriteDenied {
                path,
                agent: agent_id,
                capability: kxai_shared::capability::Capability {
                    resource: kxai_shared::capability::ResourcePattern("*".into()),
                    actions: vec![kxai_shared::capability::Action::Write],
                },
            });
        }
    }
    if writable.is_empty() && !changes.is_empty() {
        return Err(RepoError::WriteDenied {
            path: PathBuf::from("<empty-scope>"),
            agent: agent_id,
            capability: kxai_shared::capability::Capability {
                resource: kxai_shared::capability::ResourcePattern("*".into()),
                actions: vec![kxai_shared::capability::Action::Write],
            },
        });
    }
    for change in changes {
        if matches!(change.change_type, kxai_shared::event::ChangeType::Rename) {
            return Err(RepoError::SemanticConflict {
                affected_traits: vec![],
                impacted_agents: vec![agent_id],
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use kxai_shared::event::{ChangeType, FileChange};
    use kxai_shared::id::{AgentId, TaskId};
    use kxai_shared::task::{
        ContextKind, ContextRef, Scope, Task, TaskBudget, TaskKind, TaskState, ToolPermissions,
    };

    use super::enforce_task_scope;

    fn task() -> Task {
        Task {
            id: TaskId::new(),
            description: "scope test".into(),
            kind: TaskKind::Implement,
            state: TaskState::Queued,
            priority: 0,
            dependencies: vec![],
            owner: None,
            context_refs: vec![ContextRef {
                kind: ContextKind::File,
                id: "src/lib.rs".into(),
                scope: Scope::ReadWrite,
            }],
            budget: TaskBudget::default(),
            created_at: Utc::now(),
            deadline: None,
            agent_profile: None,
            tool_permissions: ToolPermissions::default(),
            retry_feedback: Vec::new(),
        }
    }

    #[test]
    fn scope_check_allows_in_scope_write() {
        let result = enforce_task_scope(
            &task(),
            &[FileChange {
                path: "src/lib.rs".into(),
                old_hash: None,
                new_content: b"ok".to_vec(),
                change_type: ChangeType::Modify,
            }],
            AgentId::new(),
        );
        assert!(result.is_ok());
    }

    #[test]
    fn scope_check_rejects_out_of_scope_write() {
        let result = enforce_task_scope(
            &task(),
            &[FileChange {
                path: "src/other.rs".into(),
                old_hash: None,
                new_content: b"nope".to_vec(),
                change_type: ChangeType::Modify,
            }],
            AgentId::new(),
        );
        assert!(result.is_err());
    }
}
