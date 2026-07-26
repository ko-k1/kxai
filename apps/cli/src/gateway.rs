use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use globset::GlobSet;
use kxai_application::daemon::{
    DaemonApplication, DaemonApplicationError, DaemonRuntime, EventServiceError, EventStreamFilter,
};
use kxai_client::{ClientError, DaemonClient};
use kxai_core::chat::ChatBackend;
use kxai_core::tool::Tool;
use kxai_protocol::{
    DaemonStatusResult, ProtocolErrorCode, SubmitTaskParams, SubscribeFilter, TaskSummary,
};
use kxai_shared::event::EventRecord;
use kxai_shared::id::{AgentId, TaskId};

use crate::error::{CliError, CliResult};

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

/// Daemon-backed implementation used by non-self-contained commands.
pub struct DaemonGateway {
    client: DaemonClient,
}

impl DaemonGateway {
    pub async fn connect(start_dir: &Path) -> CliResult<Self> {
        let client = DaemonClient::connect(start_dir)
            .await
            .map_err(map_connection_error)?;
        Ok(Self { client })
    }

    pub async fn connect_current_dir() -> CliResult<Self> {
        let current_dir = std::env::current_dir().map_err(CliError::internal)?;
        Self::connect(&current_dir).await
    }
}

#[async_trait]
impl TaskGateway for DaemonGateway {
    async fn submit_task(&mut self, params: SubmitTaskParams) -> CliResult<SubmittedTask> {
        // Subscribe before submission so a fast task cannot complete between
        // the submit response and event-stream handshake.
        let events = self
            .client
            .subscribe_events(SubscribeFilter::all())
            .await
            .map_err(map_request_error)?;
        let result = self
            .client
            .submit_task(params)
            .await
            .map_err(map_request_error)?;
        let task_id = result.task_id.parse().map_err(|error| {
            CliError::internal(anyhow::anyhow!(
                "daemon returned invalid task id {}: {error}",
                result.task_id
            ))
        })?;
        Ok(SubmittedTask {
            task_id,
            events: Box::new(DaemonEventSubscription(events)),
        })
    }

    async fn list_tasks(&mut self) -> CliResult<Vec<TaskSummary>> {
        self.client.list_tasks().await.map_err(map_request_error)
    }

    async fn get_task(&mut self, task_id: &TaskId) -> CliResult<TaskSummary> {
        self.client
            .get_task(task_id)
            .await
            .map_err(map_request_error)
    }

    async fn cancel_task(&mut self, task_id: &TaskId) -> CliResult<()> {
        self.client
            .cancel_task(task_id)
            .await
            .map_err(map_request_error)
    }

    async fn retry_task(&mut self, task_id: &TaskId) -> CliResult<()> {
        self.client
            .retry_task(task_id)
            .await
            .map_err(map_request_error)
    }
}

#[async_trait]
impl AgentGateway for DaemonGateway {
    async fn list_agents(&mut self) -> CliResult<Vec<String>> {
        self.client.list_agents().await.map_err(map_request_error)
    }

    async fn kill_agent(&mut self, agent_id: &AgentId) -> CliResult<()> {
        self.client
            .kill_agent(agent_id)
            .await
            .map_err(map_request_error)
    }
}

#[async_trait]
impl StatusGateway for DaemonGateway {
    async fn status(&mut self) -> CliResult<DaemonStatusResult> {
        self.client.daemon_status().await.map_err(map_request_error)
    }
}

struct DaemonEventSubscription(kxai_client::EventStream);

#[async_trait]
impl EventSubscription for DaemonEventSubscription {
    async fn recv(&mut self) -> CliResult<Option<EventRecord>> {
        self.0
            .recv()
            .await
            .map(|frame| frame.map(|frame| frame.event))
            .map_err(map_request_error)
    }
}

#[async_trait]
impl EventGateway for DaemonGateway {
    async fn subscribe_task(&self, task_id: &str) -> CliResult<Box<dyn EventSubscription + Send>> {
        let stream = self
            .client
            .subscribe_events(SubscribeFilter::task_str(task_id))
            .await
            .map_err(map_request_error)?;
        Ok(Box::new(DaemonEventSubscription(stream)))
    }
}

/// In-process implementation backed by the same application services as
/// `kxaid`; it owns runtime shutdown as part of the adapter lifecycle.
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

struct LocalEventSubscription(kxai_application::daemon::EventStream);

#[async_trait]
impl EventSubscription for LocalEventSubscription {
    async fn recv(&mut self) -> CliResult<Option<EventRecord>> {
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

    fn chat_tools(&self, root_dir: &str, ignore_set: Option<GlobSet>) -> Vec<Arc<dyn Tool>> {
        self.runtime
            .as_ref()
            .expect("local gateway runtime missing")
            .local_chat_tools(root_dir, ignore_set)
    }
}

fn map_connection_error(error: ClientError) -> CliError {
    CliError::Unavailable(format!(
        "daemon unavailable: {error}. Start one with `kxaid` and retry"
    ))
}

fn map_request_error(error: ClientError) -> CliError {
    match error {
        ClientError::DaemonNotFound(_)
        | ClientError::ConnectionRefused(_)
        | ClientError::ConnectionClosed => map_connection_error(error),
        ClientError::EventGap(gap) => CliError::Unavailable(format!(
            "daemon event history has a gap and requires resynchronization: {gap:?}"
        )),
        ClientError::Daemon {
            code: Some(ProtocolErrorCode::InvalidRequest | ProtocolErrorCode::NotFound),
            message,
        } => CliError::InvalidInput(message),
        ClientError::Daemon {
            code: Some(ProtocolErrorCode::MethodNotFound),
            message,
        } => CliError::Unsupported(message),
        ClientError::Daemon {
            code:
                Some(
                    ProtocolErrorCode::Conflict
                    | ProtocolErrorCode::PermissionDenied
                    | ProtocolErrorCode::Provider,
                ),
            message,
        } => CliError::OperationFailed(message),
        error => CliError::internal(anyhow::anyhow!("daemon request failed: {error}")),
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
    use kxai_protocol::{EventGap, EventGapReason};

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
    fn daemon_availability_and_protocol_failures_have_distinct_categories() {
        assert!(matches!(
            map_request_error(ClientError::ConnectionClosed),
            CliError::Unavailable(_)
        ));
        assert!(matches!(
            map_request_error(ClientError::EventGap(Box::new(gap()))),
            CliError::Unavailable(_)
        ));
        assert!(matches!(
            map_request_error(ClientError::Daemon {
                code: None,
                message: "rejected".into(),
            }),
            CliError::Internal(_)
        ));
        assert!(matches!(
            map_request_error(ClientError::Daemon {
                code: Some(ProtocolErrorCode::InvalidRequest),
                message: "bad params".into(),
            }),
            CliError::InvalidInput(_)
        ));
        assert!(matches!(
            map_request_error(ClientError::Daemon {
                code: Some(ProtocolErrorCode::MethodNotFound),
                message: "missing RPC".into(),
            }),
            CliError::Unsupported(_)
        ));
        assert!(matches!(
            map_request_error(ClientError::Daemon {
                code: Some(ProtocolErrorCode::Conflict),
                message: "conflict".into(),
            }),
            CliError::OperationFailed(_)
        ));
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
