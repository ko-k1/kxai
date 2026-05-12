use std::sync::Arc;

use async_trait::async_trait;
use kxai_core::validation::ValidationPipeline;
use kxai_core::workflow::WorkflowDriver;
use kxai_shared::error::SystemError;
use kxai_shared::event::{ChangeProposal, FileChange};
use kxai_shared::id::{AgentId, CommitId, ProposalId, TaskId};

use crate::repository::Repository;

pub struct MockWorkflowDriver {
    repo: Arc<dyn Repository>,
    validation: Arc<dyn ValidationPipeline>,
}

impl MockWorkflowDriver {
    pub fn new(repo: Arc<dyn Repository>, validation: Arc<dyn ValidationPipeline>) -> Self {
        Self { repo, validation }
    }
}

#[async_trait]
impl WorkflowDriver for MockWorkflowDriver {
    async fn complete_task(
        &self,
        task_id: TaskId,
        agent_id: AgentId,
        changes: Vec<FileChange>,
        reasoning: String,
    ) -> Result<CommitId, SystemError> {
        // MockWorkflowDriver currently lacks a real task store for the task metadata.
        // These values are placeholders for validation and commit semantics only.
        let task = kxai_shared::task::Task {
            id: task_id,
            kind: kxai_shared::task::TaskKind::Implement,
            state: kxai_shared::task::TaskState::Passed,
            priority: 0,
            dependencies: vec![],
            owner: Some(agent_id),
            context_refs: vec![],
            budget: kxai_shared::task::TaskBudget::default(),
            created_at: chrono::Utc::now(),
            deadline: None,
        };
        let results = self.validation.validate(&changes, &task).await?;
        if !results.iter().all(|r| r.passed) {
            let details = results
                .iter()
                .filter(|r| !r.passed)
                .filter_map(|r| r.message.clone())
                .collect::<Vec<_>>()
                .join(", ");
            return Err(SystemError::Internal(format!("validation failed: {details}")));
        }

        let proposal_id = ProposalId::new();
        let proposal = ChangeProposal {
            id: proposal_id,
            task_id,
            agent_id,
            based_on_snapshot: kxai_shared::id::SnapshotId::new(), // Placeholder: real workflow should provide prior snapshot id
            changes: changes.clone(),
            reasoning,
        };
        self.repo.propose_change(proposal).await.map_err(|e| SystemError::Repository(e))?;

        let commit_id = self.repo.commit(proposal_id).await.map_err(|e| SystemError::Repository(e))?;

        Ok(commit_id)
    }
}
