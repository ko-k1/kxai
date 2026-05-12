use async_trait::async_trait;
use kxai_shared::error::SystemError;
use kxai_shared::event::FileChange;
use kxai_shared::id::{AgentId, CommitId, TaskId};

#[async_trait]
pub trait WorkflowDriver: Send + Sync {
    async fn complete_task(
        &self,
        task_id: TaskId,
        agent_id: AgentId,
        changes: Vec<FileChange>,
        reasoning: String,
    ) -> Result<CommitId, SystemError>;
}
