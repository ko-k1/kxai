use std::sync::Arc;

use async_trait::async_trait;
use koteli_application::daemon::{
    ChatSessionError, DaemonApplication, DaemonApplicationError, DaemonRuntime,
};
use koteli_core::chat::ChatBackend;
use koteli_protocol::{DaemonStatusResult, TaskSummary};
use koteli_shared::id::TaskId;

use crate::error::{CliError, CliResult};

use super::{ChatAgentGateway, ChatGateway, StatusGateway, TaskGateway};

/// In-process implementation backed by the same application services as
/// `kotelid`; it owns runtime shutdown as part of the adapter lifecycle.
pub struct LocalGateway {
    runtime: Option<DaemonRuntime>,
    application: Arc<DaemonApplication>,
}

impl LocalGateway {
    pub fn new(runtime: DaemonRuntime) -> Self {
        let application = runtime.application();
        Self {
            runtime: Some(runtime),
            application,
        }
    }

    pub async fn shutdown(mut self) -> CliResult<()> {
        self.runtime
            .take()
            .expect("local gateway runtime missing")
            .shutdown()
            .await
            .map_err(CliError::internal)
    }
}

#[async_trait]
impl TaskGateway for LocalGateway {
    async fn list_tasks(&mut self) -> CliResult<Vec<TaskSummary>> {
        self.application
            .tasks()
            .list_tasks()
            .await
            .map_err(map_application_error)
    }

    async fn get_task(&mut self, task_id: &TaskId) -> CliResult<TaskSummary> {
        self.application
            .tasks()
            .get_task(*task_id)
            .await
            .map_err(map_application_error)
    }

    async fn cancel_task(&mut self, task_id: &TaskId) -> CliResult<()> {
        self.application
            .tasks()
            .cancel_task(*task_id)
            .await
            .map_err(map_application_error)
    }

    async fn retry_task(&mut self, task_id: &TaskId, fresh: bool) -> CliResult<super::Retry> {
        self.application
            .tasks()
            .retry_task_with(*task_id, fresh)
            .await
            .map(|retried| super::Retry {
                new_task_id: retried.task_id,
                resume: retried.resume,
            })
            .map_err(map_application_error)
    }

    async fn approve_task(&mut self, task_id: &TaskId, deny: bool) -> CliResult<bool> {
        self.application
            .chat()
            .answer_task_approval(*task_id, deny)
            .map_err(map_application_error)
    }
}

#[async_trait]
impl StatusGateway for LocalGateway {
    async fn status(&mut self) -> CliResult<DaemonStatusResult> {
        self.application
            .status()
            .await
            .map_err(map_application_error)
    }
}

#[async_trait]
impl ChatGateway for LocalGateway {
    async fn chat_backend(&self) -> CliResult<Arc<dyn ChatBackend>> {
        self.application
            .chat()
            .backend(None)
            .await
            .map_err(|error| CliError::internal(anyhow::anyhow!(error)))
    }
}

#[async_trait]
impl ChatAgentGateway for LocalGateway {
    async fn start_agent_turn(
        &self,
        params: koteli_protocol::ChatAgentStartParams,
    ) -> CliResult<koteli_protocol::ChatSessionStartResult> {
        self.application
            .chat()
            .start_agent_turn(params)
            .await
            .map_err(map_chat_session_error)
    }

    async fn attach_session(
        &self,
        session_id: &str,
        cursor: u64,
        deltas: tokio::sync::mpsc::Sender<koteli_protocol::ChatSessionDelta>,
    ) -> CliResult<()> {
        self.application
            .chat()
            .attach_session(session_id, cursor, deltas)
            .await
            .map(|_| ())
            .map_err(map_chat_session_error)
    }

    async fn confirm_agent_tool(
        &self,
        params: koteli_protocol::ChatAgentConfirmParams,
    ) -> CliResult<koteli_protocol::ChatAgentConfirmResult> {
        Ok(self.application.chat().confirm_agent_tool(params).await)
    }

    async fn cancel_turn(&self, conversation_id: &str) -> CliResult<()> {
        self.application
            .chat()
            .cancel_session(conversation_id)
            .await
            .map(|_| ())
            .map_err(map_chat_session_error)
    }

    async fn undo_agent_turn(
        &self,
        params: koteli_protocol::ChatAgentUndoParams,
    ) -> CliResult<koteli_protocol::ChatAgentUndoResult> {
        self.application
            .chat()
            .undo_agent_turn(params)
            .await
            .map_err(|error| CliError::OperationFailed(error.to_string()))
    }
}

/// A turn's own failure is reported through its event stream, so the errors
/// mapped here are about reaching the turn at all.
fn map_chat_session_error(error: ChatSessionError) -> CliError {
    match error {
        ChatSessionError::NotFound => CliError::Unavailable(error.to_string()),
        ChatSessionError::ReplayGap { .. } | ChatSessionError::CursorAhead { .. } => {
            CliError::internal(anyhow::anyhow!(error.to_string()))
        }
        ChatSessionError::Detached
        | ChatSessionError::TurnInProgress
        | ChatSessionError::TaskNotWorking(_) => CliError::Unavailable(error.to_string()),
        ChatSessionError::Provider(failure) => CliError::OperationFailed(failure.to_string()),
        // WHY operation failed: the local runtime's store refused the turn
        // (a damaged or newer record); retrying the same call cannot help.
        ChatSessionError::Conversation(_) => CliError::OperationFailed(error.to_string()),
    }
}

fn map_application_error(error: DaemonApplicationError) -> CliError {
    match error {
        DaemonApplicationError::InvalidInput(message)
        | DaemonApplicationError::NotFound(message) => CliError::InvalidInput(message),
        DaemonApplicationError::Internal(message) => CliError::internal(anyhow::anyhow!(message)),
        DaemonApplicationError::PermissionDenied(message) => CliError::OperationFailed(message),
    }
}
