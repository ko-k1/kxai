use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use koteli_client::{ClientError, DaemonClient, DaemonEndpoint, EventStream};
use koteli_protocol::{
    AgentProfileEntry, ChatAgentEvent, ChatAgentStartParams, ChatConfirmationAction,
    ChatSessionDelta, ChatSessionStartResult, EventFrame, EventGapReason, GraphNodeDetail,
    GraphSnapshotResult, ProtocolErrorCode, SubscribeFilter, TaskSummary,
};
use koteli_shared::id::{AgentId, TaskId};
use koteli_shared::message::AgentSteer;
use tokio::sync::{Mutex, mpsc, watch};

use crate::model::ConnectionTarget;

pub const EVENT_FORWARD_CAPACITY: usize = 256;
/// Bound on agent steps buffered between the daemon and the window.
pub const AGENT_EVENT_CAPACITY: usize = 256;

/// How often a lost attachment to an agent turn is re-established, and the
/// pause before each try.
///
/// WHY: the daemon runs the turn whether or not this window watches, so a
/// dropped connection is not the turn failing. Bounded, so a daemon that is
/// really gone still ends the turn within about a second.
const REATTACH_ATTEMPTS: u32 = 3;
const REATTACH_BACKOFF: Duration = Duration::from_millis(250);

pub enum GatewayEvent {
    Frame(Box<EventFrame>),
    /// An agent's history from the daemon's graph, reflecting every frame
    /// relayed before it.
    AgentHistory(Result<Box<GraphNodeDetail>, String>),
    Closed(String),
}

#[async_trait]
pub trait DaemonGateway: Send + Sync {
    fn endpoint(&self) -> &DaemonEndpoint;

    /// The daemon's agent graph, or none from a daemon without the graph
    /// API.
    async fn graph_snapshot(&self) -> Result<Option<GraphSnapshotResult>, ClientError>;

    /// One agent with its whole timeline, once the daemon's graph reflects
    /// every event before `min_cursor`.
    async fn graph_node(
        &self,
        agent_id: &AgentId,
        min_cursor: u64,
    ) -> Result<GraphNodeDetail, ClientError>;

    /// Every event from `cursor`: the snapshot's `next_cursor`, or 0 to
    /// rebuild the graph from the oldest event the daemon still keeps.
    async fn subscribe_events(&self, cursor: u64) -> Result<EventStream, ClientError>;

    async fn list_tasks(&self) -> Result<Vec<TaskSummary>, ClientError>;

    /// The daemon's agent profiles, sorted by name.
    ///
    /// WHY defaulted: a gateway without this capability serves a daemon that
    /// cannot name profiles, and chat still runs on its default.
    async fn agent_profiles(&self) -> Result<Vec<AgentProfileEntry>, ClientError> {
        Ok(Vec::new())
    }

    /// The daemon's status: the agent profile a new conversation starts
    /// with (`default_agent`) and the model it runs on, or the line saying
    /// how to set one up (I-088 S2). WHY defaulted: a gateway without it
    /// leaves both to the daemon, and chat still runs.
    async fn status(&self) -> Result<Option<koteli_protocol::DaemonStatusResult>, ClientError> {
        Ok(None)
    }

    /// The models the daemon's usable providers serve (`model.list`, I-082
    /// S8c). WHY defaulted: a gateway without it lists none, and turns run
    /// on the daemon's model.
    async fn list_models(&self) -> Result<koteli_protocol::ModelListResult, ClientError> {
        Ok(koteli_protocol::ModelListResult::default())
    }

    async fn cancel_task(&self, task_id: &TaskId) -> Result<(), ClientError>;

    async fn retry_task(&self, task_id: &TaskId) -> Result<(), ClientError>;

    /// Start a daemon-run agent turn; the daemon owns its tool loop.
    async fn start_agent_turn(
        &self,
        params: ChatAgentStartParams,
    ) -> Result<ChatSessionStartResult, ClientError>;

    /// Relay one agent session's steps from `cursor` until the turn ends.
    async fn follow_agent_turn(
        &self,
        session_id: String,
        cursor: u64,
        events: mpsc::Sender<ChatAgentEvent>,
    ) -> Result<(), ClientError>;

