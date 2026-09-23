use std::path::Path;

use async_trait::async_trait;
use koteli_client::{ClientError, DaemonClient};
use koteli_protocol::{
    DaemonStatusResult, ProtocolErrorCode, SubmitTaskParams, SubscribeFilter, TaskSummary,
};
use koteli_shared::id::{AgentId, TaskId};

use crate::error::{CliError, CliResult};

use super::{
    AgentGateway, EventGateway, EventSubscription, StatusGateway, SubmittedTask, TaskGateway,
};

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

    /// The endpoint this gateway reached.
    pub fn endpoint(&self) -> &koteli_protocol::DaemonEndpoint {
        self.client.endpoint()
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

struct DaemonEventSubscription(koteli_client::EventStream);

#[async_trait]
impl EventSubscription for DaemonEventSubscription {
    async fn recv(&mut self) -> CliResult<Option<koteli_shared::event::EventRecord>> {
        self.0
            .recv()
            .await
            .map(|frame| frame.map(|frame| frame.event))
            .map_err(map_request_error)
    }

    async fn reconnect(&mut self) -> CliResult<()> {
        // WHY the stream's own reconnect: it resumes at the next undelivered
        // cursor, so no event is shown twice or skipped.
        self.0 = self.0.reconnect().await.map_err(map_request_error)?;
        Ok(())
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

fn map_connection_error(error: ClientError) -> CliError {
    CliError::Unavailable(format!(
        "daemon unavailable: {error}. Start one with `kotelid` and retry"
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
}
