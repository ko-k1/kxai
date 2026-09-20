use std::sync::Arc;

use async_trait::async_trait;
use globset::GlobSet;
use koteli_core::chat::ChatBackend;
use koteli_core::tool::Tool;
use koteli_protocol::{DaemonStatusResult, SubmitTaskParams, TaskSummary};
use koteli_shared::event::EventRecord;
use koteli_shared::id::{AgentId, TaskId};

use crate::error::CliResult;

mod daemon;
mod local;

pub use daemon::DaemonGateway;
pub use local::LocalGateway;

pub struct SubmittedTask {
    pub task_id: TaskId,
    pub events: Box<dyn EventSubscription + Send>,
}

#[async_trait]
pub trait TaskGateway: Send {
    async fn submit_task(&mut self, params: SubmitTaskParams) -> CliResult<SubmittedTask>;
    async fn list_tasks(&mut self) -> CliResult<Vec<TaskSummary>>;
    async fn get_task(&mut self, task_id: &TaskId) -> CliResult<TaskSummary>;
    async fn cancel_task(&mut self, task_id: &TaskId) -> CliResult<()>;
    async fn retry_task(&mut self, task_id: &TaskId) -> CliResult<()>;
}

#[async_trait]
pub trait AgentGateway: Send {
    async fn list_agents(&mut self) -> CliResult<Vec<String>>;
    async fn kill_agent(&mut self, agent_id: &AgentId) -> CliResult<()>;
}

#[async_trait]
pub trait StatusGateway: Send {
    async fn status(&mut self) -> CliResult<DaemonStatusResult>;
}

#[async_trait]
pub trait ChatGateway: Send {
    async fn chat_backend(&self) -> CliResult<Arc<dyn ChatBackend>>;
    fn chat_tools(&self, root_dir: &str, ignore_set: Option<GlobSet>) -> Vec<Arc<dyn Tool>>;
}

#[async_trait]
pub trait EventSubscription: Send {
    async fn recv(&mut self) -> CliResult<Option<EventRecord>>;
}

#[async_trait]
pub trait EventGateway: Send {
    async fn subscribe_task(&self, task_id: &str) -> CliResult<Box<dyn EventSubscription + Send>>;
}