    /// Answer a parked confirmation; `false` means the turn stopped waiting.
    async fn answer_confirmation(
        &self,
        session_id: &str,
        confirmation_id: &str,
        action: ChatConfirmationAction,
    ) -> Result<bool, ClientError>;

    /// Cancel the running turn of a conversation.
    async fn cancel_conversation(&self, conversation_id: &str) -> Result<(), ClientError>;

    /// Ask, interrupt, or take control of a running worker; it acts at its
    /// next step and reports through agent-node events.
    async fn steer_agent(&self, agent_id: &AgentId, steer: AgentSteer) -> Result<(), ClientError>;

    /// The conversations the daemon keeps for its project (ADR-0015).
    async fn list_conversations(&self) -> Result<koteli_protocol::SessionListResult, ClientError>;

    /// One stored conversation, whole.
    async fn read_conversation(
        &self,
        conversation_id: &str,
    ) -> Result<koteli_protocol::SessionMessagesResult, ClientError>;

    /// Run a turn on a stored conversation with only its new messages.
    async fn send_to_conversation(
        &self,
        params: koteli_protocol::SessionSendParams,
    ) -> Result<ChatSessionStartResult, ClientError>;

    /// The newest agent turn of a conversation, and the cursor to follow it
    /// from; `None` when it has none.
    async fn latest_turn(
        &self,
        conversation_id: &str,
    ) -> Result<Option<(String, u64)>, ClientError>;
}

pub struct ClientDaemonGateway {
    endpoint: DaemonEndpoint,
    client: Mutex<DaemonClient>,
}

/// Whether the connection that failed with `error` had reached a daemon,
/// which refused this client.
pub fn daemon_answered(error: &ClientError) -> bool {
    matches!(error, ClientError::Refused { .. })
}

impl ClientDaemonGateway {
    pub async fn connect(target: &ConnectionTarget) -> Result<Arc<dyn DaemonGateway>, ClientError> {
        let client = match target {
            ConnectionTarget::DiscoverFrom(start_dir) => DaemonClient::connect(start_dir).await?,
            ConnectionTarget::Remote(name) => DaemonClient::connect_remote(name).await?,
            ConnectionTarget::Endpoint(endpoint) => {
                DaemonClient::connect_endpoint(endpoint.clone()).await?
            }
            ConnectionTarget::EndpointFile(path) => {
                let endpoint = koteli_client::discovery::read_endpoint_file(Path::new(path))?;
                DaemonClient::connect_endpoint(endpoint).await?
            }
        };
        let endpoint = client.endpoint().clone();
        let gateway: Arc<dyn DaemonGateway> = Arc::new(Self {
            endpoint,
            client: Mutex::new(client),
        });
        Ok(gateway)
    }
}

#[async_trait]
impl DaemonGateway for ClientDaemonGateway {
    fn endpoint(&self) -> &DaemonEndpoint {
        &self.endpoint
    }

    async fn graph_snapshot(&self) -> Result<Option<GraphSnapshotResult>, ClientError> {
        match self.client.lock().await.graph_snapshot().await {
            Ok(snapshot) => Ok(Some(snapshot)),
            Err(ClientError::Daemon {
                code: Some(ProtocolErrorCode::MethodNotFound),
                ..
            }) => Ok(None),
            Err(error) => Err(error),
        }
    }

    async fn graph_node(
        &self,
        agent_id: &AgentId,
        min_cursor: u64,
    ) -> Result<GraphNodeDetail, ClientError> {
        self.client
            .lock()
            .await
            .graph_node(agent_id, Some(min_cursor))
            .await
    }

    async fn subscribe_events(&self, cursor: u64) -> Result<EventStream, ClientError> {
        let client = self.client.lock().await;
        client
            .subscribe_events_from(SubscribeFilter::all(), Some(cursor))
            .await
    }

    async fn list_tasks(&self) -> Result<Vec<TaskSummary>, ClientError> {
        self.client.lock().await.list_tasks().await
    }

    async fn status(&self) -> Result<Option<koteli_protocol::DaemonStatusResult>, ClientError> {
        Ok(Some(self.client.lock().await.daemon_status().await?))
    }

