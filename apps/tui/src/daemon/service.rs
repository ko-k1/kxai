use std::fmt;
use std::sync::Arc;

use koteli_client::{ClientError, DaemonClient, EventStream};
use koteli_protocol::{
    DaemonStatusResult, EventFrame, EventGapReason, SubscribeFilter, TaskSummary,
};
use koteli_shared::id::{AgentId, TaskId};
use koteli_shared::message::AgentSteer;
use tokio::sync::{Mutex, mpsc};
use tokio::task::JoinHandle;

const COMMAND_CAPACITY: usize = 32;
const RESULT_CAPACITY: usize = 512;

#[derive(Debug)]
pub(super) enum DaemonCommand {
    Cancel(TaskId),
    Retry(TaskId),
    Refresh,
    Steer {
        agent_id: AgentId,
        steer: AgentSteer,
    },
}

impl DaemonCommand {
    fn name(&self) -> &'static str {
        match self {
            Self::Cancel(_) => "cancel task",
            Self::Retry(_) => "retry task",
            Self::Refresh => "refresh daemon",
            Self::Steer { .. } => "steer agent",
        }
    }
}

#[derive(Debug)]
pub(super) enum DaemonServiceEvent {
    DaemonEvent(EventFrame),
    /// An event from before this connection, replayed for the graph.
    History(EventFrame),
    TasksRefreshed(Vec<TaskSummary>),
    StatusRefreshed(DaemonStatusResult),
    CommandFailed {
        operation: &'static str,
        message: String,
    },
    Disconnected(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DaemonCommandError {
    kind: DaemonCommandErrorKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DaemonCommandErrorKind {
    Busy,
    Disconnected,
}

impl fmt::Display for DaemonCommandError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self.kind {
            DaemonCommandErrorKind::Busy => "daemon command queue is busy",
            DaemonCommandErrorKind::Disconnected => "daemon is disconnected",
        })
    }
}

impl std::error::Error for DaemonCommandError {}

pub(super) struct DaemonService {
    command_tx: Option<mpsc::Sender<DaemonCommand>>,
    result_rx: mpsc::Receiver<DaemonServiceEvent>,
    task: Option<JoinHandle<()>>,
}

impl DaemonService {
    /// Serve commands and relay `events`; frames before `live_from` are
    /// [`DaemonServiceEvent::History`].
    pub(super) fn spawn(
        client: Arc<Mutex<DaemonClient>>,
        events: EventStream,
        live_from: u64,
    ) -> Self {
        let (command_tx, command_rx) = mpsc::channel(COMMAND_CAPACITY);
        let (result_tx, result_rx) = mpsc::channel(RESULT_CAPACITY);
        let task = tokio::spawn(Self::run(client, events, live_from, command_rx, result_tx));
        Self {
            command_tx: Some(command_tx),
            result_rx,
            task: Some(task),
        }
    }

    pub(super) fn disconnected() -> Self {
        let (_result_tx, result_rx) = mpsc::channel(1);
        Self {
            command_tx: None,
            result_rx,
            task: None,
        }
    }

    /// A disconnected service that has already relayed `events`.
    #[cfg(test)]
    pub(super) fn with_events(events: Vec<DaemonServiceEvent>) -> Self {
        let (result_tx, result_rx) = mpsc::channel(events.len().max(1));
        for event in events {
            result_tx.try_send(event).unwrap();
        }
        Self {
            command_tx: None,
            result_rx,
            task: None,
        }
    }

    pub(super) fn try_send(&self, command: DaemonCommand) -> Result<(), DaemonCommandError> {
        let Some(command_tx) = &self.command_tx else {
            return Err(DaemonCommandError {
                kind: DaemonCommandErrorKind::Disconnected,
            });
        };
        command_tx.try_send(command).map_err(|error| {
            let kind = match error {
                mpsc::error::TrySendError::Full(_) => DaemonCommandErrorKind::Busy,
                mpsc::error::TrySendError::Closed(_) => DaemonCommandErrorKind::Disconnected,
            };
            DaemonCommandError { kind }
        })
    }

