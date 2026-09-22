//! Immutable daemon application facade consumed by transport controllers.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use koteli_core::runtime::RuntimeHandle;
use koteli_protocol::DaemonStatusResult;

use crate::ApplicationBehaviorFactory;
use crate::workspace::WorkspaceService;

use super::tasks::map_runtime_error;
use super::{
    AgentService, AgentWorkspaceSettings, ChatService, CodingTaskPipeline, DaemonApplicationError,
    EventService, ProviderHealth, TaskService,
};

#[derive(Clone)]
pub struct DaemonStatusSettings {
    pub project_root: PathBuf,
    pub llm_provider: String,
    pub llm_model: Option<String>,
    pub context_window: Option<u64>,
    pub auto_compact: bool,
    pub auto_compact_threshold: u8,
}

pub struct DaemonApplication {
    runtime: RuntimeHandle,
    tasks: TaskService,
    agents: AgentService,
    chat: ChatService,
    events: EventService,
    workspaces: WorkspaceService,
    provider_health: Arc<ProviderHealth>,
    behaviors: Arc<ApplicationBehaviorFactory>,
    status: DaemonStatusSettings,
    started_at: Instant,
}

impl DaemonApplication {
    pub(crate) fn new(
        runtime: RuntimeHandle,
        events: EventService,
        provider_health: Arc<ProviderHealth>,
        behaviors: Arc<ApplicationBehaviorFactory>,
        workspaces: WorkspaceService,
        status: DaemonStatusSettings,
        agent_workspace: AgentWorkspaceSettings,
    ) -> Self {
        let coding_tasks = agent_workspace
            .task_repository_root
            .clone()
            .map(|root| CodingTaskPipeline::new(runtime.clone(), events.clone(), root));
        Self {
            tasks: TaskService::new(runtime.clone()),
            agents: AgentService::new(runtime.clone(), behaviors.clone()),
            chat: ChatService::new(behaviors.clone(), agent_workspace, coding_tasks),
            runtime,
            events,
            workspaces,
            provider_health,
            behaviors,
            status,
            started_at: Instant::now(),
        }
    }

    pub fn tasks(&self) -> &TaskService {
        &self.tasks
    }

    pub fn agents(&self) -> &AgentService {
        &self.agents
    }

    pub fn chat(&self) -> &ChatService {
        &self.chat
    }

    pub fn events(&self) -> &EventService {
        &self.events
    }

    pub fn workspaces(&self) -> &WorkspaceService {
        &self.workspaces
    }

    pub async fn status(&self) -> Result<DaemonStatusResult, DaemonApplicationError> {
        let runtime = self
            .runtime
            .snapshot()
            .await
            .map_err(|error| map_runtime_error("read daemon status", error))?;
        let total_tasks = runtime.tasks().len();
        let total_events = self.events.next_cursor().await;
        Ok(DaemonStatusResult {
            total_tasks,
            running_tasks: runtime.running_count(),
            queued_tasks: runtime.queued_count(),
            total_events: usize::try_from(total_events).unwrap_or(usize::MAX),
            uptime_secs: self.started_at.elapsed().as_secs(),
            subscriber_count: self.events.active_subscriber_count(),
            project_root: Some(self.status.project_root.to_string_lossy().to_string()),
            llm_provider: Some(self.status.llm_provider.clone()),
            llm_model: self.status.llm_model.clone(),
            provider_status: Some(self.provider_health.snapshot().await),
            provider_statuses: self.behaviors.profile_statuses().await,
            context_window: self.status.context_window,
            auto_compact: self.status.auto_compact,
            auto_compact_threshold: Some(self.status.auto_compact_threshold),
        })
    }

    pub async fn shutdown(&self) -> Result<(), DaemonApplicationError> {
        self.runtime
            .shutdown()
            .await
            .map_err(|error| map_runtime_error("shut down runtime", error))
    }
}
