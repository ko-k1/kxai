use std::sync::Arc;

use async_trait::async_trait;
use kxai_core::agent::{AgentBehavior, AgentOutput};
use kxai_core::event::EventBus;
use kxai_core::message::Mailbox;
use kxai_infrastructure::llm::{Brain, Context};
use kxai_infrastructure::repository::Repository;
use kxai_shared::error::AgentError;
use kxai_shared::event::{ChangeType, Event, FileChange};
use kxai_shared::id::AgentId;
use kxai_shared::task::Task;
use tracing::{error, info};

pub mod factory;

pub struct MockWorkerAgent {
    task: Task,
    agent_id: AgentId,
    brain: Arc<dyn Brain>,
    repo: Arc<dyn Repository>,
    model_name: String,
}

impl MockWorkerAgent {
    pub fn new(
        task: Task,
        agent_id: AgentId,
        brain: Arc<dyn Brain>,
        repo: Arc<dyn Repository>,
        model_name: String,
    ) -> Result<Self, anyhow::Error> {
        if model_name.trim().is_empty() {
            return Err(anyhow::anyhow!("model_name cannot be empty"));
        }
        Ok(Self {
            task,
            agent_id,
            brain,
            repo,
            model_name,
        })
    }
}

#[async_trait]
impl AgentBehavior for MockWorkerAgent {
    async fn execute(
        &self,
        _mailbox: &mut Mailbox,
        bus: &EventBus,
    ) -> Result<AgentOutput, AgentError> {
        let writable_paths = self.task.writable_paths();
        let target_paths = self.task.target_paths();
        if writable_paths.is_empty() {
            return Err(AgentError::SpawnFailed(
                "task has no writable file scope".into(),
            ));
        }

        info!(agent = %self.agent_id, task = %self.task.id, "agent snapshotting repository");
        let snapshot = self
            .repo
            .snapshot(&target_paths)
            .await
            .map_err(|e| AgentError::SpawnFailed(format!("snapshot failed: {e}")))?;
        if let Err(e) = bus
            .publish(
                Event::SnapshotCreated(snapshot.clone()),
                Some(self.agent_id),
                None,
                None,
            )
            .await
        {
            error!(agent = %self.agent_id, task = %self.task.id, "failed to publish snapshot created event: {e}");
        }

        if let Err(e) = bus
            .publish(
                Event::AIThinkStarted {
                    agent_id: self.agent_id,
                    task_id: self.task.id,
                    model: self.model_name.clone(),
                },
                Some(self.agent_id),
                None,
                None,
            )
            .await
        {
            error!(agent = %self.agent_id, task = %self.task.id, "failed to publish AIThinkStarted event: {e}");
        }

        let mut context_parts = vec![format!("task: {}", self.task.description)];
        for path in &target_paths {
            match self.repo.read_file(path).await {
                Ok(bytes) => {
                    let content = String::from_utf8_lossy(&bytes);
                    context_parts.push(format!("file: {}\n{}", path.display(), content));
                }
                Err(e) => {
                    tracing::warn!(task = %self.task.id, path = %path.display(), "failed to read file: {e}");
                }
            }
        }

        info!(agent = %self.agent_id, task = %self.task.id, "agent thinking");
        let started = std::time::Instant::now();
        let ctx = Context {
            prompt: context_parts.join("\n\n"),
            system_prompt: None,
            max_tokens: self.task.budget.max_tokens,
        };
        let response = self
            .brain
            .think(ctx)
            .await
            .map_err(|e| AgentError::SpawnFailed(format!("brain failed: {e}")))?;
        let latency_ms = started.elapsed().as_millis() as u64;

        let target_path = writable_paths[0].clone();
        info!(agent = %self.agent_id, task = %self.task.id, tokens = response.token_usage, "agent producing changes");
        let change_type = match self.repo.exists(&target_path).await {
            Ok(true) => ChangeType::Modify,
            Ok(false) => ChangeType::Create,
            Err(e) => {
                error!(agent = %self.agent_id, task = %self.task.id, "could not determine existing file state: {e}");
                ChangeType::Create
            }
        };

        let changes = vec![FileChange {
            path: target_path.to_string_lossy().to_string(),
            old_hash: None,
            new_content: response.content.into_bytes(),
            change_type,
        }];

        info!(agent = %self.agent_id, task = %self.task.id, "agent done");
        Ok(AgentOutput {
            task_id: self.task.id,
            agent_id: self.agent_id,
            changes,
            reasoning: format!("Applied mock change for task '{}'", self.task.description),
            token_usage: response.token_usage,
            latency_ms,
            model: self.model_name.clone(),
            snapshot_id: snapshot.id,
        })
    }
}