    pub(super) fn try_recv(&mut self) -> Result<DaemonServiceEvent, mpsc::error::TryRecvError> {
        self.result_rx.try_recv()
    }

    async fn run(
        client: Arc<Mutex<DaemonClient>>,
        mut events: EventStream,
        live_from: u64,
        mut command_rx: mpsc::Receiver<DaemonCommand>,
        result_tx: mpsc::Sender<DaemonServiceEvent>,
    ) {
        // Until the first frame, the replay may start before the oldest
        // event the daemon still keeps.
        let mut backfilling = true;
        loop {
            let event = tokio::select! {
                command = command_rx.recv() => {
                    let Some(command) = command else {
                        break;
                    };
                    if !Self::execute_command(&client, command, &result_tx).await {
                        break;
                    }
                    continue;
                }
                event = events.recv() => event,
            };
            let event = match event {
                Ok(Some(frame)) => {
                    backfilling = false;
                    if frame.cursor < live_from {
                        DaemonServiceEvent::History(frame)
                    } else {
                        DaemonServiceEvent::DaemonEvent(frame)
                    }
                }
                // WHY once: reconnecting would ask for the same lost history
                // again, forever; the oldest kept event is as far back as
                // the graph can go.
                Err(ClientError::EventGap(gap))
                    if backfilling && gap.reason == EventGapReason::HistoryUnavailable =>
                {
                    backfilling = false;
                    let resumed = client
                        .lock()
                        .await
                        .subscribe_events_from(
                            SubscribeFilter::all(),
                            Some(gap.oldest_available_cursor),
                        )
                        .await;
                    match resumed {
                        Ok(resumed) => {
                            events = resumed;
                            continue;
                        }
                        Err(error) => DaemonServiceEvent::Disconnected(error.to_string()),
                    }
                }
                Ok(None) => DaemonServiceEvent::Disconnected("daemon event stream closed".into()),
                Err(error) => DaemonServiceEvent::Disconnected(error.to_string()),
            };
            let disconnected = matches!(event, DaemonServiceEvent::Disconnected(_));
            if result_tx.send(event).await.is_err() || disconnected {
                break;
            }
        }
    }

    async fn execute_command(
        client: &Arc<Mutex<DaemonClient>>,
        command: DaemonCommand,
        result_tx: &mpsc::Sender<DaemonServiceEvent>,
    ) -> bool {
        let operation = command.name();
        let result = match command {
            DaemonCommand::Cancel(id) => client.lock().await.cancel_task(&id).await.map(|_| None),
            DaemonCommand::Retry(id) => client.lock().await.retry_task(&id).await.map(|_| None),
            DaemonCommand::Steer { agent_id, steer } => client
                .lock()
                .await
                .steer_agent(&agent_id, steer)
                .await
                .map(|_| None),
            DaemonCommand::Refresh => {
                let mut client = client.lock().await;
                match client.list_tasks().await {
                    Ok(tasks) => {
                        if result_tx
                            .send(DaemonServiceEvent::TasksRefreshed(tasks))
                            .await
                            .is_err()
                        {
                            return false;
                        }
                    }
                    Err(error) => {
                        return result_tx
                            .send(DaemonServiceEvent::CommandFailed {
                                operation,
                                message: error.to_string(),
                            })
                            .await
                            .is_ok();
                    }
                }
                client.daemon_status().await.map(Some)
            }
        };

        match result {
            Ok(Some(status)) => result_tx
                .send(DaemonServiceEvent::StatusRefreshed(status))
                .await
                .is_ok(),
            Ok(None) => true,
            Err(error) => result_tx
                .send(DaemonServiceEvent::CommandFailed {
                    operation,
                    message: error.to_string(),
                })
                .await
                .is_ok(),
        }
    }
}

