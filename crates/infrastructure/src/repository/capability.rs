//! Repository adapter that enforces per-agent capability grants.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use koteli_core::repository::Repository;
use koteli_shared::capability::{Action, Capability};
use koteli_shared::error::RepoError;
use koteli_shared::event::{ChangeProposal, FileChange, RepoSnapshot};
use koteli_shared::id::{AgentId, CommitId, ProposalId, SnapshotId};
use tracing::warn;

pub struct CapabilityEnforcer {
    inner: Arc<dyn Repository>,
    agent_id: AgentId,
    capabilities: Vec<Capability>,
    authorized_proposals: Mutex<HashSet<ProposalId>>,
}

impl CapabilityEnforcer {
    pub fn new(
        inner: Arc<dyn Repository>,
        agent_id: AgentId,
        capabilities: Vec<Capability>,
    ) -> Self {
        Self {
            inner,
            agent_id,
            capabilities,
            authorized_proposals: Mutex::new(HashSet::new()),
        }
    }

    fn is_allowed(&self, path: &Path, action: Action) -> bool {
        let path_str = path.to_string_lossy();
        self.capabilities
            .iter()
            .any(|cap| cap.actions.contains(&action) && cap.resource.matches(&path_str))
    }

    fn check_capability(&self, path: &Path, action: Action) -> Result<(), RepoError> {
        if self.is_allowed(path, action) {
            return Ok(());
        }
        let path_str = path.to_string_lossy();
        let denied = Capability {
            resource: koteli_shared::capability::ResourcePattern("*".into()),
            actions: vec![action],
        };
        warn!(
            agent = %self.agent_id,
            path = %path_str,
            action = ?action,
            "capability denied"
        );
        Err(RepoError::WriteDenied {
            path: path.to_path_buf(),
            agent: self.agent_id,
            capability: denied,
        })
    }
}

#[async_trait]
impl Repository for CapabilityEnforcer {
    async fn read_file(&self, path: &Path) -> Result<Vec<u8>, RepoError> {
        self.check_capability(path, Action::Read)?;
        self.inner.read_file(path).await
    }

    async fn write_file(&self, path: &Path, content: &[u8]) -> Result<(), RepoError> {
        self.check_capability(path, Action::Write)?;
        self.inner.write_file(path, content).await
    }

    async fn snapshot(&self, scope: &[PathBuf]) -> Result<RepoSnapshot, RepoError> {
        self.inner.snapshot(scope).await
    }

    async fn propose_change(&self, proposal: ChangeProposal) -> Result<(), RepoError> {
        for change in &proposal.changes {
            let action = match change.change_type {
                koteli_shared::event::ChangeType::Create
                | koteli_shared::event::ChangeType::Modify => Action::Write,
                koteli_shared::event::ChangeType::Delete => Action::Delete,
                koteli_shared::event::ChangeType::Rename => {
                    return Err(RepoError::InvalidPath {
                        path: PathBuf::from(&change.path),
                        reason: "rename changes are not supported".into(),
                    });
                }
            };
            self.check_capability(Path::new(&change.path), action)?;
        }
        let proposal_id = proposal.id;
        self.inner.propose_change(proposal).await?;
        self.authorized_proposals
            .lock()
            .map_err(|error| {
                RepoError::LockPoisoned(format!("authorized proposal lock poisoned: {error}"))
            })?
            .insert(proposal_id);
        Ok(())
    }

    async fn commit(
        &self,
        proposal_id: koteli_shared::id::ProposalId,
    ) -> Result<CommitId, RepoError> {
        let authorized = self
            .authorized_proposals
            .lock()
            .map_err(|error| {
                RepoError::LockPoisoned(format!("authorized proposal lock poisoned: {error}"))
            })?
            .contains(&proposal_id);
        if !authorized {
            return Err(RepoError::WriteDenied {
                path: PathBuf::from(format!("<proposal:{proposal_id}>")),
                agent: self.agent_id,
                capability: Capability {
                    resource: koteli_shared::capability::ResourcePattern("*".into()),
                    actions: vec![Action::Write],
                },
            });
        }

        let commit_id = self.inner.commit(proposal_id).await?;
        self.authorized_proposals
            .lock()
            .map_err(|error| {
                RepoError::LockPoisoned(format!("authorized proposal lock poisoned: {error}"))
            })?
            .remove(&proposal_id);
        Ok(commit_id)
    }

    async fn rollback(&self, snapshot: RepoSnapshot) -> Result<(), RepoError> {
        self.inner.rollback(snapshot).await
    }

    async fn exists(&self, path: &Path) -> Result<bool, RepoError> {
        self.check_capability(path, Action::Read)?;
        self.inner.exists(path).await
    }

