use std::sync::Arc;

use async_trait::async_trait;
use koteli_application::daemon::{
    ChatSessionError, DaemonApplication, DaemonApplicationError, DaemonRuntime, EventServiceError,
    EventStreamFilter,
};
use koteli_core::chat::ChatBackend;
use koteli_protocol::{DaemonStatusResult, SubmitTaskParams, TaskSummary};
use koteli_shared::id::TaskId;

use crate::error::{CliError, CliResult};

use super::{
    ChatAgentGateway, ChatGateway, EventSubscription, StatusGateway, SubmittedTask, TaskGateway,
};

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

struct LocalEventSubscription(koteli_application::daemon::EventStream);

#[async_trait]
impl EventSubscription for LocalEventSubscription {
    async fn recv(&mut self) -> CliResult<Option<koteli_shared::event::EventRecord>> {
        self.0
            .recv()
            .await
            .map(|event| event.map(|event| event.record))
            .map_err(map_event_error)
    }
}

#[async_trait]
impl TaskGateway for LocalGateway {
    async fn submit_task(&mut self, params: SubmitTaskParams) -> CliResult<SubmittedTask> {
        let events = self
            .application
            .events()
            .subscribe(EventStreamFilter::All, None)
            .await
            .map_err(map_event_error)?;
        let task_id = self
            .application
            .tasks()
            .submit_task(params)
            .await
            .map_err(map_application_error)?;
        Ok(SubmittedTask {
            task_id,
            events: Box::new(LocalEventSubscription(events)),
        })
    }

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

    async fn retry_task(&mut self, task_id: &TaskId) -> CliResult<()> {
        self.application
            .tasks()
            .retry_task(*task_id)
            .await
            .map(|_| ())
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
}

/// A turn's own failure is reported through its event stream, so the errors
/// mapped here are about reaching the turn at all.
fn map_chat_session_error(error: ChatSessionError) -> CliError {
    match error {
        ChatSessionError::NotFound => CliError::Unavailable(error.to_string()),
        ChatSessionError::ReplayGap { .. } | ChatSessionError::CursorAhead { .. } => {
            CliError::internal(anyhow::anyhow!(error.to_string()))
        }
        ChatSessionError::Detached | ChatSessionError::TurnInProgress => {
            CliError::Unavailable(error.to_string())
        }
        ChatSessionError::Provider(failure) => CliError::OperationFailed(failure.to_string()),
    }
}

fn map_application_error(error: DaemonApplicationError) -> CliError {
    match error {
        DaemonApplicationError::InvalidInput(message)
        | DaemonApplicationError::NotFound(message) => CliError::InvalidInput(message),
        DaemonApplicationError::Internal(message) => CliError::internal(anyhow::anyhow!(message)),
    }
}

fn map_event_error(error: EventServiceError) -> CliError {
    match error {
        EventServiceError::Gap(gap) => CliError::Unavailable(format!(
            "local event history has a gap and requires resynchronization: {gap:?}"
        )),
        EventServiceError::Internal(message) => {
            CliError::internal(anyhow::anyhow!("local event stream failed: {message}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use koteli_protocol::{EventGap, EventGapReason};

    use super::*;

    fn gap() -> EventGap {
        EventGap {
            reason: EventGapReason::HistoryUnavailable,
            requested_cursor: 1,
            last_delivered_cursor: Some(2),
            oldest_available_cursor: 4,
            next_cursor: 8,
            resync_required: true,
        }
    }

    #[test]
    fn local_event_gaps_require_resynchronization_without_claiming_an_internal_bug() {
        assert!(matches!(
            map_event_error(EventServiceError::Gap(gap())),
            CliError::Unavailable(_)
        ));
        assert!(matches!(
            map_event_error(EventServiceError::Internal("broken bus".into())),
            CliError::Internal(_)
        ));
    }
}