impl Drop for DaemonService {
    fn drop(&mut self) {
        self.command_tx.take();
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

#[cfg(test)]
mod tests {
    use koteli_protocol::frame::{recv_frame, send_frame};
    use koteli_protocol::{
        DaemonEndpoint, EventGap, EventGapFrame, RequestEnvelope, ResponseEnvelope, RpcMethod,
        SubscribeParams,
    };
    use tokio::net::TcpListener;

    use super::*;

    /// A daemon that answers status and keeps events from cursor 5 on: a
    /// subscription from before that gets a history gap, one from 5 gets
    /// the frames at 5 and 6.
    async fn fake_event_daemon(listener: TcpListener) {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                while let Ok(Some(value)) = recv_frame(&mut stream).await {
                    let request: RequestEnvelope = serde_json::from_value(value).unwrap();
                    if request.method == RpcMethod::DaemonStatus.as_str() {
                        let status = serde_json::json!({
                            "running_tasks": 0,
                            "queued_tasks": 0,
                            "total_events": 7,
                            "uptime_secs": 0
                        });
                        send_frame(&mut stream, &ResponseEnvelope::ok(request.id, status))
                            .await
                            .unwrap();
                        continue;
                    }
                    assert_eq!(request.method, RpcMethod::Subscribe.as_str());
                    let params: SubscribeParams = serde_json::from_value(request.params).unwrap();
                    let cursor = params.cursor.unwrap();
                    let accepted =
                        serde_json::json!({"subscription_id": 1, "start_cursor": cursor});
                    send_frame(&mut stream, &ResponseEnvelope::ok(request.id, accepted))
                        .await
                        .unwrap();
                    if cursor < 5 {
                        let gap = EventGapFrame {
                            subscription_id: 1,
                            gap: EventGap {
                                reason: EventGapReason::HistoryUnavailable,
                                requested_cursor: cursor,
                                last_delivered_cursor: None,
                                oldest_available_cursor: 5,
                                next_cursor: 7,
                                resync_required: true,
                            },
                        };
                        send_frame(&mut stream, &gap).await.unwrap();
                        continue;
                    }
                    for cursor in [5, 6] {
                        let frame = EventFrame {
                            subscription_id: 1,
                            cursor,
                            event: koteli_shared::event::EventRecord {
                                id: koteli_shared::id::EventId::new(),
                                timestamp: "2026-10-27T00:00:00Z".parse().unwrap(),
                                agent_id: None,
                                event: koteli_shared::event::Event::Tick,
                                reasoning: None,
                                parent_id: None,
                            },
                        };
                        send_frame(&mut stream, &frame).await.unwrap();
                    }
                }
            });
        }
    }

    #[tokio::test]
    async fn the_replay_resumes_past_lost_history_and_splits_history_from_live() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = DaemonEndpoint::new("127.0.0.1", listener.local_addr().unwrap().port());
        tokio::spawn(fake_event_daemon(listener));
        let client = DaemonClient::connect_endpoint(endpoint).await.unwrap();
        let events = client
            .subscribe_events_from(SubscribeFilter::all(), Some(0))
            .await
            .unwrap();

        let mut service = DaemonService::spawn(Arc::new(Mutex::new(client)), events, 6);

        let Some(DaemonServiceEvent::History(old)) = service.result_rx.recv().await else {
            panic!("expected the oldest kept event as history");
        };
        assert_eq!(old.cursor, 5);
        let Some(DaemonServiceEvent::DaemonEvent(live)) = service.result_rx.recv().await else {
            panic!("expected the event at the live cursor as live");
        };
        assert_eq!(live.cursor, 6);
    }

    #[test]
    fn disconnected_service_rejects_commands() {
        let service = DaemonService::disconnected();

        let error = service.try_send(DaemonCommand::Refresh).unwrap_err();

        assert_eq!(error.kind, DaemonCommandErrorKind::Disconnected);
        assert_eq!(error.to_string(), "daemon is disconnected");
    }

    #[test]
    fn full_mailbox_reports_backpressure() {
        let (command_tx, _command_rx) = mpsc::channel(1);
        let (_result_tx, result_rx) = mpsc::channel(1);
        let service = DaemonService {
            command_tx: Some(command_tx),
            result_rx,
            task: None,
        };

        service.try_send(DaemonCommand::Refresh).unwrap();
        let error = service.try_send(DaemonCommand::Refresh).unwrap_err();

        assert_eq!(error.kind, DaemonCommandErrorKind::Busy);
        assert_eq!(error.to_string(), "daemon command queue is busy");
    }
}