    async fn glob(&self, pattern: &str) -> Result<Vec<PathBuf>, RepoError> {
        Ok(self
            .inner
            .glob(pattern)
            .await?
            .into_iter()
            .filter(|path| self.is_allowed(path, Action::Read))
            .collect())
    }

    async fn diff(&self, from: &SnapshotId, to: &SnapshotId) -> Result<Vec<FileChange>, RepoError> {
        self.inner.diff(from, to).await
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use koteli_shared::capability::{Action, Capability, ResourcePattern};
    use koteli_shared::event::{ChangeProposal, ChangeType, FileChange};
    use koteli_shared::id::{AgentId, ProposalId, SnapshotId, TaskId};

    use super::*;
    use crate::repository::InMemoryRepository;

    #[tokio::test]
    async fn allows_read_with_matching_capability() {
        let inner = Arc::new(InMemoryRepository::new());
        inner
            .write_file(&PathBuf::from("src/lib.rs"), b"code")
            .await
            .unwrap();

        let enforcer = CapabilityEnforcer::new(
            inner,
            AgentId::new(),
            vec![Capability {
                resource: ResourcePattern("src/**".into()),
                actions: vec![Action::Read],
            }],
        );

        let result = enforcer.read_file(&PathBuf::from("src/lib.rs")).await;
        assert!(result.is_ok());
        assert_eq!(result.unwrap(), b"code");
    }

    #[tokio::test]
    async fn denies_write_without_write_capability() {
        let inner = Arc::new(InMemoryRepository::new());

        let enforcer = CapabilityEnforcer::new(
            inner,
            AgentId::new(),
            vec![Capability {
                resource: ResourcePattern("src/**".into()),
                actions: vec![Action::Read],
            }],
        );

        let result = enforcer
            .write_file(&PathBuf::from("src/lib.rs"), b"code")
            .await;
        assert!(result.is_err());
        match result.unwrap_err() {
            RepoError::WriteDenied { .. } => {}
            other => panic!("expected WriteDenied, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn allows_write_with_write_capability() {
        let inner = Arc::new(InMemoryRepository::new());

        let enforcer = CapabilityEnforcer::new(
            inner,
            AgentId::new(),
            vec![Capability {
                resource: ResourcePattern("src/**".into()),
                actions: vec![Action::Read, Action::Write],
            }],
        );

        let result = enforcer
            .write_file(&PathBuf::from("src/lib.rs"), b"code")
            .await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn denies_access_to_path_not_matching_resource_pattern() {
        let inner = Arc::new(InMemoryRepository::new());

        let enforcer = CapabilityEnforcer::new(
            inner,
            AgentId::new(),
            vec![Capability {
                resource: ResourcePattern("src/**".into()),
                actions: vec![Action::Read],
            }],
        );

        let result = enforcer.read_file(&PathBuf::from("Cargo.toml")).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn denies_unauthorized_proposal_before_it_reaches_repository() {
        let inner = Arc::new(InMemoryRepository::new());
        let enforcer = CapabilityEnforcer::new(
            inner.clone(),
            AgentId::new(),
            vec![Capability {
                resource: ResourcePattern("src/**".into()),
                actions: vec![Action::Write],
            }],
        );
        let proposal_id = ProposalId::new();
        let proposal = ChangeProposal {
            id: proposal_id,
            task_id: TaskId::new(),
            agent_id: AgentId::new(),
            based_on_snapshot: SnapshotId::new(),
            changes: vec![FileChange {
                path: "Cargo.toml".into(),
                old_hash: None,
                new_content: b"denied".to_vec(),
                change_type: ChangeType::Create,
            }],
            reasoning: "test".into(),
        };

        let error = enforcer.propose_change(proposal).await.unwrap_err();

        assert!(matches!(error, RepoError::WriteDenied { .. }));
        assert!(matches!(
            inner.commit(proposal_id).await,
            Err(RepoError::ProposalNotFound(id)) if id == proposal_id
        ));
    }

    #[tokio::test]
    async fn commit_requires_proposal_authorized_by_same_enforcer() {
        let inner = Arc::new(InMemoryRepository::new());
        let proposal_id = ProposalId::new();
        inner
            .propose_change(ChangeProposal {
                id: proposal_id,
                task_id: TaskId::new(),
                agent_id: AgentId::new(),
                based_on_snapshot: SnapshotId::new(),
                changes: vec![],
                reasoning: "preexisting".into(),
            })
            .await
            .unwrap();
        let enforcer = CapabilityEnforcer::new(
            inner,
            AgentId::new(),
            vec![Capability {
                resource: ResourcePattern("*".into()),
                actions: vec![Action::Write],
            }],
        );

        let error = enforcer.commit(proposal_id).await.unwrap_err();

        assert!(matches!(error, RepoError::WriteDenied { .. }));
    }
}
