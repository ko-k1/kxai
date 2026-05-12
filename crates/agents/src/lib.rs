use std::sync::Arc;

use async_trait::async_trait;
use kxai_core::agent::{AgentBehavior, AgentOutput};
use kxai_core::event::EventBus;
use kxai_core::message::Mailbox;
use kxai_infrastructure::llm::{Brain, Context};
use kxai_infrastructure::repository::Repository;
use kxai_shared::error::AgentError;
use kxai_shared::event::{ChangeType, Event, FileChange};
use kxai_shared::id::{AgentId, TaskId};
use tracing::{error, info};

pub struct MockWorkerAgent {
    task_id: TaskId,
    agent_id: AgentId,
    brain: Arc<dyn Brain>,
    repo: Arc<dyn Repository>,
}

impl MockWorkerAgent {
    pub fn new(
        task_id: TaskId,
        agent_id: AgentId,
        brain: Arc<dyn Brain>,
        repo: Arc<dyn Repository>,
    ) -> Self {
        Self { task_id, agent_id, brain, repo }
    }
}

#[async_trait]
impl AgentBehavior for MockWorkerAgent {
    async fn execute(&self, _mailbox: &mut Mailbox, bus: &EventBus) -> Result<AgentOutput, AgentError> {
        info!(agent = %self.agent_id, task = %self.task_id, "agent snapshotting repository");
        let snapshot = self.repo.snapshot(&[]).await
            .map_err(|e| AgentError::SpawnFailed(format!("snapshot failed: {e}")))?;
        if let Err(e) = bus.publish(
            Event::SnapshotCreated(snapshot.clone()),
            Some(self.agent_id),
            None, None,
        ).await {
            error!(agent = %self.agent_id, task = %self.task_id, "failed to publish snapshot created event: {e}");
        }

        info!(agent = %self.agent_id, task = %self.task_id, "agent thinking");
        let ctx = Context {
            prompt: format!("implement task {}", self.task_id),
            system_prompt: None,
            max_tokens: 1000,
        };
        let response = self.brain.think(ctx).await
            .map_err(|e| AgentError::SpawnFailed(format!("brain failed: {e}")))?;

        info!(agent = %self.agent_id, task = %self.task_id, tokens = response.token_usage, "agent producing changes");
        let generated_path = std::path::PathBuf::from("generated.rs");
        let change_type = match self.repo.exists(&generated_path).await {
            Ok(true) => ChangeType::Modify,
            Ok(false) => ChangeType::Create,
            Err(e) => {
                error!(agent = %self.agent_id, task = %self.task_id, "could not determine existing file state: {e}");
                ChangeType::Create
            }
        };

        let changes = vec![
            FileChange {
                path: "generated.rs".into(),
                old_hash: None,
                new_content: response.content.into_bytes(),
                change_type,
            },
        ];

        info!(agent = %self.agent_id, task = %self.task_id, "agent done");
        Ok(AgentOutput {
            task_id: self.task_id,
            agent_id: self.agent_id,
            changes,
            reasoning: String::new(),
            token_usage: response.token_usage,
        })
    }
}
