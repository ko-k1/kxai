use std::sync::Arc;

use async_trait::async_trait;
use kxai_core::validation::ValidationPipeline;
use kxai_core::workflow::{WorkflowDriver, WorkflowResult};
use kxai_shared::error::SystemError;
use kxai_shared::event::{ChangeProposal, FileChange};
use kxai_shared::id::{AgentId, ProposalId, SnapshotId};
use kxai_shared::task::Task;

use crate::capability::CapabilityEnforcer;
use crate::repository::{Repository, enforce_task_scope};

pub struct MockWorkflowDriver {
    repo: Arc<dyn Repository>,
    validation: Arc<dyn ValidationPipeline>,
    capabilities: Vec<kxai_shared::capability::Capability>,
}

impl MockWorkflowDriver {
    pub fn new(repo: Arc<dyn Repository>, validation: Arc<dyn ValidationPipeline>) -> Self {
        Self {
            repo,
            validation,
            capabilities: vec![],
        }
    }

    pub fn with_capabilities(
        repo: Arc<dyn Repository>,
        validation: Arc<dyn ValidationPipeline>,
        capabilities: Vec<kxai_shared::capability::Capability>,
    ) -> Self {
        Self {
            repo,
            validation,
            capabilities,
        }
    }

    fn repo_for_agent(&self, agent_id: AgentId) -> Arc<dyn Repository> {
        if self.capabilities.is_empty() {
            self.repo.clone()
        } else {
            Arc::new(CapabilityEnforcer::new(
                self.repo.clone(),
                agent_id,
                self.capabilities.clone(),
            ))
        }
    }
}

#[async_trait]
impl WorkflowDriver for MockWorkflowDriver {
    async fn complete_task(
        &self,
        task: &Task,
        agent_id: AgentId,
        based_on_snapshot: SnapshotId,
        changes: Vec<FileChange>,
        reasoning: String,
    ) -> Result<WorkflowResult, SystemError> {
        enforce_task_scope(task, &changes, agent_id).map_err(SystemError::Repository)?;
        let results = self.validation.validate(&changes, task).await?;
        if !results.iter().all(|r| r.passed) {
            let is_fatal = results.iter().any(|r| !r.passed && r.is_hard);
            return Ok(WorkflowResult::ValidationFailed { results, is_fatal });
        }

        let proposal_id = ProposalId::new();
        let proposal = ChangeProposal {
            id: proposal_id,
            task_id: task.id,
            agent_id,
            based_on_snapshot,
            changes: changes.clone(),
            reasoning,
        };
        let repo = self.repo_for_agent(agent_id);
        repo.propose_change(proposal)
            .await
            .map_err(SystemError::Repository)?;

        let commit_id = repo
            .commit(proposal_id)
            .await
            .map_err(SystemError::Repository)?;

        Ok(WorkflowResult::Committed(commit_id))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use chrono::Utc;
    use kxai_core::validation::ValidationPipeline;
    use kxai_shared::event::{ChangeType, FileChange};
    use kxai_shared::id::{AgentId, SnapshotId, TaskId};
    use kxai_shared::task::{
        ContextKind, ContextRef, Scope, Task, TaskBudget, TaskKind, TaskState, ToolPermissions,
    };

    use crate::repository::MockRepository;
    use crate::validation::MockValidationPipeline;

    use super::{MockWorkflowDriver, WorkflowDriver, WorkflowResult};

    fn task() -> Task {
        Task {
            id: TaskId::new(),
            description: "workflow".into(),
            kind: TaskKind::Implement,
            state: TaskState::Running,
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

    #[tokio::test]
    async fn workflow_commits_scoped_changes() {
        let repo = Arc::new(MockRepository::new());
        let validation: Arc<dyn ValidationPipeline> = Arc::new(MockValidationPipeline);
        let driver = MockWorkflowDriver::new(repo, validation);
        let result = driver
            .complete_task(
                &task(),
                AgentId::new(),
                SnapshotId::new(),
                vec![FileChange {
                    path: "src/lib.rs".into(),
                    old_hash: None,
                    new_content: b"content".to_vec(),
                    change_type: ChangeType::Modify,
                }],
                "reason".into(),
            )
            .await
            .unwrap();
        assert!(matches!(result, WorkflowResult::Committed(_)));
    }
}
