use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use kxai_shared::error::RepoError;
use kxai_shared::event::{ChangeProposal, FileChange, RepoSnapshot};
use kxai_shared::id::{AgentId, CommitId, ProposalId, SnapshotId};
use kxai_shared::task::Task;

#[async_trait]
pub trait Repository: Send + Sync {
    async fn read_file(&self, path: &Path) -> Result<Vec<u8>, RepoError>;
    async fn write_file(&self, path: &Path, content: &[u8]) -> Result<(), RepoError>;
    async fn snapshot(&self, scope: &[PathBuf]) -> Result<RepoSnapshot, RepoError>;
    async fn propose_change(&self, proposal: ChangeProposal) -> Result<(), RepoError>;
    async fn commit(&self, proposal_id: ProposalId) -> Result<CommitId, RepoError>;
    async fn rollback(&self, snapshot: RepoSnapshot) -> Result<(), RepoError>;
    async fn exists(&self, path: &Path) -> Result<bool, RepoError>;
    async fn glob(&self, pattern: &str) -> Result<Vec<PathBuf>, RepoError>;
    async fn diff(&self, from: &SnapshotId, to: &SnapshotId) -> Result<Vec<FileChange>, RepoError>;
}

/// A per-worker write overlay. Reads fall through to the shared repository,
/// while writes remain private until the workflow validates and commits them.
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

/// Returns whether a repository-relative path addresses Kxai's private
/// content-addressed store. The comparison is ASCII case-insensitive so the
/// policy is identical on case-sensitive and case-insensitive filesystems.
pub fn is_reserved_repository_path(path: &Path) -> bool {
    let mut components = path.components().filter_map(|component| match component {
        Component::Normal(part) => Some(part.to_string_lossy()),
        _ => None,
    });
    matches!(
        (components.next(), components.next()),
        (Some(first), Some(second))
            if first.eq_ignore_ascii_case(".kxai")
                && second.eq_ignore_ascii_case("store")
    )
}

pub fn validate_workspace_path(path: &Path) -> Result<PathBuf, RepoError> {
    if path.as_os_str().is_empty() || path.is_absolute() {
        return Err(RepoError::InvalidPath {
            path: path.to_path_buf(),
            reason: "path must be a non-empty repository-relative path".into(),
        });
    }

    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => {
                let name = part.to_str().ok_or_else(|| RepoError::InvalidPath {
                    path: path.to_path_buf(),
                    reason: "repository paths must be valid Unicode".into(),
                })?;
                validate_portable_component(name, path)?;
                normalized.push(part);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(RepoError::InvalidPath {
                    path: path.to_path_buf(),
                    reason: "path traversal is not allowed".into(),
                });
            }
        }
    }

    if normalized.as_os_str().is_empty() || is_reserved_repository_path(&normalized) {
        return Err(RepoError::InvalidPath {
            path: path.to_path_buf(),
            reason: "path targets repository-internal storage".into(),
        });
    }
    Ok(normalized)
}

fn validate_portable_component(name: &str, path: &Path) -> Result<(), RepoError> {
    if name.ends_with(['.', ' '])
        || name
            .chars()
            .any(|character| character.is_ascii_control() || r#"<>:"\|?*"#.contains(character))
    {
        return Err(RepoError::InvalidPath {
            path: path.to_path_buf(),
            reason: format!("path component {name:?} is not portable across supported platforms"),
        });
    }

    let device_stem = name.split('.').next().unwrap_or(name);
    let reserved_device = matches!(
        device_stem.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    );
    if reserved_device {
        return Err(RepoError::InvalidPath {
            path: path.to_path_buf(),
            reason: format!("path component {name:?} is a reserved device name"),
        });
    }
    Ok(())
}

#[async_trait]
impl Repository for WorkspaceRepository {
    async fn read_file(&self, path: &Path) -> Result<Vec<u8>, RepoError> {
        let path = validate_workspace_path(path)?;
        if let Some(content) = self
            .files
            .read()
            .map_err(|error| {
                RepoError::LockPoisoned(format!("workspace read lock poisoned: {error:?}"))
            })?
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
            .map_err(|error| {
                RepoError::LockPoisoned(format!("workspace write lock poisoned: {error:?}"))
            })?
            .insert(path, content.to_vec());
        Ok(())
    }

    async fn snapshot(&self, scope: &[PathBuf]) -> Result<RepoSnapshot, RepoError> {
        self.base.snapshot(scope).await
    }

    async fn propose_change(&self, proposal: ChangeProposal) -> Result<(), RepoError> {
        self.base.propose_change(proposal).await
    }

    async fn commit(&self, proposal_id: ProposalId) -> Result<CommitId, RepoError> {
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
            .map_err(|error| {
                RepoError::LockPoisoned(format!("workspace exists lock poisoned: {error:?}"))
            })?
            .contains_key(&path)
        {
            return Ok(true);
        }
        self.base.exists(&path).await
    }

    async fn glob(&self, pattern: &str) -> Result<Vec<PathBuf>, RepoError> {
        let matcher = globset::Glob::new(pattern)
            .map_err(|error| RepoError::InvalidGlobPattern(error.to_string()))?
            .compile_matcher();
        let mut paths: HashSet<PathBuf> = self.base.glob(pattern).await?.into_iter().collect();
        let files = self.files.read().map_err(|error| {
            RepoError::LockPoisoned(format!("workspace glob lock poisoned: {error:?}"))
        })?;
        paths.extend(files.keys().filter(|path| matcher.is_match(path)).cloned());
        let mut paths: Vec<_> = paths.into_iter().collect();
        paths.sort();
        Ok(paths)
    }

    async fn diff(&self, from: &SnapshotId, to: &SnapshotId) -> Result<Vec<FileChange>, RepoError> {
        self.base.diff(from, to).await
    }
}

pub fn enforce_task_scope(
    task: &Task,
    changes: &[FileChange],
    agent_id: AgentId,
) -> Result<(), RepoError> {
    for change in changes {
        let path = PathBuf::from(&change.path);
        if !task.can_write_path(&path) {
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
    if task.writable_paths().is_empty() && !changes.is_empty() {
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
    use std::path::Path;

    use chrono::Utc;
    use kxai_shared::event::{ChangeType, FileChange};
    use kxai_shared::id::{AgentId, TaskId};
    use kxai_shared::task::{
        ContextKind, ContextRef, Scope, Task, TaskBudget, TaskState, ToolPermissions,
    };

    use super::{enforce_task_scope, validate_workspace_path};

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

    #[test]
    fn workspace_paths_reserve_internal_storage_on_every_platform() {
        for path in [".kxai/store/blob", ".KXAI/STORE/blob", ".KxAi/StOrE"] {
            assert!(validate_workspace_path(Path::new(path)).is_err(), "{path}");
        }
        assert!(validate_workspace_path(Path::new(".kxai/storehouse/file")).is_ok());
    }

    #[test]
    fn workspace_paths_reject_non_portable_components() {
        for path in [
            "src/file:stream",
            "src/trailing.",
            "src/trailing ",
            "src/CON",
            "src/com1.txt",
            "src/name?.rs",
        ] {
            assert!(validate_workspace_path(Path::new(path)).is_err(), "{path}");
        }
        #[cfg(not(windows))]
        assert!(validate_workspace_path(Path::new("src/back\\slash")).is_err());
        assert!(validate_workspace_path(Path::new("src/console.rs")).is_ok());
    }
}
