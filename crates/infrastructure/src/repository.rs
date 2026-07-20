use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, RwLock};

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

/// A per-worker write overlay. Reads fall through to the shared repository,
/// while writes remain private until the workflow validates and commits the
/// resulting `FileChange` values against the shared repository.
pub struct WorkspaceRepository {
    base: Arc<dyn Repository>,
    files: RwLock<HashMap<PathBuf, Vec<u8>>>,
}

impl WorkspaceRepository {
    pub fn new(base: Arc<dyn Repository>) -> Self {
        Self {
            base,
            files: RwLock::new(HashMap::new()),
        }
    }
}

pub fn content_hash(content: &[u8]) -> String {
    blake3::hash(content).to_hex().to_string()
}

fn validate_workspace_path(path: &Path) -> Result<PathBuf, RepoError> {
    if path.as_os_str().is_empty() || path.is_absolute() {
        return Err(RepoError::InvalidPath {
            path: path.to_path_buf(),
            reason: "path must be a non-empty repository-relative path".into(),
        });
    }

    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => normalized.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(RepoError::InvalidPath {
                    path: path.to_path_buf(),
                    reason: "path traversal is not allowed".into(),
                });
            }
        }
    }

    if normalized.as_os_str().is_empty()
        || normalized == Path::new(".kxai/store")
        || normalized.starts_with(".kxai/store")
    {
        return Err(RepoError::InvalidPath {
            path: path.to_path_buf(),
            reason: "path targets repository-internal storage".into(),
        });
    }
    Ok(normalized)
}

#[async_trait]
impl Repository for WorkspaceRepository {
    async fn read_file(&self, path: &Path) -> Result<Vec<u8>, RepoError> {
        let path = validate_workspace_path(path)?;
        if let Some(content) = self
            .files
            .read()
            .map_err(|e| RepoError::LockPoisoned(format!("workspace read lock poisoned: {e:?}")))?
            .get(&path)
            .cloned()
        {
            return Ok(content);
        }
        self.base.read_file(&path).await
    }

    async fn write_file(&self, path: &Path, content: &[u8]) -> Result<(), RepoError> {
        let path = validate_workspace_path(path)?;
        self.files
            .write()
            .map_err(|e| RepoError::LockPoisoned(format!("workspace write lock poisoned: {e:?}")))?
            .insert(path, content.to_vec());
        Ok(())
    }

    async fn snapshot(&self, scope: &[PathBuf]) -> Result<RepoSnapshot, RepoError> {
        self.base.snapshot(scope).await
    }

    async fn propose_change(&self, proposal: ChangeProposal) -> Result<(), RepoError> {
        self.base.propose_change(proposal).await
    }

    async fn commit(
        &self,
        proposal_id: kxai_shared::id::ProposalId,
    ) -> Result<CommitId, RepoError> {
        self.base.commit(proposal_id).await
    }

    async fn rollback(&self, snapshot: RepoSnapshot) -> Result<(), RepoError> {
        self.base.rollback(snapshot).await
    }

    async fn exists(&self, path: &Path) -> Result<bool, RepoError> {
        let path = validate_workspace_path(path)?;
        if self
            .files
            .read()
            .map_err(|e| RepoError::LockPoisoned(format!("workspace exists lock poisoned: {e:?}")))?
            .contains_key(&path)
        {
            return Ok(true);
        }
        self.base.exists(&path).await
    }

    async fn glob(&self, pattern: &str) -> Result<Vec<PathBuf>, RepoError> {
        let matcher = globset::Glob::new(pattern)
            .map_err(|e| RepoError::InvalidGlobPattern(e.to_string()))?
            .compile_matcher();
        let mut paths: HashSet<PathBuf> = self.base.glob(pattern).await?.into_iter().collect();
        let files = self
            .files
            .read()
            .map_err(|e| RepoError::LockPoisoned(format!("workspace glob lock poisoned: {e:?}")))?;
        paths.extend(files.keys().filter(|path| matcher.is_match(path)).cloned());
        let mut paths: Vec<_> = paths.into_iter().collect();
        paths.sort();
        Ok(paths)
    }

    async fn diff(&self, from: &SnapshotId, to: &SnapshotId) -> Result<Vec<FileChange>, RepoError> {
        self.base.diff(from, to).await
    }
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
        ContextKind, ContextRef, Scope, Task, TaskBudget, TaskState, ToolPermissions,
    };

    use super::enforce_task_scope;

    fn task() -> Task {
        Task {
            id: TaskId::new(),
            description: "scope test".into(),
            kind: "implement".into(),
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