    async fn agent_profiles(&self) -> Result<Vec<AgentProfileEntry>, ClientError> {
        let profiles = match self.client.lock().await.get_agent_profiles().await {
            Ok(profiles) => profiles,
            // An older daemon cannot name its profiles; the default still runs.
            Err(ClientError::Daemon {
                code: Some(ProtocolErrorCode::MethodNotFound),
                ..
            }) => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let mut profiles = profiles.into_values().collect::<Vec<_>>();
        profiles.sort_by(|left, right| left.name.cmp(&right.name));
        Ok(profiles)
    }

    async fn cancel_task(&self, task_id: &TaskId) -> Result<(), ClientError> {
        self.client.lock().await.cancel_task(task_id).await
    }

    async fn retry_task(&self, task_id: &TaskId) -> Result<(), ClientError> {
        self.client.lock().await.retry_task(task_id).await
    }

    async fn start_agent_turn(
        &self,
        params: ChatAgentStartParams,
    ) -> Result<ChatSessionStartResult, ClientError> {
        // WHY: a fresh connection, so a long turn start never holds the
        // shared client that task refreshes and cancels use.
        DaemonClient::connect_endpoint(self.endpoint.clone())
            .await?
            .chat_agent_start(params)
            .await
    }

    async fn follow_agent_turn(
        &self,
        session_id: String,
        cursor: u64,
        events: mpsc::Sender<ChatAgentEvent>,
    ) -> Result<(), ClientError> {
        let client = DaemonClient::connect_endpoint(self.endpoint.clone()).await?;
        let mut next_cursor = cursor;
        let mut failures = 0;
        loop {
            let attached_at = next_cursor;
            let (delta_tx, delta_rx) = mpsc::channel(AGENT_EVENT_CAPACITY);
            // WHY these events: another client's message and a prompt
            // settled elsewhere show in the thread (ADR-0015 Decision 5).
            let attach = client.chat_session_attach_with_events(
                &session_id,
                attached_at,
                &[
                    koteli_protocol::EVENT_USER_MESSAGE,
                    koteli_protocol::EVENT_PROMPT_RESOLVED,
                    koteli_protocol::EVENT_PROMPT,
                ],
                delta_tx,
            );
            let relay = relay_agent_steps(delta_rx, &events);
            let (attached, (relayed_to, listening)) = tokio::join!(attach, relay);
            next_cursor = next_cursor.max(relayed_to.unwrap_or(next_cursor));
            if !listening {
                return Ok(());
            }
            let error = match attached {
                Ok(_) => return Ok(()),
                Err(error) => error,
            };
            // Only consecutive failures count: an attachment that relayed
            // anything proved the daemon reachable.
            failures = if next_cursor > attached_at {
                1
            } else {
                failures + 1
            };
            if !is_lost_attachment(&error) || failures > REATTACH_ATTEMPTS {
                return Err(error);
            }
            tokio::time::sleep(REATTACH_BACKOFF).await;
            // Past a replay gap the session keeps only newer steps; the
            // transcript that ends the turn restores the conversation anyway.
            if let Ok(mut probe) = DaemonClient::connect_endpoint(self.endpoint.clone()).await
                && let Ok(state) = probe.chat_session_get(&session_id).await
            {
                next_cursor = next_cursor.max(state.oldest_cursor);
            }
        }
    }

    async fn list_conversations(&self) -> Result<koteli_protocol::SessionListResult, ClientError> {
        self.client.lock().await.session_list().await
    }

    async fn read_conversation(
        &self,
        conversation_id: &str,
    ) -> Result<koteli_protocol::SessionMessagesResult, ClientError> {
        self.client
            .lock()
            .await
            .session_read_all(conversation_id)
            .await
    }

    async fn send_to_conversation(
        &self,
        params: koteli_protocol::SessionSendParams,
    ) -> Result<ChatSessionStartResult, ClientError> {
        self.client.lock().await.session_send(params).await
    }

    async fn list_models(&self) -> Result<koteli_protocol::ModelListResult, ClientError> {
        match self
            .client
            .lock()
            .await
            .list_models(koteli_protocol::ModelListParams::default())
            .await
        {
            // An older daemon lists no models; its own model still answers.
            Err(ClientError::Daemon {
                code: Some(ProtocolErrorCode::MethodNotFound),
                ..
            }) => Ok(koteli_protocol::ModelListResult::default()),
            other => other,
        }
    }

    async fn latest_turn(
        &self,
        conversation_id: &str,
    ) -> Result<Option<(String, u64)>, ClientError> {
        match self
            .client
            .lock()
            .await
            .chat_session_resolve(conversation_id)
            .await
        {
            Ok(binding)
                if binding.request.request_context.purpose
                    == koteli_protocol::CHAT_AGENT_PURPOSE =>
            {
                Ok(Some((binding.session_id, binding.oldest_cursor)))
            }
            Ok(_) => Ok(None),
            Err(ClientError::Daemon {
                code: Some(koteli_protocol::ProtocolErrorCode::NotFound),
                ..
            }) => Ok(None),
            Err(error) => Err(error),
        }
    }

    async fn answer_confirmation(
        &self,
        session_id: &str,
        confirmation_id: &str,
        action: ChatConfirmationAction,
    ) -> Result<bool, ClientError> {
        let result = self
            .client
            .lock()
            .await
            .chat_agent_confirm(session_id, confirmation_id, action)
            .await?;
        Ok(result.delivered)
    }

    async fn cancel_conversation(&self, conversation_id: &str) -> Result<(), ClientError> {
        self.client
            .lock()
            .await
            .chat_session_cancel(conversation_id)
            .await?;
        Ok(())
    }

    async fn steer_agent(&self, agent_id: &AgentId, steer: AgentSteer) -> Result<(), ClientError> {
        self.client
            .lock()
            .await
            .steer_agent(agent_id, steer)
            .await?;
        Ok(())
    }
}

/// Forward the agent steps of one attachment.
///
/// Returns the cursor after the last relayed delta, and `false` once the
/// window stopped listening; keeps draining then so the attachment can reach
/// its final frame instead of blocking on a full channel.
async fn relay_agent_steps(
    mut deltas: mpsc::Receiver<ChatSessionDelta>,
    events: &mpsc::Sender<ChatAgentEvent>,
) -> (Option<u64>, bool) {
    let mut relayed_to = None;
    let mut listening = true;
    while let Some(delta) = deltas.recv().await {
        relayed_to = Some(delta.cursor.saturating_add(1));
        // Text-only deltas belong to plain completions; an agent session
        // carries every step in `event`.
        let Some(event) = delta.event else { continue };
        if listening && events.send(*event).await.is_err() {
            listening = false;
        }
    }
    (relayed_to, listening)
}

/// Whether an attachment ended without its turn ending.
fn is_lost_attachment(error: &ClientError) -> bool {
    matches!(
        error,
        ClientError::Io(_) | ClientError::ConnectionClosed | ClientError::ConnectionRefused(_)
    )
}

/// Where the agents' histories come from, for [`forward_events`].
pub struct GraphHistory {
    pub gateway: Arc<dyn DaemonGateway>,
    /// The agents whose panes opened on a partial history.
    pub requests: mpsc::Receiver<AgentId>,
    /// The cursor the subscription starts at.
    pub from: u64,
}

/// Relay a subscription's events until it ends or `cancel` fires, and
/// answer each history request in line with them.
///
/// A stream that asked for history older than the daemon keeps gets a gap
/// before its first event; it resumes once at the oldest event left, as the
/// web dashboard does. Any later gap closes the stream.
///
/// WHY histories come through here: this task relays events in cursor
/// order, so a detail that reflects every event it relayed lands right
/// after them, and the graph skips the rest for that agent.
pub async fn forward_events(
    mut stream: EventStream,
    tx: mpsc::Sender<GatewayEvent>,
    mut cancel: watch::Receiver<()>,
    mut history: GraphHistory,
) {
    let mut backfilling = true;
    let mut relayed_to = history.from;
    loop {
        tokio::select! {
            _ = cancel.changed() => break,
            Some(agent_id) = history.requests.recv() => {
                let detail = match history.gateway.graph_node(&agent_id, relayed_to).await {
                    Ok(detail) if detail.next_cursor >= relayed_to => Ok(Box::new(detail)),
                    Ok(_) => Err("the daemon's graph is behind; open the pane again".into()),
                    Err(error) => Err(error.to_string()),
                };
                if tx.send(GatewayEvent::AgentHistory(detail)).await.is_err() {
                    break;
                }
            }
            result = stream.recv() => {
                let event = match result {
                    Err(ClientError::EventGap(gap))
                        if backfilling && gap.reason == EventGapReason::HistoryUnavailable =>
                    {
                        backfilling = false;
                        match resume_at(stream.endpoint(), gap.oldest_available_cursor).await {
                            Ok(resumed) => {
                                stream = resumed;
                                continue;
                            }
                            Err(error) => GatewayEvent::Closed(format!(
                                "Daemon event stream failed: {error}"
                            )),
                        }
                    }
                    Ok(Some(frame)) => {
                        backfilling = false;
                        relayed_to = relayed_to.max(frame.cursor.saturating_add(1));
                        GatewayEvent::Frame(Box::new(frame))
                    }
                    Ok(None) => GatewayEvent::Closed("Daemon event stream closed.".into()),
                    Err(error) => GatewayEvent::Closed(
                        format!("Daemon event stream failed: {error}")
                    ),
                };
                let terminal = matches!(event, GatewayEvent::Closed(_));
                if tx.send(event).await.is_err() || terminal {
                    break;
                }
            }
        }
    }
}

async fn resume_at(endpoint: &DaemonEndpoint, cursor: u64) -> Result<EventStream, ClientError> {
    DaemonClient::connect_endpoint(endpoint.clone())
        .await?
        .subscribe_events_from(SubscribeFilter::all(), Some(cursor))
        .await
}

#[cfg(test)]
mod tests {
    use koteli_protocol::frame::{recv_frame, send_frame};
    use koteli_protocol::{RequestEnvelope, ResponseEnvelope, RpcMethod};
    use tokio::net::{TcpListener, TcpStream};

