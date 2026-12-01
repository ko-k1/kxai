use std::fmt;
use std::sync::Arc;

use koteli_client::{ClientError, DaemonClient, EventStream};
use koteli_protocol::{
    DaemonStatusResult, EventFrame, EventGapReason, GraphNodeDetail, SubscribeFilter, TaskSummary,
};
use koteli_shared::id::{AgentId, TaskId};
use koteli_shared::message::AgentSteer;
use tokio::sync::{Mutex, mpsc};
use tokio::task::JoinHandle;

const COMMAND_CAPACITY: usize = 32;
const RESULT_CAPACITY: usize = 512;
/// How long a task's history replay may pause before it counts as done:
/// kept events arrive at once, and a filtered stream then waits for live
/// ones.
const HISTORY_IDLE: std::time::Duration = std::time::Duration::from_millis(300);
/// The most events one task's history replay keeps.
const MAX_HISTORY_EVENTS: usize = 500;

#[derive(Debug)]
pub(super) enum DaemonCommand {
    Cancel(TaskId),
    Retry(TaskId),
    Refresh,
    Steer {
        agent_id: AgentId,
        steer: AgentSteer,
    },
    /// Everything an agent did, from the daemon's graph.
    LoadNode(AgentId),
    /// The events the daemon keeps for one task, for its detail view.
    LoadTaskEvents(TaskId),
    /// Type one line into a running interactive `bash` call's terminal.
    ChatInput {
        conversation_id: String,
        call_id: String,
        input: String,
    },
}

impl DaemonCommand {
    fn name(&self) -> &'static str {
        match self {
            Self::Cancel(_) => "cancel task",
            Self::Retry(_) => "retry task",
            Self::Refresh => "refresh daemon",
            Self::Steer { .. } => "steer agent",
            Self::LoadNode(_) => "load agent history",
            Self::LoadTaskEvents(_) => "load task events",
            Self::ChatInput { .. } => "bash input",
        }
    }
}

