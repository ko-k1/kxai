//! Repository adapter that enforces per-agent capability grants.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use koteli_core::audit::DecisionRecorder;
use koteli_core::repository::Repository;
use koteli_shared::capability::{Action, Capability};
use koteli_shared::error::RepoError;

use crate::repository::poisoned;
use koteli_shared::event::{
    ChangeProposal, DecidedBy, DecisionAction, DecisionOutcome, DecisionPoint, FileChange,
    RepoSnapshot, SecurityDecision,
};
use koteli_shared::id::{AgentId, CommitId, ProposalId, SnapshotId};
use tracing::warn;

pub struct CapabilityEnforcer {
    inner: Arc<dyn Repository>,
    agent_id: AgentId,
    capabilities: Vec<Capability>,
    authorized_proposals: Mutex<HashSet<ProposalId>>,
    /// Where denials are recorded for the audit trail; none records nothing.
    recorder: Option<DecisionRecorder>,
    /// The agent's signed grant, verified before each change (I-058 S2).
    signed: Option<SignedCheck>,
}

/// A signed grant and what it is checked against.
struct SignedCheck {
    grant: koteli_core::authority::SignedGrant,
    node: crate::node_identity::NodeIdentity,
    task: koteli_shared::id::TaskId,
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
            recorder: None,
            signed: None,
        }
    }

    /// Verify `grant`, issued by `node` for `task`, before each change this
    /// enforcer allows.
    pub fn with_signed_grant(
        mut self,
        grant: koteli_core::authority::SignedGrant,
        node: crate::node_identity::NodeIdentity,
        task: koteli_shared::id::TaskId,
    ) -> Self {
        self.signed = Some(SignedCheck { grant, node, task });
        self
    }

    /// Record each denial through `recorder`.
    pub fn with_recorder(mut self, recorder: DecisionRecorder) -> Self {
        self.recorder = Some(recorder);
        self
    }

    async fn record_denial(&self, subject: &str, action: DecisionAction, reason: &str) {
        if let Some(recorder) = &self.recorder {
            let decision = SecurityDecision::new(
                DecisionOutcome::Denied,
                DecisionPoint::Capability,
                DecidedBy::Policy,
                subject,
                action,
            )
            .with_agent(self.agent_id)
            .with_reason(reason);
            recorder.record(decision).await;
        }
    }

    fn is_allowed(&self, path: &Path, action: Action) -> bool {
        let path_str = path.to_string_lossy();
        self.capabilities
            .iter()
            .any(|cap| cap.actions.contains(&action) && cap.resource.matches(&path_str))
    }

    async fn check_capability(&self, path: &Path, action: Action) -> Result<(), RepoError> {
        // WHY before the grants themselves: a grant edited, expired, or meant
        // for another task allows nothing, whatever it names.
        let refusal = match (&self.signed, action) {
            (Some(signed), Action::Write | Action::Delete | Action::Execute) => signed
                .grant
                .verify_for(
                    &signed.node.node_id,
                    signed.node.key(),
                    chrono::Utc::now(),
                    self.agent_id,
                    signed.task,
                )
                .err(),
            _ => None,
        };
        if refusal.is_none() && self.is_allowed(path, action) {
            return Ok(());
        }
        let reason = match &refusal {
            Some(refusal) => format!("signed grant refused: {refusal}"),
            None => "outside the agent's capability grants".to_owned(),
        };
        let path_str = path.to_string_lossy();
        let recorded = match action {
            Action::Read => DecisionAction::Read,
            Action::Write => DecisionAction::Write,
            Action::Delete => DecisionAction::Delete,
            Action::Execute => DecisionAction::Run,
        };
        self.record_denial(&path_str, recorded, &reason).await;
        let denied = Capability {
            resource: koteli_shared::capability::ResourcePattern("*".into()),
            actions: vec![action],
        };
        warn!(
            agent = %self.agent_id,
            path = %path_str,
            action = ?action,
            %reason,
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
        self.check_capability(path, Action::Read).await?;
        self.inner.read_file(path).await
    }

    async fn file_len(&self, path: &Path) -> Result<Option<u64>, RepoError> {
        self.check_capability(path, Action::Read).await?;
        self.inner.file_len(path).await
    }

    async fn write_file(&self, path: &Path, content: &[u8]) -> Result<(), RepoError> {
        self.check_capability(path, Action::Write).await?;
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
            self.check_capability(Path::new(&change.path), action)
                .await?;
        }
        let proposal_id = proposal.id;
        self.inner.propose_change(proposal).await?;
        self.authorized_proposals
            .lock()
            .map_err(poisoned("authorized proposal"))?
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
            .map_err(poisoned("authorized proposal"))?
            .contains(&proposal_id);
        if !authorized {
            let subject = format!("<proposal:{proposal_id}>");
            self.record_denial(
                &subject,
                DecisionAction::Commit,
                "the proposal did not pass this agent's capability checks",
            )
            .await;
            return Err(RepoError::WriteDenied {
                path: PathBuf::from(subject),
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
            .map_err(poisoned("authorized proposal"))?
            .remove(&proposal_id);
        Ok(commit_id)
    }

    async fn rollback(&self, snapshot: RepoSnapshot) -> Result<(), RepoError> {
        self.inner.rollback(snapshot).await
    }

    async fn exists(&self, path: &Path) -> Result<bool, RepoError> {
        self.check_capability(path, Action::Read).await?;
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

    fn signed_enforcer(
        inner: Arc<InMemoryRepository>,
        tamper: impl FnOnce(&mut koteli_core::authority::SignedGrant),
        task_for_check: Option<TaskId>,
    ) -> CapabilityEnforcer {
        use koteli_core::authority::{Authority, Grant, Role, SignedGrant};
        let agent = AgentId::new();
        let task = TaskId::new();
        let node = crate::node_identity::NodeIdentity::ephemeral(0).unwrap();
        let authority = Authority {
            agent,
            task,
            role: Role::Implementer,
            grants: vec![Grant::Write(ResourcePattern("src/**".into()))],
            expires_at: None,
        };
        let mut grant =
            SignedGrant::issue(&authority, &node.node_id, node.key(), chrono::Utc::now());
        tamper(&mut grant);
        CapabilityEnforcer::new(
            inner,
            agent,
            vec![Capability {
                resource: ResourcePattern("src/**".into()),
                actions: vec![Action::Read, Action::Write],
            }],
        )
        .with_signed_grant(grant, node, task_for_check.unwrap_or(task))
    }

    /// I-099 S3: a size is told only where the agent may read, and refused
    /// elsewhere as the read is.
    #[tokio::test]
    async fn a_size_needs_the_read_capability() {
        let inner = Arc::new(InMemoryRepository::new());
        inner
            .write_file(Path::new("src/lib.rs"), b"pub fn a() {}")
            .await
            .unwrap();
        inner
            .write_file(Path::new("secret/key.txt"), b"k")
            .await
            .unwrap();
        let enforcer = signed_enforcer(inner, |_| {}, None);

        assert_eq!(
            enforcer.file_len(Path::new("src/lib.rs")).await.unwrap(),
            Some(13)
        );
        let read = enforcer
            .read_file(Path::new("secret/key.txt"))
            .await
            .unwrap_err();
        let size = enforcer
            .file_len(Path::new("secret/key.txt"))
            .await
            .unwrap_err();
        assert_eq!(size.to_string(), read.to_string());
    }

    #[tokio::test]
    async fn a_write_needs_a_valid_signed_grant_for_its_task() {
        let path = PathBuf::from("src/lib.rs");
        let valid = signed_enforcer(Arc::new(InMemoryRepository::new()), |_| {}, None);
        assert!(valid.write_file(&path, b"ok").await.is_ok());

        let widened = signed_enforcer(
            Arc::new(InMemoryRepository::new()),
            |grant| grant.grants.push("write:**".into()),
            None,
        );
        assert!(matches!(
            widened.write_file(&path, b"x").await,
            Err(RepoError::WriteDenied { .. })
        ));

        let elsewhere = signed_enforcer(
            Arc::new(InMemoryRepository::new()),
            |_| {},
            Some(TaskId::new()),
        );
        assert!(
            elsewhere.write_file(&path, b"x").await.is_err(),
            "issued for another task"
        );
    }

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

    /// An enforcer that may write only `src/a.rs`, recording into a bus.
    fn recorded_enforcer(
        task: TaskId,
        agent: AgentId,
    ) -> (CapabilityEnforcer, Arc<koteli_core::event::EventBus>) {
        let bus = Arc::new(koteli_core::event::EventBus::new());
        let enforcer = CapabilityEnforcer::new(
            Arc::new(InMemoryRepository::new()),
            agent,
            vec![Capability {
                resource: ResourcePattern("src/a.rs".into()),
                actions: vec![Action::Read, Action::Write],
            }],
        )
        .with_recorder(DecisionRecorder::new(bus.clone()).for_task(task));
        (enforcer, bus)
    }

    async fn decisions(bus: &koteli_core::event::EventBus, task: TaskId) -> Vec<SecurityDecision> {
        bus.events_for_task(task)
            .await
            .into_iter()
            .filter_map(|record| match record.event {
                koteli_shared::event::Event::SecurityDecision(decision) => Some(decision),
                _ => None,
            })
            .collect()
    }

    #[tokio::test]
    async fn a_denied_write_is_recorded_with_task_agent_path_and_action() {
        let (task, agent) = (TaskId::new(), AgentId::new());
        let (enforcer, bus) = recorded_enforcer(task, agent);

        let refused = enforcer.write_file(Path::new("src/b.rs"), b"x").await;

        assert!(
            matches!(refused, Err(RepoError::WriteDenied { .. })),
            "still refused"
        );
        let recorded = decisions(&bus, task).await;
        assert_eq!(recorded.len(), 1, "{recorded:?}");
        let decision = &recorded[0];
        assert_eq!(decision.outcome, DecisionOutcome::Denied);
        assert_eq!(decision.point, DecisionPoint::Capability);
        assert_eq!(decision.by, DecidedBy::Policy);
        assert_eq!(decision.action, DecisionAction::Write);
        assert_eq!(decision.subject, "src/b.rs");
        assert_eq!(
            (decision.task_id, decision.agent),
            (Some(task), Some(agent))
        );
        assert!(!decision.reason.is_empty());
    }

    #[tokio::test]
    async fn a_denied_delete_and_an_unauthorized_commit_are_recorded() {
        let (task, agent) = (TaskId::new(), AgentId::new());
        let (enforcer, bus) = recorded_enforcer(task, agent);
        let proposal = ChangeProposal {
            id: ProposalId::new(),
            task_id: task,
            agent_id: agent,
            based_on_snapshot: SnapshotId::new(),
            changes: vec![FileChange {
                path: "src/a.rs".into(),
                old_hash: None,
                new_content: Vec::new(),
                change_type: ChangeType::Delete,
            }],
            reasoning: "test".into(),
        };

        assert!(enforcer.propose_change(proposal).await.is_err());
        assert!(enforcer.commit(ProposalId::new()).await.is_err());

        let actions: Vec<_> = decisions(&bus, task)
            .await
            .iter()
            .map(|decision| decision.action)
            .collect();
        assert_eq!(actions, [DecisionAction::Delete, DecisionAction::Commit]);
    }

    #[tokio::test]
    async fn an_allowed_write_records_nothing() {
        let task = TaskId::new();
        let (enforcer, bus) = recorded_enforcer(task, AgentId::new());

        enforcer
            .write_file(Path::new("src/a.rs"), b"x")
            .await
            .unwrap();

        assert!(decisions(&bus, task).await.is_empty());
    }
}