    use super::*;

    async fn receive_request(stream: &mut TcpStream) -> RequestEnvelope {
        serde_json::from_value(recv_frame(stream).await.unwrap().unwrap()).unwrap()
    }

    #[test]
    fn endpoint_target_retains_non_default_host_identity() {
        let endpoint = DaemonEndpoint {
            host: "127.0.0.2".into(),
            port: 43199,
            pid: 7,
            version: "phase-11".into(),
            endpoint_version: koteli_protocol::CURRENT_ENDPOINT_VERSION,
            protocol_version: Some(koteli_protocol::CURRENT_PROTOCOL_VERSION),
            instance_id: Some("gui-gateway".into()),
            started_at_unix_ms: None,
            project_root: Some("C:/project".into()),
            http_port: None,
            auth_token: None,
            tls_fingerprint: None,
        };
        let target = ConnectionTarget::Endpoint(endpoint.clone());

        assert_eq!(target, ConnectionTarget::Endpoint(endpoint));
    }

    #[test]
    fn only_a_daemon_that_refused_this_client_has_answered() {
        assert!(daemon_answered(&ClientError::Refused {
            authority: "127.0.0.1:1".into(),
            reason: "authentication required".into(),
        }));
        assert!(!daemon_answered(&ClientError::ConnectionClosed));
    }