#[derive(Debug)]
pub(super) enum DaemonServiceEvent {
    DaemonEvent(EventFrame),
    /// An event from before this connection, replayed for the graph.
    History(EventFrame),
    TasksRefreshed(Vec<TaskSummary>),
    /// An agent's detail that reflects every event relayed before it.
    NodeLoaded(Box<GraphNodeDetail>),
    /// A task's kept events before the first cursor not yet relayed, as
    /// `(cursor, text)`.
    TaskEventsLoaded {
        task_id: TaskId,
        events: Vec<(u64, String)>,
    },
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
        // The first cursor not relayed yet: the graph holds every event
        // before it once it has read what this task sent.
        let mut relayed_to = live_from;
        loop {
            let event = tokio::select! {
                command = command_rx.recv() => {
                    let Some(command) = command else {
                        break;
                    };
                    if !Self::execute_command(&client, command, relayed_to, &result_tx).await {
                        break;
                    }
                    continue;
                }
                event = events.recv() => event,
            };
            let event = match event {
                Ok(Some(frame)) => {
                    backfilling = false;
                    relayed_to = relayed_to.max(frame.cursor.saturating_add(1));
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
        relayed_to: u64,
        result_tx: &mpsc::Sender<DaemonServiceEvent>,
    ) -> bool {
        let operation = command.name();
        let result = match command {
            // WHY this task asks: it relays events in cursor order, so a
            // detail that reflects every event it relayed slots in right
            // after them, and the graph skips the rest for that agent.
            DaemonCommand::LoadNode(agent_id) => {
                let loaded = client
                    .lock()
                    .await
                    .graph_node(&agent_id, Some(relayed_to))
                    .await;
                let event = match loaded {
                    Ok(detail) if detail.next_cursor >= relayed_to => {
                        DaemonServiceEvent::NodeLoaded(Box::new(detail))
                    }
                    Ok(_) => DaemonServiceEvent::CommandFailed {
                        operation,
                        message: "the daemon's graph is behind; open the pane again".into(),
                    },
                    Err(error) => DaemonServiceEvent::CommandFailed {
                        operation,
                        message: error.to_string(),
                    },
                };
                return result_tx.send(event).await.is_ok();
            }
            // WHY bounded by `relayed_to`: later events reach the detail
            // through the live stream, so each event is shown once.
            DaemonCommand::LoadTaskEvents(task_id) => {
                let event = match Self::task_history(client, task_id, relayed_to).await {
                    Ok(events) => DaemonServiceEvent::TaskEventsLoaded { task_id, events },
                    Err(error) => DaemonServiceEvent::CommandFailed {
                        operation,
                        message: error.to_string(),
                    },
                };
                return result_tx.send(event).await.is_ok();
            }
            DaemonCommand::Cancel(id) => client.lock().await.cancel_task(&id).await.map(|_| None),
            DaemonCommand::Retry(id) => client.lock().await.retry_task(&id).await.map(|_| None),
            DaemonCommand::Steer { agent_id, steer } => client
                .lock()
                .await
                .steer_agent(&agent_id, steer)
                .await
                .map(|_| None),
            DaemonCommand::ChatInput {
                conversation_id,
                call_id,
                input,
            } => match client
                .lock()
                .await
                .chat_agent_input(&conversation_id, &call_id, &input)
                .await
            {
                Ok(_result) => Ok(None),
                Err(error) => Err(error),
            },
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

impl DaemonService {
    /// Replay `task_id`'s kept events from the oldest, stopping at
    /// `relayed_to`, after [`HISTORY_IDLE`] without a frame, or at
    /// [`MAX_HISTORY_EVENTS`]. The stream's connection closes on return.
    async fn task_history(
        client: &Arc<Mutex<DaemonClient>>,
        task_id: TaskId,
        relayed_to: u64,
    ) -> Result<Vec<(u64, String)>, ClientError> {
        let filter = SubscribeFilter::task(task_id);
        let mut stream = client
            .lock()
            .await
            .subscribe_events_from(filter.clone(), Some(0))
            .await?;
        let mut resumed = false;
        let mut events = Vec::new();
        while events.len() < MAX_HISTORY_EVENTS {
            let Ok(next) = tokio::time::timeout(HISTORY_IDLE, stream.recv()).await else {
                break;
            };
            match next {
                Ok(Some(frame)) if frame.cursor >= relayed_to => break,
                Ok(Some(frame)) => {
                    if let Some(text) = super::events::event_text(&frame) {
                        events.push((frame.cursor, text));
                    }
                }
                Ok(None) => break,
                // WHY once: the oldest kept event is as far back as there is.
                Err(ClientError::EventGap(gap))
                    if !resumed && gap.reason == EventGapReason::HistoryUnavailable =>
                {
                    resumed = true;
                    stream = client
                        .lock()
                        .await
                        .subscribe_events_from(filter.clone(), Some(gap.oldest_available_cursor))
                        .await?;
                }
                Err(error) => return Err(error),
            }
        }
        Ok(events)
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

    /// A daemon whose event stream stays quiet and whose graph answers a
    /// node request at `detail_cursor`, recording each `min_cursor` asked.
    async fn fake_graph_daemon(
        listener: TcpListener,
        detail_cursor: u64,
        asked: Arc<std::sync::Mutex<Vec<Option<u64>>>>,
    ) {
        while let Ok((mut stream, _)) = listener.accept().await {
            let asked = asked.clone();
            tokio::spawn(async move {
                while let Ok(Some(value)) = recv_frame(&mut stream).await {
                    let request: RequestEnvelope = serde_json::from_value(value).unwrap();
                    let result = if request.method == RpcMethod::DaemonStatus.as_str() {
                        serde_json::json!({
                            "running_tasks": 0,
                            "queued_tasks": 0,
                            "total_events": 4,
                            "uptime_secs": 0
                        })
                    } else if request.method == RpcMethod::Subscribe.as_str() {
                        serde_json::json!({"subscription_id": 1, "start_cursor": 4})
                    } else {
                        assert_eq!(request.method, RpcMethod::GraphNode.as_str());
                        let params: koteli_protocol::GraphNodeParams =
                            serde_json::from_value(request.params).unwrap();
                        asked.lock().unwrap().push(params.min_cursor);
                        serde_json::json!({
                            "next_cursor": detail_cursor,
                            "card": {
                                "id": params.id,
                                "label": "implement",
                                "title": "implement",
                                "task_id": "task-1",
                                "state": "thinking",
                                "control": "running",
                                "steerable": false,
                                "metrics": {"model_calls": 0, "tokens": 0, "estimated": false}
                            },
                            "timeline": []
                        })
                    };
                    send_frame(&mut stream, &ResponseEnvelope::ok(request.id, result))
                        .await
                        .unwrap();
                }
            });
        }
    }

    async fn load_node(detail_cursor: u64) -> (DaemonServiceEvent, Vec<Option<u64>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = DaemonEndpoint::new("127.0.0.1", listener.local_addr().unwrap().port());
        let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
        tokio::spawn(fake_graph_daemon(listener, detail_cursor, asked.clone()));
        let client = DaemonClient::connect_endpoint(endpoint).await.unwrap();
        let events = client
            .subscribe_events_from(SubscribeFilter::all(), Some(4))
            .await
            .unwrap();
        let mut service = DaemonService::spawn(Arc::new(Mutex::new(client)), events, 4);

        service
            .try_send(DaemonCommand::LoadNode(AgentId::new()))
            .unwrap();

        let answer = service.result_rx.recv().await.unwrap();
        let asked = asked.lock().unwrap().clone();
        (answer, asked)
    }

    /// A daemon that keeps three events of `task_id`, at cursors 2, 3, and
    /// 9, and sends them to a subscription filtered to that task, then
    /// holds the stream open as a live one does. An unfiltered
    /// subscription gets no frames.
    async fn fake_task_daemon(listener: TcpListener, task_id: TaskId) {
        use koteli_shared::event::{Event, EventRecord};
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                while let Ok(Some(value)) = recv_frame(&mut stream).await {
                    let request: RequestEnvelope = serde_json::from_value(value).unwrap();
                    if request.method == RpcMethod::DaemonStatus.as_str() {
                        let status = serde_json::json!({
                            "running_tasks": 0,
                            "queued_tasks": 0,
                            "total_events": 10,
                            "uptime_secs": 0
                        });
                        send_frame(&mut stream, &ResponseEnvelope::ok(request.id, status))
                            .await
                            .unwrap();
                        continue;
                    }
                    assert_eq!(request.method, RpcMethod::Subscribe.as_str());
                    let params: SubscribeParams = serde_json::from_value(request.params).unwrap();
                    let accepted = serde_json::json!({"subscription_id": 1, "start_cursor": 0});
                    send_frame(&mut stream, &ResponseEnvelope::ok(request.id, accepted))
                        .await
                        .unwrap();
                    if params.filter.kind != "task" {
                        continue;
                    }
                    assert_eq!(
                        params.cursor,
                        Some(0),
                        "a task's history starts at the oldest"
                    );
                    let events = [
                        (2, Event::TaskCreated(task_id)),
                        (3, Event::TaskStarted(task_id)),
                        (9, Event::TaskCompleted(task_id, Ok(()))),
                    ];
                    for (cursor, event) in events {
                        let frame = EventFrame {
                            subscription_id: 1,
                            cursor,
                            event: EventRecord {
                                id: koteli_shared::id::EventId::new(),
                                timestamp: "2026-12-01T00:00:00Z".parse().unwrap(),
                                agent_id: None,
                                event,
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

    /// F5: a task that ran before this connection still shows its events:
    /// the kept ones before the first cursor not relayed, not the later
    /// one the live stream brings.
    #[tokio::test]
    async fn a_tasks_kept_events_load_up_to_the_live_stream() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = DaemonEndpoint::new("127.0.0.1", listener.local_addr().unwrap().port());
        let task_id = TaskId::new();
        tokio::spawn(fake_task_daemon(listener, task_id));
        let client = DaemonClient::connect_endpoint(endpoint).await.unwrap();
        let events = client
            .subscribe_events_from(SubscribeFilter::all(), Some(5))
            .await
            .unwrap();
        let mut service = DaemonService::spawn(Arc::new(Mutex::new(client)), events, 5);

        service
            .try_send(DaemonCommand::LoadTaskEvents(task_id))
            .unwrap();

        let answer =
            tokio::time::timeout(std::time::Duration::from_secs(5), service.result_rx.recv())
                .await
                .expect("the history replay never ended")
                .unwrap();
        let DaemonServiceEvent::TaskEventsLoaded {
            task_id: loaded,
            events,
        } = answer
        else {
            panic!("expected the task's events, got {answer:?}");
        };
        assert_eq!(loaded, task_id);
        let cursors: Vec<u64> = events.iter().map(|(cursor, _)| *cursor).collect();
        assert_eq!(cursors, [2, 3], "{events:?}");
    }

    #[tokio::test]
    async fn an_agents_history_is_asked_as_of_the_events_relayed_so_far() {
        let (answer, asked) = load_node(6).await;
        assert_eq!(asked, [Some(4)]);
        let DaemonServiceEvent::NodeLoaded(detail) = answer else {
            panic!("expected the detail, got {answer:?}");
        };
        assert_eq!(detail.next_cursor, 6);
    }

    #[tokio::test]
    async fn a_history_behind_the_relayed_events_is_not_applied() {
        let (answer, _) = load_node(3).await;
        let DaemonServiceEvent::CommandFailed { operation, message } = answer else {
            panic!("expected a failure, got {answer:?}");
        };
        assert_eq!(operation, "load agent history");
        assert!(message.contains("behind"), "{message}");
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
