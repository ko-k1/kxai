use std::sync::Arc;

use async_trait::async_trait;
use koteli_core::chat::ChatBackend;
use koteli_protocol::{
    ChatAgentConfirmParams, ChatAgentConfirmResult, ChatAgentStartParams, ChatAgentUndoParams,
    ChatAgentUndoResult, ChatSessionDelta, ChatSessionStartResult, DaemonStatusResult,
    GraphNodeDetail, TaskSummary,
};
use koteli_shared::event::EventRecord;
use koteli_shared::id::{AgentId, TaskId};

use crate::error::{CliError, CliResult};

mod daemon;
mod local;

pub use daemon::{DaemonChatGateway, DaemonGateway};
pub use local::LocalGateway;

#[async_trait]
pub trait TaskGateway: Send {
    async fn list_tasks(&mut self) -> CliResult<Vec<TaskSummary>>;
    async fn get_task(&mut self, task_id: &TaskId) -> CliResult<TaskSummary>;
    async fn cancel_task(&mut self, task_id: &TaskId) -> CliResult<()>;
    /// Retry `task_id`; an interrupted one resumes unless `fresh`.
    async fn retry_task(&mut self, task_id: &TaskId, fresh: bool) -> CliResult<Retry>;
}

/// A retry's new task, and what it does with an interrupted attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Retry {
    pub new_task_id: TaskId,
    /// For the user: resuming, or why it starts over.
    pub resume: Option<String>,
}

#[async_trait]
pub trait AgentGateway: Send {
    async fn list_agents(&mut self) -> CliResult<Vec<String>>;
    async fn kill_agent(&mut self, agent_id: &AgentId) -> CliResult<()>;
    /// The agent's card and timeline as the daemon's graph holds them.
    async fn inspect_agent(&mut self, agent_id: &AgentId) -> CliResult<GraphNodeDetail>;
}

#[async_trait]
pub trait StatusGateway: Send {
    async fn status(&mut self) -> CliResult<DaemonStatusResult>;
}

#[async_trait]
pub trait ChatGateway: Send {
    async fn chat_backend(&self) -> CliResult<Arc<dyn ChatBackend>>;
}

/// Drives a conversational agent turn that runs behind the daemon boundary.
///
/// WHY: the tool loop, its file writes, and its shell commands all execute on
/// the far side of this trait. The CLI only starts a turn, renders what comes
/// back, and answers confirmations by id — so closing the CLI mid-turn cannot
/// abandon a half-applied workspace change.
///
/// Methods take `&self` because a caller must answer a confirmation while it is
/// still attached to the same turn's stream.
#[async_trait]
pub trait ChatAgentGateway: Send + Sync {
    async fn start_agent_turn(
        &self,
        params: ChatAgentStartParams,
    ) -> CliResult<ChatSessionStartResult>;

    /// Stream deltas from `cursor` until the turn reaches a terminal state.
    async fn attach_session(
        &self,
        session_id: &str,
        cursor: u64,
        deltas: tokio::sync::mpsc::Sender<ChatSessionDelta>,
    ) -> CliResult<()>;

    async fn confirm_agent_tool(
        &self,
        params: ChatAgentConfirmParams,
    ) -> CliResult<ChatAgentConfirmResult>;

    /// Cancel the running turn of `conversation_id`; a conversation with no
    /// running turn is left alone.
    async fn cancel_turn(&self, conversation_id: &str) -> CliResult<()>;

    /// Take back the file changes of the conversation's turn `session_id`,
    /// its newest that left any; refused while a turn runs, or when a file
    /// changed since.
    async fn undo_agent_turn(&self, params: ChatAgentUndoParams) -> CliResult<ChatAgentUndoResult>;
}

/// Reads the tasks a turn delegated.
///
/// WHY `&self`, unlike [`TaskGateway`]: `ask` shares one gateway with the
/// turn it is streaming.
#[async_trait]
pub trait SessionTaskGateway: Send + Sync {
    async fn list_tasks(&self) -> CliResult<Vec<TaskSummary>>;
}

#[async_trait]
pub trait EventSubscription: Send {
    async fn recv(&mut self) -> CliResult<Option<EventRecord>>;

    /// Reopen the stream after a lost connection, resuming at the first
    /// event not yet delivered.
    ///
    /// Streams that cannot lose their connection, such as the in-process
    /// runtime's, keep this default.
    async fn reconnect(&mut self) -> CliResult<()> {
        Err(CliError::Unavailable(
            "this event stream cannot reconnect".into(),
        ))
    }
}

#[async_trait]
pub trait EventGateway: Send {
    async fn subscribe_task(&self, task_id: TaskId)
    -> CliResult<Box<dyn EventSubscription + Send>>;
}