    #[tokio::test]
    async fn explicit_endpoint_gateway_requests_on_the_active_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = DaemonEndpoint::new("127.0.0.1", listener.local_addr().unwrap().port());
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let status = receive_request(&mut stream).await;
            assert_eq!(status.method, RpcMethod::DaemonStatus.as_str());
            send_frame(
                &mut stream,
                &ResponseEnvelope::ok(
                    status.id,
                    serde_json::json!({
                        "running_tasks": 0,
                        "queued_tasks": 0,
                        "total_events": 0,
                        "uptime_secs": 0
                    }),
                ),
            )
            .await
            .unwrap();

            let list = receive_request(&mut stream).await;
            assert_eq!(list.method, RpcMethod::ListTasks.as_str());
            send_frame(
                &mut stream,
                &ResponseEnvelope::ok(list.id, serde_json::json!([])),
            )
            .await
            .unwrap();

            let profiles = receive_request(&mut stream).await;
            assert_eq!(profiles.method, RpcMethod::GetAgentProfiles.as_str());
            send_frame(
                &mut stream,
                &ResponseEnvelope::ok(
                    profiles.id,
                    serde_json::json!({
                        "planner": {
                            "name": "planner",
                            "description": "Plan the work",
                            "provider": "mock",
                            "model": "mock",
                            "tool_permissions": {
                                "write": false,
                                "read": true,
                                "bash": false
                            }
                        },
                        "build": {
                            "name": "build",
                            "description": "Build the work",
                            "provider": "mock",
                            "model": "mock",
                            "tool_permissions": {
                                "write": true,
                                "read": true,
                                "bash": false
                            }
                        }
                    }),
                ),
            )
            .await
            .unwrap();

