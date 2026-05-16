use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use kxai_shared::capability::{Action, Capability};
use kxai_shared::error::RepoError;
use kxai_shared::event::{ChangeProposal, FileChange, RepoSnapshot};
use kxai_shared::id::{AgentId, CommitId, SnapshotId};
use tracing::warn;

use crate::repository::Repository;

pub struct CapabilityEnforcer {
    inner: Arc<dyn Repository>,
    agent_id: AgentId,
    capabilities: Vec<Capability>,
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
        }
    }

    fn check_capability(&self, path: &PathBuf, action: Action) -> Result<(), RepoError> {
        let path_str = path.to_string_lossy();
        for cap in &self.capabilities {
            if cap.actions.contains(&action) && cap.resource.matches(&path_str) {
                return Ok(());
            }
        }
        let denied = Capability {
            resource: kxai_shared::capability::ResourcePattern("*".into()),
            actions: vec![action],
        };
        warn!(
            agent = %self.agent_id,
            path = %path_str,
            action = ?action,
            "capability denied"
        );
        Err(RepoError::WriteDenied {
            path: path.clone(),
            agent: self.agent_id,
            capability: denied,
        })
    }
}

#[async_trait]
impl Repository for CapabilityEnforcer {
    async fn read_file(&self, path: &PathBuf) -> Result<Vec<u8>, RepoError> {
        self.check_capability(path, Action::Read)?;
        self.inner.read_file(path).await
    }

    async fn write_file(&self, path: &PathBuf, content: &[u8]) -> Result<(), RepoError> {
        self.check_capability(path, Action::Write)?;
        self.inner.write_file(path, content).await
    }

    async fn snapshot(&self, scope: &[PathBuf]) -> Result<RepoSnapshot, RepoError> {
        self.inner.snapshot(scope).await
    }

    async fn propose_change(&self, proposal: ChangeProposal) -> Result<(), RepoError> {
        self.inner.propose_change(proposal).await
    }

    async fn commit(&self, proposal_id: kxai_shared::id::ProposalId) -> Result<CommitId, RepoError> {
        self.inner.commit(proposal_id).await
    }

    async fn rollback(&self, snapshot: RepoSnapshot) -> Result<(), RepoError> {
        self.inner.rollback(snapshot).await
    }

    async fn exists(&self, path: &PathBuf) -> Result<bool, RepoError> {
        self.check_capability(path, Action::Read)?;
        self.inner.exists(path).await
    }

    async fn glob(&self, pattern: &str) -> Result<Vec<PathBuf>, RepoError> {
        self.inner.glob(pattern).await
    }

    async fn diff(&self, from: &SnapshotId, to: &SnapshotId) -> Result<Vec<FileChange>, RepoError> {
        self.inner.diff(from, to).await
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use kxai_shared::capability::{Action, Capability, ResourcePattern};
    use kxai_shared::id::AgentId;

    use super::*;
    use crate::repository::MockRepository;

    #[tokio::test]
    async fn allows_read_with_matching_capability() {
        let inner = Arc::new(MockRepository::new());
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
        let inner = Arc::new(MockRepository::new());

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
        let inner = Arc::new(MockRepository::new());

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
        let inner = Arc::new(MockRepository::new());

        let enforcer = CapabilityEnforcer::new(
            inner,
            AgentId::new(),
            vec![Capability {
                resource: ResourcePattern("src/**".into()),
                actions: vec![Action::Read],
            }],
        );

        let result = enforcer
            .read_file(&PathBuf::from("Cargo.toml"))
            .await;
        assert!(result.is_err());
    }
}
