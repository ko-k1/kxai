use std::sync::Arc;
use std::time::Instant;

use async_trait::async_trait;
use kxai_core::agent::{AgentBehavior, AgentOutput};
use kxai_core::chat::Conversation;
use kxai_core::event::EventBus;
use kxai_core::message::Mailbox;
use kxai_core::tool_loop::{ToolLoopConfig, run_tool_loop};
use kxai_infrastructure::llm::SamplingBackend;
use kxai_infrastructure::repository::{Repository, WorkspaceRepository};
use kxai_infrastructure::repository_tools::worker_repository_tools;
use kxai_shared::error::AgentError;
use kxai_shared::event::Event;
use kxai_shared::id::AgentId;
use kxai_shared::protocol::LlmRequestContext;
use kxai_shared::task::Task;
use tracing::{error, info};

mod backend;
mod changes;
mod context;
mod events;
mod prompt;

use backend::SamplingWorkerBackend;
use changes::ChangeTracker;
use context::assemble_context;
use events::WorkerLoopObserver;
use prompt::build_system_prompt;

const MAX_TOOL_TURNS: u32 = 25;
const MAX_TOOL_TURN_CONTINUATIONS: u32 = 7;

pub struct WorkerAgent {
    task: Task,
    agent_id: AgentId,
    backend: Arc<dyn SamplingBackend>,
    repo: Arc<dyn Repository>,
    model_name: String,
    prompt: Option<String>,
    context_window: Option<u64>,
}

pub type MockWorkerAgent = WorkerAgent;

impl WorkerAgent {
    pub fn new(
        task: Task,
        agent_id: AgentId,
        backend: Arc<dyn SamplingBackend>,
        repo: Arc<dyn Repository>,
        model_name: String,
    ) -> Result<Self, anyhow::Error> {
        Self::new_with_prompt(task, agent_id, backend, repo, model_name, None)
    }

    pub fn new_with_prompt(
        task: Task,
        agent_id: AgentId,
        backend: Arc<dyn SamplingBackend>,
        repo: Arc<dyn Repository>,
        model_name: String,
        prompt: Option<String>,
    ) -> Result<Self, anyhow::Error> {
        let repo: Arc<dyn Repository> = Arc::new(WorkspaceRepository::new(repo));
        Self::new_with_prepared_repository(task, agent_id, backend, repo, model_name, prompt, None)
    }

    pub(crate) fn new_with_prepared_repository(
        task: Task,
        agent_id: AgentId,
        backend: Arc<dyn SamplingBackend>,
        repo: Arc<dyn Repository>,
        model_name: String,
        prompt: Option<String>,
        context_window: Option<u64>,
    ) -> Result<Self, anyhow::Error> {
        if model_name.trim().is_empty() {
            return Err(anyhow::anyhow!("model_name cannot be empty"));
        }
        Ok(Self {
            task,
            agent_id,
            backend,
            repo,
            model_name,
            prompt,
            context_window,
        })
    }
}

#[async_trait]
impl AgentBehavior for WorkerAgent {
    async fn execute(
        &self,
        mailbox: &mut Mailbox,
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

        let messages = assemble_context(&self.task, self.repo.as_ref()).await;
        let started = Instant::now();
        let system_prompt = self
            .prompt
            .clone()
            .unwrap_or_else(|| build_system_prompt(&target_paths));
        let mut conversation = Conversation {
            system_prompt: Some(system_prompt),
            messages,
            request_context: LlmRequestContext {
                purpose: "worker".into(),
                context_window: self.context_window,
                ..LlmRequestContext::default()
            },
        };

        let tools = worker_repository_tools(self.repo.clone(), writable_paths);
        let chat_backend =
            SamplingWorkerBackend::new(self.backend.clone(), self.task.budget.max_tokens);
        let tracker = ChangeTracker::new(self.repo.clone());
        let mailbox_rx = mailbox.receiver();
        let mut observer = WorkerLoopObserver::new(
            self.agent_id,
            self.task.id,
            bus.clone(),
            tracker,
            mailbox_rx,
        );

        info!(agent = %self.agent_id, task = %self.task.id, "agent thinking");
        let outcome = run_tool_loop(
            &chat_backend,
            &tools,
            &mut conversation,
            ToolLoopConfig::new(MAX_TOOL_TURNS).with_max_continuations(MAX_TOOL_TURN_CONTINUATIONS),
            &mut observer,
        )
        .await
        .map_err(|e| AgentError::SpawnFailed(format!("backend think error: {e}")))?;

        if outcome.hit_turn_limit {
            return Err(AgentError::SpawnFailed(format!(
                "tool loop exhausted maximum turn guard after {} model turns",
                outcome.turns
            )));
        }

        let latency_ms = started.elapsed().as_millis() as u64;
        let changes = observer.into_change_tracker().file_changes().await;

        let _ = bus
            .publish(
                Event::AIThinkCompleted {
                    agent_id: self.agent_id,
                    task_id: self.task.id,
                    token_usage: outcome.token_usage,
                    latency_ms,
                    model: self.model_name.clone(),
                },
                Some(self.agent_id),
                None,
                None,
            )
            .await;

        info!(
            agent = %self.agent_id,
            task = %self.task.id,
            tokens = outcome.token_usage,
            changes = changes.len(),
            "agent done"
        );
        Ok(AgentOutput {
            task_id: self.task.id,
            agent_id: self.agent_id,
            changes,
            reasoning: outcome.final_content,
            token_usage: outcome.token_usage,
            latency_ms,
            model: self.model_name.clone(),
            snapshot_id: snapshot.id,
        })
    }
}

#[cfg(test)]
mod tests;