            let steer = receive_request(&mut stream).await;
            assert_eq!(steer.method, RpcMethod::AgentSteer.as_str());
            assert_eq!(steer.params["steer"]["action"], "ask");
            assert_eq!(steer.params["steer"]["text"], "use the cache");
            send_frame(
                &mut stream,
                &ResponseEnvelope::ok(
                    steer.id,
                    serde_json::json!({
                        "agent_id": steer.params["agent_id"],
                        "task_id": "task-1"
                    }),
                ),
            )
            .await
            .unwrap();
        });

        let gateway = ClientDaemonGateway::connect(&ConnectionTarget::Endpoint(endpoint.clone()))
            .await
            .unwrap();
        assert!(gateway.list_tasks().await.unwrap().is_empty());
        let profiles = gateway.agent_profiles().await.unwrap();
        assert_eq!(
            profiles
                .iter()
                .map(|profile| profile.name.as_str())
                .collect::<Vec<_>>(),
            ["build", "planner"]
        );
        gateway
            .steer_agent(
                &AgentId::new(),
                AgentSteer::Ask {
                    text: "use the cache".into(),
                },
            )
            .await
            .unwrap();

        assert_eq!(gateway.endpoint(), &endpoint);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn a_daemon_without_agent_profiles_leaves_the_roster_empty() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = DaemonEndpoint::new("127.0.0.1", listener.local_addr().unwrap().port());
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let status = receive_request(&mut stream).await;
            assert_eq!(status.method, RpcMethod::DaemonStatus.as_str());
            send_frame(
                &mut stream,
                &ResponseEnvelope::ok(
                    status.id,
                    serde_json::json!({
                        "running_tasks": 0,
                        "queued_tasks": 0,
                        "total_events": 0,
                        "uptime_secs": 0
                    }),
                ),
            )
            .await
            .unwrap();

            let profiles = receive_request(&mut stream).await;
            assert_eq!(profiles.method, RpcMethod::GetAgentProfiles.as_str());
            let mut response = ResponseEnvelope::err(profiles.id, "method not found");
            response.error_code = Some(ProtocolErrorCode::MethodNotFound);
            send_frame(&mut stream, &response).await.unwrap();
        });

        let gateway = ClientDaemonGateway::connect(&ConnectionTarget::Endpoint(endpoint))
            .await
            .unwrap();
        assert!(gateway.agent_profiles().await.unwrap().is_empty());
        server.await.unwrap();
    }

    /// How a fake daemon answers `chat_session.attach`.
    #[derive(Clone, Copy)]
    enum AttachReply {
        /// Replay a token, a text-only delta, and `Done`, then finish.
        Replay,
        /// Refuse the attachment with a daemon error.
        Refuse,
    }

    /// Serve status, agent-start, and attach requests on every connection.
    async fn fake_agent_daemon(listener: TcpListener, reply: AttachReply) {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                while let Ok(Some(value)) = recv_frame(&mut stream).await {
                    let request: RequestEnvelope = serde_json::from_value(value).unwrap();
                    let id = request.id;
                    let response = if request.method == RpcMethod::DaemonStatus.as_str() {
                        ResponseEnvelope::ok(
                            id,
                            serde_json::json!({
                                "running_tasks": 0,
                                "queued_tasks": 0,
                                "total_events": 0,
                                "uptime_secs": 0
                            }),
                        )
                    } else if request.method == RpcMethod::ChatAgentStart.as_str() {
                        let params: ChatAgentStartParams =
                            serde_json::from_value(request.params).unwrap();
                        assert_eq!(params.conversation_id, "thread-1");
                        ResponseEnvelope::ok(
                            id,
                            serde_json::json!({
                                "session_id": "s1",
                                "next_cursor": 0,
                                "status": "running"
                            }),
                        )
                    } else if request.method == RpcMethod::ChatSessionAttach.as_str() {
                        // The follower asks for the shared-stream events
                        // (ADR-0015); a fake refuses an attach that does not.
                        let params: koteli_protocol::ChatSessionAttachParams =
                            serde_json::from_value(request.params).unwrap();
                        let asks = params.events == ["user_message", "prompt_resolved", "prompt"];
                        if !asks {
                            ResponseEnvelope::err(
                                id,
                                "the attach did not ask for the shared events",
                            )
                        } else if let AttachReply::Refuse = reply {
                            ResponseEnvelope::err(id, "unknown chat session")
                        } else {
                            let steps = [
                                (Some(ChatAgentEvent::Token { text: "hi".into() }), ""),
                                (None, "plain completion text"),
                                (Some(ChatAgentEvent::Done), ""),
                            ];
                            for (cursor, (event, content)) in steps.into_iter().enumerate() {
                                let frame = koteli_protocol::ChatSessionDeltaFrame {
                                    request_id: id,
                                    delta: ChatSessionDelta {
                                        session_id: "s1".into(),
                                        cursor: cursor as u64,
                                        reasoning: String::new(),
                                        content: content.into(),
                                        retry: None,
                                        event: event.map(Box::new),
                                    },
                                };
                                send_frame(&mut stream, &frame).await.unwrap();
                            }
                            ResponseEnvelope::ok(
                                id,
                                serde_json::json!({
                                    "content": "",
                                    "tool_calls": [],
                                    "token_usage": 0
                                }),
                            )
                        }
                    } else {
                        ResponseEnvelope::err(id, "unexpected method")
                    };
                    send_frame(&mut stream, &response).await.unwrap();
                }
            });
        }
    }

    async fn agent_gateway(reply: AttachReply) -> Arc<dyn DaemonGateway> {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = DaemonEndpoint::new("127.0.0.1", listener.local_addr().unwrap().port());
        tokio::spawn(fake_agent_daemon(listener, reply));
        ClientDaemonGateway::connect(&ConnectionTarget::Endpoint(endpoint))
            .await
            .unwrap()
    }

    fn start_params() -> ChatAgentStartParams {
        ChatAgentStartParams {
            skill: None,
            conversation_id: "thread-1".into(),
            root: ".".into(),
            history: Vec::new(),
            messages: vec![koteli_protocol::ChatMessage::user("hello")],
            retry: None,
            previous_manifest: None,
            profile: None,
            model_profile: None,
            model: None,
            reasoning_effort: None,
            system_prompt: None,
            allow_destructive: false,
            interactive_input: false,
            unattended: None,
        }
    }

    #[tokio::test]
    async fn agent_turn_relays_only_agent_steps_until_the_session_ends() {
        let gateway = agent_gateway(AttachReply::Replay).await;
        let started = gateway.start_agent_turn(start_params()).await.unwrap();
        assert_eq!(started.session_id, "s1");

        let (tx, mut rx) = mpsc::channel(AGENT_EVENT_CAPACITY);
        let follow = gateway.follow_agent_turn(started.session_id, started.next_cursor, tx);
        let collect = async {
            let mut events = Vec::new();
            while let Some(event) = rx.recv().await {
                events.push(event);
            }
            events
        };
        let (result, events) = tokio::join!(follow, collect);

        result.unwrap();
        assert_eq!(events.len(), 2);
        assert!(matches!(&events[0], ChatAgentEvent::Token { text } if text == "hi"));
        assert!(matches!(events[1], ChatAgentEvent::Done));
    }

    /// Serve status and subscriptions; history before cursor 5 is gone.
    async fn fake_event_daemon(listener: TcpListener) {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                while let Ok(Some(value)) = recv_frame(&mut stream).await {
                    let request: RequestEnvelope = serde_json::from_value(value).unwrap();
                    if request.method == RpcMethod::DaemonStatus.as_str() {
                        let status = serde_json::json!({
                            "running_tasks": 0,
                            "queued_tasks": 0,
                            "total_events": 0,
                            "uptime_secs": 0
                        });
                        send_frame(&mut stream, &ResponseEnvelope::ok(request.id, status))
                            .await
                            .unwrap();
                        continue;
                    }
                    if request.method == RpcMethod::GraphNode.as_str() {
                        // Echoes `min_cursor` as how far the graph got.
                        let params: koteli_protocol::GraphNodeParams =
                            serde_json::from_value(request.params).unwrap();
                        let detail = serde_json::json!({
                            "next_cursor": params.min_cursor.unwrap(),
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
                        });
                        send_frame(&mut stream, &ResponseEnvelope::ok(request.id, detail))
                            .await
                            .unwrap();
                        continue;
                    }
                    assert_eq!(request.method, RpcMethod::Subscribe.as_str());
                    let params: koteli_protocol::SubscribeParams =
                        serde_json::from_value(request.params).unwrap();
                    let cursor = params.cursor.unwrap();
                    let accepted =
                        serde_json::json!({"subscription_id": 1, "start_cursor": cursor});
                    send_frame(&mut stream, &ResponseEnvelope::ok(request.id, accepted))
                        .await
                        .unwrap();
                    if cursor < 5 {
                        let gap = koteli_protocol::EventGapFrame {
                            subscription_id: 1,
                            gap: koteli_protocol::EventGap {
                                reason: EventGapReason::HistoryUnavailable,
                                requested_cursor: cursor,
                                last_delivered_cursor: None,
                                oldest_available_cursor: 5,
                                next_cursor: 9,
                                resync_required: true,
                            },
                        };
                        send_frame(&mut stream, &gap).await.unwrap();
                    } else {
                        let frame = EventFrame {
                            subscription_id: 1,
                            cursor,
                            event: koteli_shared::event::EventRecord {
                                id: koteli_shared::id::EventId::new(),
                                timestamp: "2026-10-26T00:00:00Z".parse().unwrap(),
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
    async fn events_replay_from_the_oldest_event_the_daemon_still_keeps() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = DaemonEndpoint::new("127.0.0.1", listener.local_addr().unwrap().port());
        tokio::spawn(fake_event_daemon(listener));
        let gateway = ClientDaemonGateway::connect(&ConnectionTarget::Endpoint(endpoint))
            .await
            .unwrap();

        let stream = gateway.subscribe_events(0).await.unwrap();
        assert_eq!(stream.start_cursor, 0);
        let (tx, mut rx) = mpsc::channel(EVENT_FORWARD_CAPACITY);
        let (_cancel, cancel_rx) = watch::channel(());
        let (history_tx, requests) = mpsc::channel(1);
        let history = GraphHistory {
            gateway,
            requests,
            from: 0,
        };
        tokio::spawn(forward_events(stream, tx, cancel_rx, history));

        let Some(GatewayEvent::Frame(frame)) = rx.recv().await else {
            panic!("expected the oldest kept event, not a closed stream");
        };
        assert_eq!(frame.cursor, 5);

        // A history asked now reflects every event relayed so far.
        history_tx.send(AgentId::new()).await.unwrap();
        let Some(GatewayEvent::AgentHistory(Ok(detail))) = rx.recv().await else {
            panic!("expected the agent's history");
        };
        assert_eq!(detail.next_cursor, 6);
    }

    #[tokio::test]
    async fn a_refused_attachment_fails_without_reattaching() {
        let gateway = agent_gateway(AttachReply::Refuse).await;
        let (tx, mut rx) = mpsc::channel(AGENT_EVENT_CAPACITY);

        let error = gateway
            .follow_agent_turn("s1".into(), 0, tx)
            .await
            .unwrap_err();

        assert!(!is_lost_attachment(&error));
        assert!(error.to_string().contains("unknown chat session"));
        assert!(rx.recv().await.is_none());
    }
}
