use std::sync::Arc;

use async_trait::async_trait;
use koteli_application::daemon::{
    ChatSessionError, DaemonApplication, DaemonApplicationError, DaemonRuntime,
};
use koteli_core::chat::ChatBackend;
use koteli_protocol::DaemonStatusResult;

use crate::error::{CliError, CliResult};

use super::{ChatAgentGateway, ChatGateway, StatusGateway, TaughtMemoryGateway};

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
impl StatusGateway for LocalGateway {
    async fn status(&mut self) -> CliResult<DaemonStatusResult> {
        self.application
            .status()
            .await
            .map_err(map_application_error)
    }
}

#[async_trait]
impl super::ExtensionGateway for LocalGateway {
    async fn extensions(&self) -> CliResult<koteli_protocol::ExtensionListResult> {
        self.application
            .list_extensions()
            .await
            .map_err(map_application_error)
    }
}

#[async_trait]
impl super::McpGateway for LocalGateway {
    async fn mcp(&self) -> CliResult<koteli_protocol::McpListResult> {
        self.application
            .list_mcp()
            .await
            .map_err(map_application_error)
    }

    async fn approve_mcp(&self, name: &str) -> CliResult<koteli_protocol::McpApprovalResult> {
        self.application
            .approve_mcp(name)
            .await
            .map_err(map_application_error)
    }

    async fn revoke_mcp(&self, name: &str) -> CliResult<koteli_protocol::McpApprovalResult> {
        self.application
            .revoke_mcp(name)
            .await
            .map_err(map_application_error)
    }
}

#[async_trait]
impl super::SkillsGateway for LocalGateway {
    async fn skills(&self) -> CliResult<koteli_protocol::SkillsListResult> {
        self.application
            .list_skills()
            .await
            .map_err(map_application_error)
    }
}

#[async_trait]
impl TaughtMemoryGateway for LocalGateway {
    async fn taught(&self) -> CliResult<Vec<koteli_protocol::TaughtItemSummary>> {
        Ok(self
            .application
            .list_memory(None)
            .await
            .map_err(map_application_error)?
            .taught)
    }

    async fn remove_taught(
        &self,
        number: u32,
        text: &str,
    ) -> CliResult<koteli_protocol::MemoryRemoveResult> {
        self.application
            .remove_memory(koteli_protocol::MemoryRemoveParams {
                number,
                text: text.to_owned(),
            })
            .await
            .map_err(map_application_error)
    }
}

#[async_trait]
impl super::SideQuestionGateway for LocalGateway {
    /// WHY the in-process service: this chat's turns are stored in its own
    /// runtime, so the same use case answers from them.
    async fn side_question(
        &self,
        conversation_id: &str,
        question: &str,
        history: Vec<koteli_protocol::SideQuestionExchange>,
        deltas: tokio::sync::mpsc::Sender<koteli_protocol::ChatStreamDelta>,
    ) -> CliResult<koteli_protocol::SessionSideQuestionResult> {
        let params = koteli_protocol::SessionSideQuestionParams {
            session_id: conversation_id.to_owned(),
            question: question.to_owned(),
            history,
        };
        let (output, mut received) = tokio::sync::mpsc::channel(64);
        let forward = async move {
            while let Some(delta) = received.recv().await {
                let delta: koteli_protocol::ChatCompletionDelta = delta;
                let sent = deltas
                    .send(koteli_protocol::ChatStreamDelta {
                        reasoning: delta.reasoning,
                        content: delta.content,
                        retry: delta.retry,
                    })
                    .await;
                if sent.is_err() {
                    break;
                }
            }
        };
        let chat = self.application.chat();
        let (answered, ()) = tokio::join!(chat.side_question(0, params, output), forward);
        answered.map_err(map_chat_session_error)
    }
}

#[async_trait]
impl ChatGateway for LocalGateway {
    async fn chat_backend(&self) -> CliResult<Arc<dyn ChatBackend>> {
        self.application
            .chat()
            .backend(None)
            .await
            // WHY the setup refusal first: with no model set up (I-088 S2)
            // `chat` exits 3 with the setup line, as `ask` does, not 1 with
            // the provider error's raw form.
            .map_err(|failure| {
                super::setup_refusal(&failure.error)
                    .unwrap_or_else(|| CliError::internal(anyhow::anyhow!(failure)))
            })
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

    /// WHY `events` unused: the in-process turn's stream has no other
    /// client, so it sends none of the shared events.
    async fn attach(
        &self,
        session_id: &str,
        cursor: u64,
        _events: &[&str],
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
        ChatSessionError::NoSuchSkill(_) | ChatSessionError::InvalidRequest(_) => {
            CliError::InvalidInput(error.to_string())
        }
        ChatSessionError::ReplayGap { .. } | ChatSessionError::CursorAhead { .. } => {
            CliError::internal(anyhow::anyhow!(error.to_string()))
        }
        ChatSessionError::Detached
        | ChatSessionError::TurnInProgress
        | ChatSessionError::NoRunningTurn
        | ChatSessionError::TaskNotWorking(_) => CliError::Unavailable(error.to_string()),
        ChatSessionError::Provider(failure) => super::setup_refusal(&failure.error)
            .unwrap_or_else(|| CliError::OperationFailed(failure.to_string())),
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
