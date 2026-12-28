use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use koteli_protocol::{
    AgentIdParams, AgentKilledResult, AgentProfileEntry, AgentSteerParams, AgentSteeredResult,
    ApproveTaskParams, AuthenticateParams, AuthenticateResult, ChatAgentConfirmParams,
    ChatAgentConfirmResult, ChatAgentInputParams, ChatAgentInputResult, ChatAgentStartParams,
    ChatAgentUndoParams, ChatAgentUndoResult, ChatCompletionDelta, ChatCompletionParams,
    ChatCompletionResult, ChatConfirmationAction, ChatSessionAttachParams, ChatSessionCancelParams,
    ChatSessionCancelledResult, ChatSessionDeltaFrame, ChatSessionIdParams,
    ChatSessionResolveParams, ChatSessionResolveResult, ChatSessionResult, ChatSessionStartResult,
    ChatStreamDelta, ClientToken, DaemonEndpoint, DaemonStatusResult, GraphNodeDetail,
    GraphNodeParams, GraphSnapshotResult, ProtocolErrorCode, RequestEnvelope, ResponseEnvelope,
    RetryTaskParams, RpcMethod, SessionCompactParams, SessionCompactResult, SessionDeletedResult,
    SessionIdParams, SessionListResult, SessionMessagesParams, SessionMessagesResult,
    SessionPermissionsParams, SessionRenameParams, SessionSendParams, SessionSummary,
    SubscribeFilter, SubscribeParams, SubscribeResult, TaskApprovedResult, TaskCancelledResult,
    TaskIdParams, TaskRetriedResult, TaskSummary, WorkspaceCallParams, WorkspaceCallResult,
    WorkspaceClosedResult, WorkspaceIdParams, WorkspaceOpenParams, WorkspaceOpenResult,
};
use koteli_shared::id::{AgentId, TaskId};
use koteli_shared::message::AgentSteer;
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::net::TcpStream;

use crate::socket::Transport;

use crate::connection;
use crate::discovery::{self, DaemonDiscovery, DiscoveredDaemon, DiscoveryReport};
use crate::error::{ClientError, ProtocolViolation};
use crate::subscription::{EventStream, SubscriptionCheckpoint};

/// How long connecting to a port of this machine may take.
///
/// WHY short: a port something listens on takes a connection at once, however
/// busy that program is, while Windows needs about 2 s to refuse one nothing
/// listens on, and discovery tries every stale record in turn.
const LOCAL_CONNECT_TIMEOUT: Duration = Duration::from_millis(250);
/// How long a daemon may take to answer a new connection, and a remote one to
/// be reached.
///
/// WHY seconds: a busy machine holds a running daemon up for longer than a
/// moment, and a remote one has answered only after four round trips.
const DAEMON_ANSWER_TIMEOUT: Duration = Duration::from_secs(5);
/// How long after an answer the connection is taken to be alive without
/// asking.
///
/// WHY so short: a link can go silent at any moment without closing, and a
/// request sent into it waits forever; asking costs one round trip.
const LINK_TRUSTED_FOR: Duration = Duration::from_secs(1);
const CHAT_SESSION_CHANNEL_CAPACITY: usize = 64;

/// Single-flight request client for one fully identified daemon endpoint.
pub struct DaemonClient {
    stream: Transport,
    /// When the daemon last answered on this connection; `None` while an
    /// answer is due.
    ///
    /// INVARIANT: a request dropped before its answer leaves `None`, and the
    /// connection is then replaced before the next request: the late answer
    /// would be read as that request's.
    answered: Option<Instant>,
    next_id: AtomicU64,
    endpoint: DaemonEndpoint,
    /// The daemon listed `session_methods` when this client connected: the
    /// renamed methods go by their `session.*` names. An older daemon is
    /// asked by the names it knows.
    session_methods: bool,
    /// The daemon sends heartbeats on an attach that asks (I-092, D37).
    heartbeats: bool,
    /// The daemon answers `session.fork` (I-094).
    session_fork: bool,
    /// The daemon answers `session.side_question` (I-094).
    side_questions: bool,
    /// The daemon lists a project's servers and answers `mcp.approve` and
    /// `mcp.revoke` (I-097).
    project_mcp_servers: bool,
    /// The daemon answers `extension.list` (I-097 S3).
    extensions: bool,
    /// The daemon answers `session.steer`.
    turn_steering: bool,
    /// Whether the daemon runs coding tasks; `None` from one that does not
    /// say (I-101 M2).
    coding_tasks: Option<bool>,
}

impl DaemonClient {
    /// Connect using project, user-wide, then default discovery precedence.
    pub async fn connect(start_dir: &Path) -> Result<Self, ClientError> {
        Self::connect_with_discovery(start_dir, &DaemonDiscovery::system()).await
    }

    /// Connect with an explicit discovery policy.
    /// Connect to the remote daemon `name` stored in the user's
    /// `~/.koteli/remotes.json`, with its client token (ADR-0016).
    pub async fn connect_remote(name: &str) -> Result<Self, ClientError> {
        let endpoint = crate::remotes::Remotes::user()
            .endpoint(name)
            .map_err(|error| ClientError::DaemonNotFound(error.to_string()))?;
        Self::connect_endpoint(endpoint).await
    }

    pub async fn connect_with_discovery(
        start_dir: &Path,
        discovery: &DaemonDiscovery,
    ) -> Result<Self, ClientError> {
        Self::connect_report(discovery.discover(start_dir)).await
    }

    async fn connect_report(report: DiscoveryReport) -> Result<Self, ClientError> {
        let issues = report.issues;
        match Self::connect_candidates(report.candidates).await {
            Ok(client) => Ok(client),
            Err(ClientError::DaemonNotFound(mut message)) => {
                if !issues.is_empty() {
                    message.push_str("; skipped endpoint files: ");
                    message.push_str(
                        &issues
                            .into_iter()
                            .map(|issue| format!("{}: {}", issue.source, issue.reason))
                            .collect::<Vec<_>>()
                            .join("; "),
                    );
                }
                Err(ClientError::DaemonNotFound(message))
            }
            Err(error) => Err(error),
        }
    }

    async fn connect_candidates(
        candidates: impl IntoIterator<Item = DiscoveredDaemon>,
    ) -> Result<Self, ClientError> {
        let mut failures = Vec::new();
        let mut refusal = None;
        for candidate in candidates {
            let authority = candidate.endpoint.authority();
            match Self::connect_endpoint(candidate.endpoint).await {
                Ok(client) => return Ok(client),
                // WHY kept whole: a daemon that answered and refused this
                // client is the one to fix, never one not found (I-101 M3).
                Err(error @ ClientError::Refused { .. }) => {
                    refusal.get_or_insert(error);
                }
                Err(error) => {
                    failures.push(format!("{} ({authority}): {error}", candidate.source));
                }
            }
        }
        if let Some(refusal) = refusal {
            return Err(refusal);
        }

        let message = if failures.is_empty() {
            "no daemon endpoint candidates were available".to_owned()
        } else {
            format!("no daemon endpoint was reachable; {}", failures.join("; "))
        };
        Err(ClientError::DaemonNotFound(message))
    }

    /// Connect to a daemon at a specific host and port.
    pub async fn connect_to(host: &str, port: u16) -> Result<Self, ClientError> {
        Self::connect_endpoint(DaemonEndpoint::new(host, port)).await
    }

    /// Connect to a complete endpoint and retain it for every extra stream.
    pub async fn connect_endpoint(endpoint: DaemonEndpoint) -> Result<Self, ClientError> {
        Self::connect_within(endpoint, DAEMON_ANSWER_TIMEOUT).await
    }

    async fn connect_within(
        endpoint: DaemonEndpoint,
        limit: Duration,
    ) -> Result<Self, ClientError> {
        discovery::validate_endpoint(&endpoint)?;
        let authority = endpoint.authority();
        let connect = async {
            let stream = open_socket(&endpoint).await?;
            let mut client = Self {
                stream,
                answered: Some(Instant::now()),
                next_id: AtomicU64::new(1),
                endpoint,
                session_methods: false,
                heartbeats: false,
                session_fork: false,
                side_questions: false,
                project_mcp_servers: false,
                extensions: false,
                turn_steering: false,
                coding_tasks: None,
            };
            let status = client
                .daemon_status()
                .await
                .map_err(|error| refused_by(&authority, error))?;
            client.session_methods = status
                .features
                .iter()
                .any(|feature| feature == koteli_protocol::SESSION_METHODS);
            client.heartbeats = status
                .features
                .iter()
                .any(|feature| feature == koteli_protocol::HEARTBEATS);
            client.session_fork = status
                .features
                .iter()
                .any(|feature| feature == koteli_protocol::SESSION_FORK);
            client.side_questions = status
                .features
                .iter()
                .any(|feature| feature == koteli_protocol::SIDE_QUESTIONS);
            client.project_mcp_servers = status
                .features
                .iter()
                .any(|feature| feature == koteli_protocol::PROJECT_MCP_SERVERS);
            client.extensions = status
                .features
                .iter()
                .any(|feature| feature == koteli_protocol::EXTENSIONS);
            client.turn_steering = status
                .features
                .iter()
                .any(|feature| feature == koteli_protocol::TURN_STEERING);
            client.coding_tasks = status.coding_tasks;
            Ok(client)
        };

        tokio::time::timeout(limit, connect).await.map_err(|_| {
            ClientError::DaemonNotFound(format!("{authority}: handshake timed out after {limit:?}"))
        })?
    }

    /// Whether the daemon runs coding tasks, and with them tasks, agents,
    /// and the world (`[subagents] run_coding_task`); `None` when it does
    /// not say, as a daemon older than I-101 does.
    pub fn runs_coding_tasks(&self) -> Option<bool> {
        self.coding_tasks
    }

    /// Complete endpoint used by requests, chat, and subscriptions.
    pub fn endpoint(&self) -> &DaemonEndpoint {
        &self.endpoint
    }

    /// Compatibility accessor for callers that only render the port.
    pub fn port(&self) -> u16 {
        self.endpoint.port
    }

    fn next_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    async fn call<P, R>(&mut self, method: RpcMethod, params: P) -> Result<R, ClientError>
    where
        P: Serialize,
        R: DeserializeOwned,
    {
        let params = serde_json::to_value(params)?;
        self.ensure_link(DAEMON_ANSWER_TIMEOUT).await?;
        let request = RequestEnvelope::new(self.next_id(), method.to_string(), params);
        let response = self.answer_to(&request).await?;
        connection::response_result(response, method)
    }

    /// Make sure the connection still reaches the daemon before a request
    /// goes out on it, and connect again when it went silent.
    ///
    /// WHY asked before the request, not a limit on its answer: a request may
    /// rightly take long (a stop, a peer's task), and one left unanswered may
    /// have run, so it cannot be sent again. The status is answered at once
    /// and asking for it changes nothing.
    ///
    /// A connection that closed fails the request, as before: a client
    /// follows that with its own reconnect.
    async fn ensure_link(&mut self, limit: Duration) -> Result<(), ClientError> {
        if let Some(at) = self.answered {
            if at.elapsed() < LINK_TRUSTED_FOR {
                return Ok(());
            }
            let status = RequestEnvelope::new(
                self.next_id(),
                RpcMethod::DaemonStatus.to_string(),
                serde_json::Value::Null,
            );
            if let Ok(answer) = tokio::time::timeout(limit, self.answer_to(&status)).await {
                return answer.map(drop);
            }
        }
        // WHY boxed: connecting asks for the daemon's status through `call`.
        *self = Box::pin(Self::connect_endpoint(self.endpoint.clone())).await?;
        Ok(())
    }

    /// Send `request` and read its answer, keeping [`Self::answered`].
    async fn answer_to(
        &mut self,
        request: &RequestEnvelope,
    ) -> Result<ResponseEnvelope, ClientError> {
        self.answered = None;
        let answer = connection::request(&mut self.stream, request).await;
        self.answered = Some(Instant::now());
        answer
    }

    /// Call `legacy` by its `session.*` name when this daemon speaks it,
    /// else by its own name.
    ///
    /// `params` and the answer are today's Rust types: a session's own types
    /// speak the `session.*` shape, a run's the old one
    /// (`koteli_protocol::session_wire`), so only what a type does not
    /// already say for the daemon at hand is renamed.
    async fn call_session<P, R>(&mut self, legacy: RpcMethod, params: P) -> Result<R, ClientError>
    where
        P: Serialize,
        R: DeserializeOwned,
    {
        use koteli_protocol::session_wire::{
            request_from_legacy, request_is_session_shaped, request_to_legacy, result_from_legacy,
            result_is_session_shaped, result_to_legacy, session_method,
        };
        let params = serde_json::to_value(params)?;
        let Some(method) = session_method(legacy) else {
            return self.call(legacy, params).await;
        };
        let (sent, params) = match (self.session_methods, request_is_session_shaped(legacy)) {
            (true, true) => (method, params),
            (true, false) => {
                request_from_legacy(legacy, params.clone()).unwrap_or((legacy, params))
            }
            (false, true) => request_to_legacy(method, params.clone())
                .map_or((legacy, params), |(_, params)| (legacy, params)),
            (false, false) => (legacy, params),
        };
        let result: serde_json::Value = self.call(sent, params).await?;
        let result = match (sent == method, result_is_session_shaped(legacy)) {
            (true, false) => result_to_legacy(legacy, result),
            (false, true) => result_from_legacy(legacy, result),
            _ => result,
        };
        Ok(serde_json::from_value(result)?)
    }

    // Task operations

    pub async fn list_tasks(&mut self) -> Result<Vec<TaskSummary>, ClientError> {
        self.call(RpcMethod::ListTasks, ()).await
    }

    pub async fn get_task(&mut self, task_id: &TaskId) -> Result<TaskSummary, ClientError> {
        self.call(
            RpcMethod::GetTask,
            TaskIdParams {
                task_id: task_id.to_string(),
            },
        )
        .await
    }

    pub async fn cancel_task(&mut self, task_id: &TaskId) -> Result<(), ClientError> {
        let _: TaskCancelledResult = self
            .call(
                RpcMethod::CancelTask,
                TaskIdParams {
                    task_id: task_id.to_string(),
                },
            )
            .await?;
        Ok(())
    }

    pub async fn retry_task(&mut self, task_id: &TaskId) -> Result<(), ClientError> {
        self.retry_task_as_new(task_id).await.map(|_| ())
    }

    /// Retries a terminal task and returns the id of the new task that runs
    /// it again; the old task stays as it ended.
    pub async fn retry_task_as_new(&mut self, task_id: &TaskId) -> Result<TaskId, ClientError> {
        self.retry_task_resuming(task_id, false)
            .await
            .map(|(new_task_id, _)| new_task_id)
    }

    /// Retries a terminal task; an interrupted one resumes from its last
    /// checkpoint unless `fresh`. Returns the new task's id and, when there
    /// was an interrupted attempt, what the retry does with it.
    pub async fn retry_task_resuming(
        &mut self,
        task_id: &TaskId,
        fresh: bool,
    ) -> Result<(TaskId, Option<String>), ClientError> {
        let result: TaskRetriedResult = self
            .call(
                RpcMethod::RetryTask,
                RetryTaskParams {
                    task_id: task_id.to_string(),
                    fresh,
                },
            )
            .await?;
        let resume = result.resume;
        let new_task_id: TaskId = result.new_task_id.parse().map_err(|error| -> ClientError {
            ProtocolViolation::InvalidResult {
                method: RpcMethod::RetryTask.to_string(),
                message: format!("new_task_id {:?}: {error}", result.new_task_id),
            }
            .into()
        })?;
        Ok((new_task_id, resume))
    }

    /// Answer the merge approval `task_id` waits on from outside any chat:
    /// allow it, or refuse it when `deny`. Whether it was allowed; a task
    /// not waiting for one is a daemon `NotFound` error.
    pub async fn approve_task(
        &mut self,
        task_id: &TaskId,
        deny: bool,
    ) -> Result<bool, ClientError> {
        let result: TaskApprovedResult = self
            .call(
                RpcMethod::ApproveTask,
                ApproveTaskParams {
                    task_id: task_id.to_string(),
                    deny,
                },
            )
            .await?;
        Ok(result.approved)
    }

    /// The project memory, newest first; only items resting on `file`
    /// when given (I-054).
    /// The models each usable provider serves (`model.list`, I-082 S7).
    pub async fn list_models(
        &mut self,
        params: koteli_protocol::ModelListParams,
    ) -> Result<koteli_protocol::ModelListResult, ClientError> {
        self.call(RpcMethod::ModelList, params).await
    }

    pub async fn list_memory(
        &mut self,
        file: Option<&str>,
    ) -> Result<koteli_protocol::MemoryListResult, ClientError> {
        self.call(
            RpcMethod::ListMemory,
            koteli_protocol::MemoryListParams {
                file: file.map(str::to_owned),
            },
        )
        .await
    }

    /// The MCP servers the daemon runs, each with its state and tools
    /// (`mcp.list`, I-096 S3).
    pub async fn list_mcp(&mut self) -> Result<koteli_protocol::McpListResult, ClientError> {
        self.call(RpcMethod::ListMcp, serde_json::Value::Null).await
    }

    /// Whether the daemon lists a project's `.mcp.json` servers and can
    /// approve them ([`koteli_protocol::PROJECT_MCP_SERVERS`], I-097).
    pub fn project_mcp_servers(&self) -> bool {
        self.project_mcp_servers
    }

    /// Whether the daemon takes a message into a running turn
    /// ([`koteli_protocol::TURN_STEERING`]); without it a client holds the
    /// message for the next turn.
    pub fn turn_steering(&self) -> bool {
        self.turn_steering
    }

    /// Approve the project's server `name` for its command line
    /// (`mcp.approve`, I-097 S2).
    ///
    /// WHY answered here for a daemon that does not list
    /// [`koteli_protocol::PROJECT_MCP_SERVERS`]: as [`Self::session_fork`].
    pub async fn approve_mcp(
        &mut self,
        name: &str,
    ) -> Result<koteli_protocol::McpApprovalResult, ClientError> {
        self.project_mcp_call(RpcMethod::ApproveMcp, name).await
    }

    /// Take back the approval of the project's server `name`
    /// (`mcp.revoke`, I-097 S2).
    pub async fn revoke_mcp(
        &mut self,
        name: &str,
    ) -> Result<koteli_protocol::McpApprovalResult, ClientError> {
        self.project_mcp_call(RpcMethod::RevokeMcp, name).await
    }

    async fn project_mcp_call(
        &mut self,
        method: RpcMethod,
        name: &str,
    ) -> Result<koteli_protocol::McpApprovalResult, ClientError> {
        if !self.project_mcp_servers {
            return Err(ClientError::Daemon {
                code: Some(ProtocolErrorCode::MethodNotFound),
                message: "this kotelid cannot approve a project's MCP servers; upgrade it"
                    .to_owned(),
            });
        }
        let params = koteli_protocol::McpServerNameParams {
            name: name.to_owned(),
        };
        self.call(method, params).await
    }

    /// The extensions the daemon's turns get, each with its skills,
    /// servers, and state (`extension.list`, I-097 S3).
    ///
    /// WHY answered here for a daemon that does not list
    /// [`koteli_protocol::EXTENSIONS`]: as [`Self::session_fork`].
    pub async fn list_extensions(
        &mut self,
    ) -> Result<koteli_protocol::ExtensionListResult, ClientError> {
        if !self.extensions {
            return Err(ClientError::Daemon {
                code: Some(ProtocolErrorCode::MethodNotFound),
                message: "this kotelid cannot list extensions; upgrade it".to_owned(),
            });
        }
        self.call(RpcMethod::ListExtensions, serde_json::Value::Null)
            .await
    }

    /// The skills a turn here would find, and the ones skipped or hidden
    /// (`skills.list`, I-095 S3).
    pub async fn list_skills(&mut self) -> Result<koteli_protocol::SkillsListResult, ClientError> {
        self.call(RpcMethod::ListSkills, serde_json::Value::Null)
            .await
    }

    /// Remove item `number` of the taught memory, which must still read
    /// `text` (I-093 S3).
    pub async fn remove_memory(
        &mut self,
        number: u32,
        text: &str,
    ) -> Result<koteli_protocol::MemoryRemoveResult, ClientError> {
        self.call(
            RpcMethod::RemoveMemory,
            koteli_protocol::MemoryRemoveParams {
                number,
                text: text.to_owned(),
            },
        )
        .await
    }

    /// Run the coding task a peer signed `request` for (I-059 S2); answers
    /// when the task ends.
    pub async fn peer_run_task(
        &mut self,
        request: serde_json::Value,
    ) -> Result<koteli_protocol::PeerTaskResult, ClientError> {
        self.call(
            RpcMethod::PeerRunTask,
            koteli_protocol::PeerRunTaskParams { request },
        )
        .await
    }

    /// [`Self::peer_run_task`] with the idempotency key `key`: a resend
    /// with the same key runs the task once (I-059 S4a).
    pub async fn peer_run_task_keyed(
        &mut self,
        request: serde_json::Value,
        key: &str,
    ) -> Result<koteli_protocol::PeerTaskResult, ClientError> {
        let method = RpcMethod::PeerRunTask;
        self.ensure_link(DAEMON_ANSWER_TIMEOUT).await?;
        let request = RequestEnvelope::new(
            self.next_id(),
            method.to_string(),
            serde_json::to_value(koteli_protocol::PeerRunTaskParams { request })?,
        )
        .with_idempotency_key(key);
        let response = self.answer_to(&request).await?;
        connection::response_result(response, method)
    }

    /// Send a signed peer `request` as `method` and its raw answer (I-059 S3).
    pub async fn peer_call(
        &mut self,
        method: RpcMethod,
        request: serde_json::Value,
    ) -> Result<serde_json::Value, ClientError> {
        self.call(method, koteli_protocol::PeerRunTaskParams { request })
            .await
    }

    /// Read the task this daemon asked `params.peer` for (I-059 S3).
    pub async fn peer_task_of(
        &mut self,
        params: koteli_protocol::PeerReadParams,
    ) -> Result<koteli_protocol::TaskSummary, ClientError> {
        self.call(RpcMethod::PeerTaskOf, params).await
    }

    /// Read the journal `params.peer` keeps about this daemon's tasks (I-059 S3).
    pub async fn peer_events_of(
        &mut self,
        params: koteli_protocol::PeerReadParams,
    ) -> Result<koteli_protocol::PeerEventsResult, ClientError> {
        self.call(RpcMethod::PeerEventsOf, params).await
    }

    /// Ask the paired peer named in `params` to run its task (I-059 S2).
    pub async fn peer_delegate(
        &mut self,
        params: koteli_protocol::PeerDelegateParams,
    ) -> Result<koteli_protocol::PeerTaskResult, ClientError> {
        self.call(RpcMethod::PeerDelegate, params).await
    }

    /// Whether `token` is a grant the daemon's node issued and honors
    /// (I-058 S2).
    pub async fn verify_grant(
        &mut self,
        token: &str,
    ) -> Result<koteli_protocol::GrantVerifyResult, ClientError> {
        self.call(
            RpcMethod::GrantVerify,
            koteli_protocol::GrantVerifyParams {
                token: token.to_owned(),
            },
        )
        .await
    }

    /// Who each queued task waits on, and why (I-057 S4).
    pub async fn task_waits(&mut self) -> Result<koteli_protocol::TaskWaitsResult, ClientError> {
        self.call(RpcMethod::TaskWaits, serde_json::json!({})).await
    }

    /// The Semantic World's version and newest steps (I-055).
    pub async fn world_status(
        &mut self,
    ) -> Result<koteli_protocol::WorldStatusResult, ClientError> {
        self.call(RpcMethod::WorldStatus, serde_json::json!({}))
            .await
    }

    /// The entities of `target`'s file, an entity id or a path (I-055).
    pub async fn world_entity(
        &mut self,
        target: &str,
    ) -> Result<koteli_protocol::WorldEntityResult, ClientError> {
        self.call(
            RpcMethod::WorldEntity,
            koteli_protocol::WorldEntityParams {
                target: target.to_owned(),
            },
        )
        .await
    }

    /// The causes the world keeps behind `target`, an entity, file, or
    /// task, `depth` steps back (I-079).
    pub async fn world_why(
        &mut self,
        target: &str,
        depth: Option<usize>,
    ) -> Result<koteli_protocol::WorldWhyResult, ClientError> {
        self.call(
            RpcMethod::WorldWhy,
            koteli_protocol::WorldWhyParams {
                target: target.to_owned(),
                depth,
            },
        )
        .await
    }

    pub async fn workspace_open(
        &mut self,
        task_id: &TaskId,
    ) -> Result<WorkspaceOpenResult, ClientError> {
        self.call(
            RpcMethod::WorkspaceOpen,
            WorkspaceOpenParams {
                task_id: task_id.to_string(),
            },
        )
        .await
    }

    pub async fn workspace_call(
        &mut self,
        workspace_id: impl Into<String>,
        tool: impl Into<String>,
        arguments: serde_json::Value,
    ) -> Result<WorkspaceCallResult, ClientError> {
        self.call(
            RpcMethod::WorkspaceCall,
            WorkspaceCallParams {
                workspace_id: workspace_id.into(),
                tool: tool.into(),
                arguments,
            },
        )
        .await
    }

    pub async fn workspace_commit(
        &mut self,
        workspace_id: impl Into<String>,
    ) -> Result<(), ClientError> {
        let _: WorkspaceClosedResult = self
            .call(
                RpcMethod::WorkspaceCommit,
                WorkspaceIdParams {
                    workspace_id: workspace_id.into(),
                },
            )
            .await?;
        Ok(())
    }

    pub async fn workspace_rollback(
        &mut self,
        workspace_id: impl Into<String>,
    ) -> Result<(), ClientError> {
        let _: WorkspaceClosedResult = self
            .call(
                RpcMethod::WorkspaceRollback,
                WorkspaceIdParams {
                    workspace_id: workspace_id.into(),
                },
            )
            .await?;
        Ok(())
    }

    // Agent operations

    pub async fn list_agents(&mut self) -> Result<Vec<String>, ClientError> {
        self.call(RpcMethod::ListAgents, ()).await
    }

    pub async fn kill_agent(&mut self, agent_id: &AgentId) -> Result<(), ClientError> {
        let _: AgentKilledResult = self
            .call(
                RpcMethod::KillAgent,
                AgentIdParams {
                    agent_id: agent_id.to_string(),
                },
            )
            .await?;
        Ok(())
    }

    /// Asks, interrupts, or takes control of a running worker. The worker
    /// acts at its next boundary and reports through agent-node events.
    pub async fn steer_agent(
        &mut self,
        agent_id: &AgentId,
        steer: AgentSteer,
    ) -> Result<AgentSteeredResult, ClientError> {
        self.call(
            RpcMethod::AgentSteer,
            AgentSteerParams {
                agent_id: agent_id.to_string(),
                steer,
            },
        )
        .await
    }

    // Graph operations

    /// The daemon's agent graph: every card and session, and the event
    /// cursor to subscribe from to keep it current.
    pub async fn graph_snapshot(&mut self) -> Result<GraphSnapshotResult, ClientError> {
        self.call(RpcMethod::GraphSnapshot, ()).await
    }

    /// One agent of the graph with its whole timeline. With `min_cursor`, the
    /// daemon first waits briefly for its graph to reflect every event before
    /// that cursor; the detail's `next_cursor` says how far it got.
    pub async fn graph_node(
        &mut self,
        agent_id: &AgentId,
        min_cursor: Option<u64>,
    ) -> Result<GraphNodeDetail, ClientError> {
        self.call(
            RpcMethod::GraphNode,
            GraphNodeParams {
                id: agent_id.to_string(),
                min_cursor,
            },
        )
        .await
    }

    // Daemon operations

    pub async fn daemon_status(&mut self) -> Result<DaemonStatusResult, ClientError> {
        self.call(RpcMethod::DaemonStatus, ()).await
    }

    /// Issue a client token named `label` (ADR-0016); the daemon answers only
    /// a connection authenticated with its per-start token.
    pub async fn issue_client_token(
        &mut self,
        params: koteli_protocol::ClientTokenIssueParams,
    ) -> Result<koteli_protocol::ClientTokenIssueResult, ClientError> {
        self.call(RpcMethod::ClientTokenIssue, params).await
    }

    /// List the daemon's client tokens, never their secrets.
    pub async fn list_client_tokens(
        &mut self,
    ) -> Result<koteli_protocol::ClientTokenListResult, ClientError> {
        self.call(RpcMethod::ClientTokenList, serde_json::Value::Null)
            .await
    }

    /// Revoke the client token named `label`; its connections close.
    pub async fn revoke_client_token(
        &mut self,
        label: &str,
    ) -> Result<koteli_protocol::ClientTokenRevokeResult, ClientError> {
        self.call(
            RpcMethod::ClientTokenRevoke,
            koteli_protocol::ClientTokenRevokeParams {
                label: label.to_owned(),
            },
        )
        .await
    }

    pub async fn get_agent_profiles(
        &mut self,
    ) -> Result<HashMap<String, AgentProfileEntry>, ClientError> {
        self.call(RpcMethod::GetAgentProfiles, ()).await
    }

    // Chat operations

    pub async fn chat_completion(
        &mut self,
        params: ChatCompletionParams,
    ) -> Result<ChatCompletionResult, ClientError> {
        self.call(RpcMethod::ChatCompletion, params).await
    }

    pub async fn chat_completion_stream(
        &mut self,
        params: ChatCompletionParams,
        stream_tx: tokio::sync::mpsc::Sender<ChatStreamDelta>,
    ) -> Result<ChatCompletionResult, ClientError> {
        self.ensure_link(DAEMON_ANSWER_TIMEOUT).await?;
        let request_id = self.next_id();
        let request = RequestEnvelope::new(
            request_id,
            RpcMethod::ChatCompletionStream.to_string(),
            serde_json::to_value(params)?,
        );
        self.answered = None;
        connection::send_frame(&mut self.stream, &request).await?;

        loop {
            let Some(value) = connection::recv_frame(&mut self.stream).await? else {
                return Err(ClientError::ConnectionClosed);
            };

            if value.get("request_id").is_some() {
                let delta = serde_json::from_value::<ChatCompletionDelta>(value).map_err(|_| {
                    ProtocolViolation::UnexpectedFrame {
                        expected: "chat delta or final response",
                    }
                })?;
                if delta.request_id != request_id {
                    return Err(ProtocolViolation::ChatDeltaIdMismatch {
                        expected: request_id,
                        received: delta.request_id,
                    }
                    .into());
                }
                // A closed presentation receiver does not change the RPC
                // result; continue draining the connection to its final frame.
                let _ = stream_tx
                    .send(ChatStreamDelta {
                        reasoning: delta.reasoning,
                        content: delta.content,
                        retry: delta.retry,
                    })
                    .await;
                continue;
            }

            let response = connection::decode_response(value, request_id)?;
            self.answered = Some(Instant::now());
            return connection::response_result(response, RpcMethod::ChatCompletionStream);
        }
    }

    /// Start a daemon-owned streaming session. Provider execution is not
    /// coupled to this client's connection after the acknowledgement.
    pub async fn chat_session_start(
        &mut self,
        params: ChatCompletionParams,
    ) -> Result<ChatSessionStartResult, ClientError> {
        self.call(RpcMethod::ChatSessionStart, params).await
    }

    /// Start a daemon-run agent turn.
    ///
    /// The daemon owns the tool loop and executes tools against
    /// `params.root`, so the turn continues after this client exits. Attach to
    /// the returned session to observe it.
    pub async fn chat_agent_start(
        &mut self,
        params: ChatAgentStartParams,
    ) -> Result<ChatSessionStartResult, ClientError> {
        self.call_session(RpcMethod::ChatAgentStart, params).await
    }

    /// Read one page of a session's conversation (ADR-0015).
    pub async fn session_messages(
        &mut self,
        params: SessionMessagesParams,
    ) -> Result<SessionMessagesResult, ClientError> {
        self.call_session(RpcMethod::ConversationGet, params).await
    }

    /// List the sessions the daemon keeps for its project, most recently
    /// updated first.
    pub async fn session_list(&mut self) -> Result<SessionListResult, ClientError> {
        self.call_session(RpcMethod::ConversationList, serde_json::Value::Null)
            .await
    }

    /// Retitle a stored session; a blank title clears it.
    pub async fn session_rename(
        &mut self,
        session_id: &str,
        title: &str,
    ) -> Result<SessionSummary, ClientError> {
        let params = SessionRenameParams {
            session_id: session_id.to_owned(),
            title: title.to_owned(),
        };
        self.call_session(RpcMethod::ConversationRename, params)
            .await
    }

    /// Set a stored session's standing permissions; `false` revokes an
    /// "allow for this session", so the next destructive tool call asks.
    pub async fn session_permissions(
        &mut self,
        session_id: &str,
        destructive_allowed: bool,
    ) -> Result<SessionSummary, ClientError> {
        let params = SessionPermissionsParams {
            session_id: session_id.to_owned(),
            destructive_allowed,
        };
        self.call_session(RpcMethod::ConversationPermissions, params)
            .await
    }

    /// Delete a stored session; `deleted` is `false` when the daemon kept
    /// none. Refused while one of its turns runs.
    pub async fn session_delete(
        &mut self,
        session_id: &str,
    ) -> Result<SessionDeletedResult, ClientError> {
        let params = SessionIdParams {
            session_id: session_id.to_owned(),
        };
        self.call_session(RpcMethod::ConversationDelete, params)
            .await
    }

    /// Copy a stored session into a new one (`session.fork`, I-094) and
    /// return the new session's summary; send its first turn with
    /// [`Self::session_send`]. `title` absent or blank: the source's, marked
    /// as a fork.
    ///
    /// WHY answered here for a daemon that does not list
    /// [`koteli_protocol::SESSION_FORK`]: a client uses a feature only when
    /// it is listed, and its callers then meet the refusal an older daemon
    /// gives an unknown method, as for every other newer method.
    pub async fn session_fork(
        &mut self,
        session_id: &str,
        title: Option<String>,
    ) -> Result<SessionSummary, ClientError> {
        if !self.session_fork {
            return Err(ClientError::Daemon {
                code: Some(ProtocolErrorCode::MethodNotFound),
                message: "this kotelid cannot fork a session; upgrade it".to_owned(),
            });
        }
        let params = koteli_protocol::SessionForkParams {
            session_id: session_id.to_owned(),
            title,
        };
        self.call(RpcMethod::SessionFork, params).await
    }

    /// Ask `params.question` aside of a stored session
    /// (`session.side_question`, I-094): the answer's text goes to
    /// `stream_tx` as it is made, and the whole answer is returned. Nothing
    /// of it is stored in the session.
    ///
    /// WHY answered here for a daemon that does not list
    /// [`koteli_protocol::SIDE_QUESTIONS`]: as [`Self::session_fork`].
    pub async fn session_side_question(
        &mut self,
        params: koteli_protocol::SessionSideQuestionParams,
        stream_tx: tokio::sync::mpsc::Sender<ChatStreamDelta>,
    ) -> Result<koteli_protocol::SessionSideQuestionResult, ClientError> {
        if !self.side_questions {
            return Err(ClientError::Daemon {
                code: Some(ProtocolErrorCode::MethodNotFound),
                message: "this kotelid cannot answer a side question; upgrade it".to_owned(),
            });
        }
        self.ensure_link(DAEMON_ANSWER_TIMEOUT).await?;
        let request_id = self.next_id();
        let request = RequestEnvelope::new(
            request_id,
            RpcMethod::SessionSideQuestion.to_string(),
            serde_json::to_value(params)?,
        );
        self.answered = None;
        connection::send_frame(&mut self.stream, &request).await?;
        loop {
            let Some(value) = connection::recv_frame(&mut self.stream).await? else {
                return Err(ClientError::ConnectionClosed);
            };
            if value.get("request_id").is_some() {
                let delta = serde_json::from_value::<ChatCompletionDelta>(value).map_err(|_| {
                    ProtocolViolation::UnexpectedFrame {
                        expected: "side answer delta or final response",
                    }
                })?;
                if delta.request_id != request_id {
                    return Err(ProtocolViolation::ChatDeltaIdMismatch {
                        expected: request_id,
                        received: delta.request_id,
                    }
                    .into());
                }
                // A closed presentation receiver does not change the answer;
                // the connection is drained to its final frame.
                let _ = stream_tx
                    .send(ChatStreamDelta {
                        reasoning: delta.reasoning,
                        content: delta.content,
                        retry: delta.retry,
                    })
                    .await;
                continue;
            }
            let response = connection::decode_response(value, request_id)?;
            self.answered = Some(Instant::now());
            return connection::response_result(response, RpcMethod::SessionSideQuestion);
        }
    }

    /// Run a turn on a stored session with only its new messages; the daemon
    /// supplies the history (ADR-0015). Attach to the returned run to
    /// follow it.
    pub async fn session_send(
        &mut self,
        params: SessionSendParams,
    ) -> Result<ChatSessionStartResult, ClientError> {
        self.call_session(RpcMethod::ConversationSend, params).await
    }

    /// Send a message into a session's running turn (`session.steer`): a
    /// task the turn delegated takes it first, as a sent message; otherwise
    /// it joins the turn before its next model call. A conflict when no turn
    /// runs, which then never starts one.
    ///
    /// [`koteli_protocol::TURN_STEERING`]: as [`Self::session_fork`].
    pub async fn session_steer(
        &mut self,
        params: koteli_protocol::SessionSteerParams,
    ) -> Result<koteli_protocol::SessionSteerResult, ClientError> {
        if !self.turn_steering {
            return Err(ClientError::Daemon {
                code: Some(ProtocolErrorCode::MethodNotFound),
                message: "this kotelid cannot send into a running turn; upgrade it".to_owned(),
            });
        }
        self.call(RpcMethod::SessionSteer, params).await
    }

    /// Summarize a stored session's older turns into one message.
    pub async fn session_compact(
        &mut self,
        params: SessionCompactParams,
    ) -> Result<SessionCompactResult, ClientError> {
        self.call_session(RpcMethod::ConversationCompact, params)
            .await
    }

    /// Read a session's whole conversation, page by page.
    ///
    /// WHY the last page's summary: a turn that ends between two pages
    /// rewrites the record, and the newest summary describes what was read
    /// last. The pages may then mix two versions; a caller that needs one
    /// version compares `summary.message_count` with the messages it got.
    pub async fn session_read_all(
        &mut self,
        session_id: &str,
    ) -> Result<SessionMessagesResult, ClientError> {
        let mut page = self
            .session_messages(SessionMessagesParams {
                session_id: session_id.to_owned(),
                offset: 0,
                limit: None,
            })
            .await?;
        let mut messages = std::mem::take(&mut page.messages);
        loop {
            let read = u64::try_from(messages.len()).unwrap_or(u64::MAX);
            if read >= page.summary.message_count {
                break;
            }
            let next = self
                .session_messages(SessionMessagesParams {
                    session_id: session_id.to_owned(),
                    offset: read,
                    limit: None,
                })
                .await?;
            // WHY stop on an empty page: the conversation shrank (a client
            // imported a shorter one) and there is nothing past `read`.
            if next.messages.is_empty() {
                page = next;
                break;
            }
            messages.extend(next.messages.iter().cloned());
            page = next;
        }
        page.messages = messages;
        page.offset = 0;
        Ok(page)
    }

    /// [`Self::session_messages`] by its name before 2026-12.
    #[deprecated(
        note = "renamed to session_messages; removed after the session namespace migration release"
    )]
    pub async fn conversation_get(
        &mut self,
        params: SessionMessagesParams,
    ) -> Result<SessionMessagesResult, ClientError> {
        self.session_messages(params).await
    }

    /// [`Self::session_list`] by its name before 2026-12.
    #[deprecated(
        note = "renamed to session_list; removed after the session namespace migration release"
    )]
    pub async fn conversation_list(&mut self) -> Result<SessionListResult, ClientError> {
        self.session_list().await
    }

    /// [`Self::session_rename`] by its name before 2026-12.
    #[deprecated(
        note = "renamed to session_rename; removed after the session namespace migration release"
    )]
    pub async fn conversation_rename(
        &mut self,
        session_id: &str,
        title: &str,
    ) -> Result<SessionSummary, ClientError> {
        self.session_rename(session_id, title).await
    }

    /// [`Self::session_permissions`] by its name before 2026-12.
    #[deprecated(
        note = "renamed to session_permissions; removed after the session namespace migration release"
    )]
    pub async fn conversation_permissions(
        &mut self,
        session_id: &str,
        destructive_allowed: bool,
    ) -> Result<SessionSummary, ClientError> {
        self.session_permissions(session_id, destructive_allowed)
            .await
    }

    /// [`Self::session_delete`] by its name before 2026-12.
    #[deprecated(
        note = "renamed to session_delete; removed after the session namespace migration release"
    )]
    pub async fn conversation_delete(
        &mut self,
        session_id: &str,
    ) -> Result<SessionDeletedResult, ClientError> {
        self.session_delete(session_id).await
    }

    /// [`Self::session_send`] by its name before 2026-12.
    #[deprecated(
        note = "renamed to session_send; removed after the session namespace migration release"
    )]
    pub async fn conversation_send(
        &mut self,
        params: SessionSendParams,
    ) -> Result<ChatSessionStartResult, ClientError> {
        self.session_send(params).await
    }

    /// [`Self::session_compact`] by its name before 2026-12.
    #[deprecated(
        note = "renamed to session_compact; removed after the session namespace migration release"
    )]
    pub async fn conversation_compact(
        &mut self,
        params: SessionCompactParams,
    ) -> Result<SessionCompactResult, ClientError> {
        self.session_compact(params).await
    }

    /// [`Self::session_read_all`] by its name before 2026-12.
    #[deprecated(
        note = "renamed to session_read_all; removed after the session namespace migration release"
    )]
    pub async fn conversation_read_all(
        &mut self,
        session_id: &str,
    ) -> Result<SessionMessagesResult, ClientError> {
        self.session_read_all(session_id).await
    }

    /// Answer one confirmation request raised by a daemon agent turn.
    ///
    /// A `delivered: false` result means the turn stopped waiting — it expired
    /// or another client answered first — not that the request was malformed.
    pub async fn chat_agent_confirm(
        &mut self,
        session_id: impl Into<String>,
        confirmation_id: impl Into<String>,
        action: ChatConfirmationAction,
    ) -> Result<ChatAgentConfirmResult, ClientError> {
        self.call_session(
            RpcMethod::ChatAgentConfirm,
            ChatAgentConfirmParams {
                session_id: session_id.into(),
                confirmation_id: confirmation_id.into(),
                action,
            },
        )
        .await
    }

    /// Deliver one line of input to a running interactive `bash` call.
    pub async fn chat_agent_input(
        &mut self,
        session_id: impl Into<String>,
        call_id: impl Into<String>,
        input: impl Into<String>,
    ) -> Result<ChatAgentInputResult, ClientError> {
        self.call_session(
            RpcMethod::ChatAgentInput,
            ChatAgentInputParams {
                conversation_id: session_id.into(),
                call_id: call_id.into(),
                input: input.into(),
            },
        )
        .await
    }

    /// Take back the file changes of `session_id`, the conversation's newest
    /// turn that left any. A `Conflict` error means a turn is running, a
    /// later turn must be undone first, or a file changed since the turn.
    pub async fn chat_agent_undo(
        &mut self,
        conversation_id: impl Into<String>,
        session_id: impl Into<String>,
    ) -> Result<ChatAgentUndoResult, ClientError> {
        self.call_session(
            RpcMethod::ChatAgentUndo,
            ChatAgentUndoParams {
                conversation_id: conversation_id.into(),
                session_id: session_id.into(),
            },
        )
        .await
    }

    /// Inspect retained state for a running or recently completed session.
    pub async fn chat_session_get(
        &mut self,
        session_id: impl Into<String>,
    ) -> Result<ChatSessionResult, ClientError> {
        self.call_session(
            RpcMethod::ChatSessionGet,
            ChatSessionIdParams {
                session_id: session_id.into(),
            },
        )
        .await
    }

    /// Resolve the newest provider stream for a persisted conversation.
    pub async fn chat_session_resolve(
        &mut self,
        conversation_id: impl Into<String>,
    ) -> Result<ChatSessionResolveResult, ClientError> {
        self.call_session(
            RpcMethod::ChatSessionResolve,
            ChatSessionResolveParams {
                conversation_id: conversation_id.into(),
            },
        )
        .await
    }

    /// Attach to a daemon-owned chat stream on an independent connection,
    /// discarding sequence metadata for callers that only render deltas.
    pub async fn chat_session_attach(
        &self,
        session_id: impl Into<String>,
        cursor: u64,
        stream_tx: tokio::sync::mpsc::Sender<ChatStreamDelta>,
    ) -> Result<ChatCompletionResult, ClientError> {
        let (sequenced_tx, mut sequenced_rx) =
            tokio::sync::mpsc::channel(CHAT_SESSION_CHANNEL_CAPACITY);
        let attach = self.chat_session_attach_sequenced(session_id, cursor, sequenced_tx);
        let forward = async move {
            while let Some(delta) = sequenced_rx.recv().await {
                let _ = stream_tx
                    .send(ChatStreamDelta {
                        reasoning: delta.reasoning,
                        content: delta.content,
                        retry: delta.retry,
                    })
                    .await;
            }
        };
        let (result, ()) = tokio::join!(attach, forward);
        result
    }

    /// Attach while retaining sequence cursors for reconnect and handoff.
    ///
    /// `cursor` is the first delta the caller still needs. Reattach with the
    /// last delivered cursor plus one to avoid duplicate output.
    pub async fn chat_session_attach_sequenced(
        &self,
        session_id: impl Into<String>,
        cursor: u64,
        stream_tx: tokio::sync::mpsc::Sender<koteli_protocol::ChatSessionDelta>,
    ) -> Result<ChatCompletionResult, ClientError> {
        self.chat_session_attach_with_events(session_id, cursor, &[], stream_tx)
            .await
    }

    /// [`Self::chat_session_attach_sequenced`], asking for the newer events
    /// named in `events` (`koteli_protocol::EVENT_USER_MESSAGE`,
    /// `koteli_protocol::EVENT_PROMPT_RESOLVED`). An older daemon ignores the
    /// list and sends neither.
    pub async fn chat_session_attach_with_events(
        &self,
        session_id: impl Into<String>,
        cursor: u64,
        events: &[&str],
        stream_tx: tokio::sync::mpsc::Sender<koteli_protocol::ChatSessionDelta>,
    ) -> Result<ChatCompletionResult, ClientError> {
        let session_id = session_id.into();
        let request_id = 1;
        let mut stream = open_stream(&self.endpoint, DAEMON_ANSWER_TIMEOUT).await?;
        let mut events: Vec<String> = events.iter().map(|name| (*name).to_owned()).collect();
        // WHY asked only of a daemon that lists them: with none coming, a
        // quiet turn would read as a silent link (I-092, D37).
        let silence = self.heartbeats.then(|| {
            events.push(koteli_protocol::EVENT_HEARTBEAT.to_owned());
            std::time::Duration::from_secs(3 * koteli_protocol::HEARTBEAT_INTERVAL_SECS)
        });
        let params = serde_json::to_value(ChatSessionAttachParams {
            session_id: session_id.clone(),
            cursor: Some(cursor),
            events,
        })?;
        // WHY the run is still `session_id` here: this call takes the run id
        // `chat_agent.start` returned; `session.attach` names it `run_id`.
        let session_spelling = self
            .session_methods
            .then(|| {
                koteli_protocol::session_wire::request_from_legacy(
                    RpcMethod::ChatSessionAttach,
                    params.clone(),
                )
            })
            .flatten();
        let (method, params) = session_spelling.unwrap_or((RpcMethod::ChatSessionAttach, params));
        let request = RequestEnvelope::new(request_id, method.to_string(), params);
        connection::send_frame(&mut stream, &request).await?;
        let mut next_cursor = cursor;

        loop {
            let received = match silence {
                Some(limit) => tokio::time::timeout(limit, connection::recv_frame(&mut stream))
                    .await
                    .map_err(|_| no_word_for(limit))?,
                None => connection::recv_frame(&mut stream).await,
            };
            let Some(value) = received? else {
                return Err(ClientError::ConnectionClosed);
            };
            if koteli_protocol::ChatSessionHeartbeatFrame::is_heartbeat(&value) {
                continue;
            }
            if value.get("session_id").is_some() || value.get("run_id").is_some() {
                let value = koteli_protocol::session_wire::delta_frame_to_legacy(value);
                let frame =
                    serde_json::from_value::<ChatSessionDeltaFrame>(value).map_err(|_| {
                        ProtocolViolation::UnexpectedFrame {
                            expected: "chat session delta or final response",
                        }
                    })?;
                if frame.request_id != request_id {
                    return Err(ProtocolViolation::ChatDeltaIdMismatch {
                        expected: request_id,
                        received: frame.request_id,
                    }
                    .into());
                }
                if frame.delta.session_id != session_id {
                    return Err(ProtocolViolation::ChatSessionIdMismatch {
                        expected: session_id,
                        received: frame.delta.session_id,
                    }
                    .into());
                }
                if frame.delta.cursor != next_cursor {
                    return Err(ProtocolViolation::ChatSessionCursorMismatch {
                        expected: next_cursor,
                        received: frame.delta.cursor,
                    }
                    .into());
                }
                next_cursor = next_cursor.saturating_add(1);
                let _ = stream_tx.send(frame.delta).await;
                continue;
            }

            let response = connection::decode_response(value, request_id)?;
            return connection::response_result(response, method);
        }
    }

    /// Cancel a daemon-owned chat session by its persisted conversation id.
    pub async fn chat_session_cancel(
        &mut self,
        conversation_id: impl Into<String>,
    ) -> Result<ChatSessionCancelledResult, ClientError> {
        self.call_session(
            RpcMethod::ChatSessionCancel,
            ChatSessionCancelParams {
                conversation_id: conversation_id.into(),
            },
        )
        .await
    }

    // Event subscriptions

    /// Subscribe to live events on a dedicated connection.
    pub async fn subscribe_events(
        &self,
        filter: SubscribeFilter,
    ) -> Result<EventStream, ClientError> {
        self.subscribe_events_from(filter, None).await
    }

    /// Subscribe from the cursor of the next event the caller needs.
    pub async fn subscribe_events_from(
        &self,
        filter: SubscribeFilter,
        cursor: Option<u64>,
    ) -> Result<EventStream, ClientError> {
        Self::open_subscription(&self.endpoint, filter, cursor).await
    }

    /// Resume an ordinary disconnected stream or a post-resynchronization
    /// checkpoint on this client's endpoint.
    pub async fn resume_events(
        &self,
        checkpoint: SubscriptionCheckpoint,
    ) -> Result<EventStream, ClientError> {
        Self::open_subscription(
            &self.endpoint,
            checkpoint.filter,
            Some(checkpoint.next_cursor),
        )
        .await
    }

    pub(crate) async fn open_subscription(
        endpoint: &DaemonEndpoint,
        filter: SubscribeFilter,
        cursor: Option<u64>,
    ) -> Result<EventStream, ClientError> {
        discovery::validate_endpoint(endpoint)?;
        let authority = endpoint.authority();
        let handshake = async {
            let mut stream = open_socket(endpoint).await?;
            let mut params = SubscribeParams::new(filter.clone());
            params.cursor = cursor;
            let request = RequestEnvelope::new(
                1,
                RpcMethod::Subscribe.to_string(),
                serde_json::to_value(params)?,
            );
            let response = connection::request(&mut stream, &request).await?;
            let result: SubscribeResult =
                connection::response_result(response, RpcMethod::Subscribe)?;
            Ok(EventStream::new(
                stream,
                result.subscription_id,
                result.start_cursor,
                filter,
                endpoint.clone(),
            ))
        };

        tokio::time::timeout(DAEMON_ANSWER_TIMEOUT, handshake)
            .await
            .map_err(|_| {
                ClientError::DaemonNotFound(format!(
                    "{authority}: subscription handshake timed out after \
                     {DAEMON_ANSWER_TIMEOUT:?}"
                ))
            })?
    }
}

/// [`open_socket`] for a stream that has no other limit, within `limit`.
///
/// WHY an [`ClientError::Io`]: the daemon answered this client just before,
/// so no answer now is the link, and every client reconnects on this kind.
async fn open_stream(endpoint: &DaemonEndpoint, limit: Duration) -> Result<Transport, ClientError> {
    tokio::time::timeout(limit, open_socket(endpoint))
        .await
        .map_err(|_| no_word_for(limit))?
}

/// The daemon said nothing for `limit` on a connection that should have.
fn no_word_for(limit: Duration) -> ClientError {
    ClientError::Io(std::io::Error::new(
        std::io::ErrorKind::TimedOut,
        format!("no word from the daemon for {limit:?}"),
    ))
}

/// Open a socket to `endpoint` and authenticate it.
///
/// WHY every socket: the daemon authenticates connections, not clients, and
/// requests, subscriptions, and chat streams each use their own.
async fn open_socket(endpoint: &DaemonEndpoint) -> Result<Transport, ClientError> {
    let authority = endpoint.authority();
    let connect = TcpStream::connect(&authority);
    let connected = if crate::remotes::is_loopback(&endpoint.host) {
        tokio::time::timeout(LOCAL_CONNECT_TIMEOUT, connect)
            .await
            .map_err(|_| {
                ClientError::ConnectionRefused(format!(
                    "{authority}: no connection within {LOCAL_CONNECT_TIMEOUT:?}"
                ))
            })?
    } else {
        connect.await
    };
    let stream = connected
        .map_err(|error| ClientError::ConnectionRefused(format!("{authority}: {error}")))?;
    // WHY TLS only with a fingerprint: a remote stored with one is reached
    // over the daemon's TLS listener; every other endpoint is loopback.
    let mut stream = match &endpoint.tls_fingerprint {
        Some(fingerprint) => Transport::tls(stream, &endpoint.host, fingerprint).await?,
        None => Transport::Plain(stream),
    };
    let token = match &endpoint.auth_token {
        Some(token) => Some(token.clone()),
        None => discovery::read_auth_token(endpoint.port),
    };
    // WHY go on without one: the daemon then refuses with a message naming
    // the token file, which says more than a client-side guess could.
    if let Some(token) = token {
        authenticate(&mut stream, &token)
            .await
            .map_err(|error| refused_by(&authority, error))?;
    }
    Ok(stream)
}

/// `error` as the daemon at `authority` refusing this client, when it
/// answered with a refusal (I-101 M3).
fn refused_by(authority: &str, error: ClientError) -> ClientError {
    match error {
        ClientError::Daemon {
            code: Some(ProtocolErrorCode::PermissionDenied),
            message,
        } => ClientError::Refused {
            authority: authority.to_owned(),
            reason: message,
        },
        error => error,
    }
}

async fn authenticate(stream: &mut Transport, token: &ClientToken) -> Result<(), ClientError> {
    let request = RequestEnvelope::new(
        0,
        RpcMethod::Authenticate.to_string(),
        serde_json::to_value(AuthenticateParams {
            token: token.as_str().to_owned(),
        })?,
    );
    let response = connection::request(stream, &request).await?;
    if response.error_code == Some(ProtocolErrorCode::MethodNotFound) {
        return Err(ClientError::Daemon {
            code: response.error_code,
            message: "the daemon does not support client authentication; upgrade kotelid".into(),
        });
    }
    let _: AuthenticateResult = connection::response_result(response, RpcMethod::Authenticate)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use koteli_protocol::{
        ChatCompletionParams, ChatCompletionResult, ChatSessionCancelParams, ChatSessionDelta,
        ChatSessionDeltaFrame, ChatStreamDelta, LlmRequestContext, ResponseEnvelope, RpcMethod,
    };
    use tokio::net::TcpListener;

    use super::*;

    fn test_dir(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "koteli-client-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ))
    }

    /// Put an endpoint record on disk; the daemon owns real publication.
    fn stage_endpoint(path: &Path, endpoint: &DaemonEndpoint) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, serde_json::to_vec_pretty(endpoint).unwrap()).unwrap();
    }

    fn status_result() -> serde_json::Value {
        serde_json::json!({
            "running_tasks": 0,
            "queued_tasks": 0,
            "total_events": 0,
            "uptime_secs": 0
        })
    }

    fn persisted_endpoint(host: &str, port: u16, instance_id: &str) -> DaemonEndpoint {
        let mut endpoint = DaemonEndpoint::new(host, port);
        endpoint.pid = u32::from(port);
        endpoint.version = "test".into();
        endpoint.instance_id = Some(instance_id.into());
        endpoint.started_at_unix_ms = Some(u64::from(port));
        endpoint
    }

    async fn receive_request(stream: &mut TcpStream) -> RequestEnvelope {
        serde_json::from_value(connection::recv_frame(stream).await.unwrap().unwrap()).unwrap()
    }

    async fn send_status(stream: &mut TcpStream) {
        let request = receive_request(stream).await;
        assert_eq!(request.method, RpcMethod::DaemonStatus.as_str());
        connection::send_frame(stream, &ResponseEnvelope::ok(request.id, status_result()))
            .await
            .unwrap();
    }

    /// A fake daemon that lists `session_methods` when `speaks_session`; it
    /// answers a list, an undo, and an attach in the spelling it was asked
    /// in, and reports each method it was asked.
    async fn session_daemon(
        speaks_session: bool,
    ) -> (
        DaemonEndpoint,
        tokio::sync::mpsc::Receiver<(String, serde_json::Value)>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = DaemonEndpoint::new("127.0.0.1", listener.local_addr().unwrap().port());
        let (seen_tx, seen_rx) = tokio::sync::mpsc::channel(8);
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let seen_tx = seen_tx.clone();
                tokio::spawn(async move {
                    while let Ok(Some(value)) = connection::recv_frame(&mut stream).await {
                        let request: RequestEnvelope = serde_json::from_value(value).unwrap();
                        let method = request.method.clone();
                        if method == RpcMethod::DaemonStatus.as_str() {
                            let mut status = status_result();
                            if speaks_session {
                                status["features"] = serde_json::json!(["session_methods"]);
                            }
                            connection::send_frame(
                                &mut stream,
                                &ResponseEnvelope::ok(request.id, status),
                            )
                            .await
                            .unwrap();
                            continue;
                        }
                        seen_tx
                            .send((method.clone(), request.params.clone()))
                            .await
                            .unwrap();
                        let (id_key, list_key, run_key) = if method.starts_with("session.") {
                            ("session_id", "sessions", "run_id")
                        } else {
                            ("conversation_id", "conversations", "session_id")
                        };
                        let result = match method.as_str() {
                            "session.list" | "conversation.list" => serde_json::json!({
                                list_key: [{id_key: "s1", "created_at": "", "updated_at": "",
                                    "message_count": 1}]
                            }),
                            "session.attach" | "chat_session.attach" => {
                                let frame = serde_json::json!({
                                    "request_id": request.id, run_key: "r1", "cursor": 0,
                                    "content": "hi"
                                });
                                connection::send_frame(&mut stream, &frame).await.unwrap();
                                serde_json::to_value(ChatCompletionResult {
                                    content: "hi".into(),
                                    reasoning: String::new(),
                                    reasoning_signature: None,
                                    provider_state: None,
                                    tool_calls: Vec::new(),
                                    token_usage: 0,
                                    telemetry: None,
                                })
                                .unwrap()
                            }
                            _ => serde_json::json!({"reverted": []}),
                        };
                        connection::send_frame(
                            &mut stream,
                            &ResponseEnvelope::ok(request.id, result),
                        )
                        .await
                        .unwrap();
                    }
                });
            }
        });
        (endpoint, seen_rx)
    }

    /// A fake daemon listing `features`, which answers `session.fork` with
    /// a new session and reports each method it was asked besides its status.
    async fn fork_daemon(
        features: &'static [&'static str],
    ) -> (
        DaemonEndpoint,
        tokio::sync::mpsc::Receiver<(String, serde_json::Value)>,
    ) {
        answering_daemon(
            features,
            serde_json::json!({"session_id": "s2", "title": "Parser (fork)",
                "created_at": "", "updated_at": "", "message_count": 2}),
        )
        .await
    }

    /// A fake daemon listing `features`, which answers every method but its
    /// status with `answer` and reports each one it was asked.
    async fn answering_daemon(
        features: &'static [&'static str],
        answer: serde_json::Value,
    ) -> (
        DaemonEndpoint,
        tokio::sync::mpsc::Receiver<(String, serde_json::Value)>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = DaemonEndpoint::new("127.0.0.1", listener.local_addr().unwrap().port());
        let (seen_tx, seen_rx) = tokio::sync::mpsc::channel(8);
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            while let Ok(Some(value)) = connection::recv_frame(&mut stream).await {
                let request: RequestEnvelope = serde_json::from_value(value).unwrap();
                let result = if request.method == RpcMethod::DaemonStatus.as_str() {
                    let mut status = status_result();
                    status["features"] = serde_json::json!(features);
                    status
                } else {
                    seen_tx
                        .send((request.method.clone(), request.params.clone()))
                        .await
                        .unwrap();
                    answer.clone()
                };
                connection::send_frame(&mut stream, &ResponseEnvelope::ok(request.id, result))
                    .await
                    .unwrap();
            }
        });
        (endpoint, seen_rx)
    }

    /// A fake daemon that refuses every request, as a daemon refuses a
    /// client without its token.
    async fn refusing_daemon() -> DaemonEndpoint {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = DaemonEndpoint::new("127.0.0.1", listener.local_addr().unwrap().port());
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                tokio::spawn(async move {
                    while let Ok(Some(value)) = connection::recv_frame(&mut stream).await {
                        let request: RequestEnvelope = serde_json::from_value(value).unwrap();
                        let refused = ResponseEnvelope::coded_err(
                            request.id,
                            ProtocolErrorCode::PermissionDenied,
                            "authentication required",
                        );
                        connection::send_frame(&mut stream, &refused).await.unwrap();
                    }
                });
            }
        });
        endpoint
    }

    /// I-101 M3: a daemon that answers and refuses this client is named as
    /// refusing it, by discovery too, never as a daemon not found.
    #[tokio::test]
    async fn a_daemon_that_refuses_this_client_is_named_as_refusing() {
        let endpoint = refusing_daemon().await;
        let authority = endpoint.authority();
        let found = DaemonClient::connect_candidates(vec![DiscoveredDaemon {
            endpoint: endpoint.clone(),
            source: crate::discovery::DiscoverySource::Default,
        }])
        .await
        .err()
        .expect("refused")
        .to_string();
        assert_eq!(
            found,
            format!("{authority} refused this client: authentication required")
        );
        let direct = DaemonClient::connect_endpoint(endpoint.clone())
            .await
            .err()
            .expect("refused")
            .to_string();
        assert_eq!(direct, found);
        // A token the daemon refuses reads the same: it answered, and said no.
        let mut with_token = endpoint;
        with_token.auth_token = Some(koteli_protocol::ClientToken::new("koteli_ct_wrong"));
        let token = DaemonClient::connect_endpoint(with_token)
            .await
            .err()
            .expect("refused")
            .to_string();
        assert_eq!(token, found);
    }

    /// I-101 M3: the line every client shows for a refusal names it and how
    /// to get a token the daemon takes; anything else stays a daemon not
    /// reachable.
    #[test]
    fn a_refusal_says_how_to_get_a_token() {
        let refused = ClientError::Refused {
            authority: "127.0.0.1:42137".into(),
            reason: "authentication required".into(),
        };
        assert_eq!(
            refused.connect_failure(None),
            "a daemon answered at 127.0.0.1:42137 but refused this client: authentication \
             required; run koteli from the home that started it, or pair with it \
             (`koteli-cli pair` there, then `koteli-cli remote add` here)"
        );
        let remote = refused.connect_failure(Some("home"));
        assert!(
            remote.starts_with(
                "remote daemon `home` at 127.0.0.1:42137 refused this client: \
                 authentication required; "
            ) && remote.contains("`koteli-cli pair` on its machine"),
            "{remote}"
        );
        let unreachable =
            ClientError::ConnectionRefused("127.0.0.1:9: refused".into()).connect_failure(None);
        assert!(
            unreachable.starts_with("daemon not reachable: ")
                && unreachable.ends_with("start `kotelid` and retry"),
            "{unreachable}"
        );
    }

    /// I-101 M2: a client keeps whether its daemon runs coding tasks; an
    /// older daemon, which does not say, reads as not saying.
    #[tokio::test]
    async fn a_client_keeps_whether_its_daemon_runs_coding_tasks() {
        for said in [Some(false), Some(true), None] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let endpoint = DaemonEndpoint::new("127.0.0.1", listener.local_addr().unwrap().port());
            tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                let request = receive_request(&mut stream).await;
                let mut status = status_result();
                if let Some(said) = said {
                    status["coding_tasks"] = serde_json::json!(said);
                }
                connection::send_frame(&mut stream, &ResponseEnvelope::ok(request.id, status))
                    .await
                    .unwrap();
            });
            let client = DaemonClient::connect_endpoint(endpoint).await.unwrap();
            assert_eq!(client.runs_coding_tasks(), said);
        }
    }

    /// A daemon that lists `turn_steering` is asked by `session.steer`, and
    /// says what took the message.
    #[tokio::test]
    async fn a_daemon_that_steers_is_asked_to() {
        let (endpoint, mut seen) = answering_daemon(
            &["session_methods", "turn_steering"],
            serde_json::json!({"joined": "turn"}),
        )
        .await;
        let mut client = DaemonClient::connect_endpoint(endpoint).await.unwrap();
        assert!(client.turn_steering());

        let joined = client
            .session_steer(koteli_protocol::SessionSteerParams {
                session_id: "s1".into(),
                id: "steer-1".into(),
                messages: vec![koteli_protocol::ChatMessage::user("use the other file")],
            })
            .await
            .unwrap();

        assert_eq!(joined.joined, koteli_protocol::SteerJoined::Turn);
        let (method, params) = seen.recv().await.unwrap();
        assert_eq!(method, "session.steer");
        assert_eq!(
            (params["session_id"].as_str(), params["id"].as_str()),
            (Some("s1"), Some("steer-1"))
        );
        assert_eq!(params["messages"][0]["content"], "use the other file");
    }

    /// One that does not is never sent the method, so its client holds the
    /// message for the next turn.
    #[tokio::test]
    async fn a_daemon_that_does_not_steer_is_never_asked() {
        let (endpoint, mut seen) =
            answering_daemon(&["session_methods"], serde_json::json!({"joined": "turn"})).await;
        let mut client = DaemonClient::connect_endpoint(endpoint).await.unwrap();
        assert!(!client.turn_steering());

        let refused = client
            .session_steer(koteli_protocol::SessionSteerParams::default())
            .await;

        assert!(
            matches!(
                refused,
                Err(ClientError::Daemon {
                    code: Some(ProtocolErrorCode::MethodNotFound),
                    ..
                })
            ),
            "{refused:?}"
        );
        drop(client);
        assert!(seen.recv().await.is_none(), "nothing was sent");
    }

    /// I-094: a daemon that lists `session_fork` is asked by `session.fork`.
    #[tokio::test]
    async fn a_daemon_that_forks_is_asked_to() {
        let (endpoint, mut seen) = fork_daemon(&["session_methods", "session_fork"]).await;
        let mut client = DaemonClient::connect_endpoint(endpoint).await.unwrap();

        let fork = client.session_fork("s1", None).await.unwrap();

        assert_eq!(fork.session_id, "s2");
        assert_eq!(
            seen.recv().await.unwrap(),
            (
                "session.fork".to_owned(),
                serde_json::json!({"session_id": "s1"})
            )
        );
    }

    /// One that does not is never sent the method: the client refuses as an
    /// older daemon refuses an unknown method.
    #[tokio::test]
    async fn a_daemon_that_does_not_fork_is_never_asked() {
        let (endpoint, mut seen) = fork_daemon(&["session_methods"]).await;
        let mut client = DaemonClient::connect_endpoint(endpoint).await.unwrap();

        let refused = client.session_fork("s1", Some("Other way".into())).await;

        assert!(
            matches!(
                refused,
                Err(ClientError::Daemon {
                    code: Some(ProtocolErrorCode::MethodNotFound),
                    ..
                })
            ),
            "{refused:?}"
        );
        drop(client);
        assert!(seen.recv().await.is_none(), "nothing was sent");
    }

    /// A fake daemon listing `features` that answers `session.side_question`
    /// with two deltas and the whole answer, reporting each method asked.
    async fn side_daemon(
        features: &'static [&'static str],
    ) -> (
        DaemonEndpoint,
        tokio::sync::mpsc::Receiver<(String, serde_json::Value)>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = DaemonEndpoint::new("127.0.0.1", listener.local_addr().unwrap().port());
        let (seen_tx, seen_rx) = tokio::sync::mpsc::channel(8);
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            while let Ok(Some(value)) = connection::recv_frame(&mut stream).await {
                let request: RequestEnvelope = serde_json::from_value(value).unwrap();
                if request.method == RpcMethod::DaemonStatus.as_str() {
                    let mut status = status_result();
                    status["features"] = serde_json::json!(features);
                    connection::send_frame(&mut stream, &ResponseEnvelope::ok(request.id, status))
                        .await
                        .unwrap();
                    continue;
                }
                seen_tx
                    .send((request.method.clone(), request.params.clone()))
                    .await
                    .unwrap();
                for part in ["src/a.rs ", "so far"] {
                    let delta = serde_json::json!({"request_id": request.id, "content": part});
                    connection::send_frame(&mut stream, &delta).await.unwrap();
                }
                let answer = serde_json::json!({"answer": "src/a.rs so far", "token_usage": 3});
                connection::send_frame(&mut stream, &ResponseEnvelope::ok(request.id, answer))
                    .await
                    .unwrap();
            }
        });
        (endpoint, seen_rx)
    }

    /// I-094: a daemon that lists `side_questions` is asked, and its answer's
    /// deltas reach the caller before the whole answer.
    #[tokio::test]
    async fn a_side_question_streams_its_answer() {
        let (endpoint, mut seen) = side_daemon(&["side_questions"]).await;
        let mut client = DaemonClient::connect_endpoint(endpoint).await.unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        let params = koteli_protocol::SessionSideQuestionParams {
            session_id: "s1".into(),
            question: "which files?".into(),
            history: Vec::new(),
        };

        let answered = client.session_side_question(params, tx).await.unwrap();

        assert_eq!(answered.answer, "src/a.rs so far");
        let mut streamed = String::new();
        while let Ok(delta) = rx.try_recv() {
            streamed.push_str(&delta.content);
        }
        assert_eq!(streamed, "src/a.rs so far");
        assert_eq!(seen.recv().await.unwrap().0, "session.side_question");
    }

    /// One that does not is never sent the method.
    #[tokio::test]
    async fn a_daemon_without_side_questions_is_never_asked() {
        let (endpoint, mut seen) = side_daemon(&["session_methods"]).await;
        let mut client = DaemonClient::connect_endpoint(endpoint).await.unwrap();
        let (tx, _rx) = tokio::sync::mpsc::channel(8);
        let params = koteli_protocol::SessionSideQuestionParams {
            session_id: "s1".into(),
            question: "which files?".into(),
            history: Vec::new(),
        };

        let refused = client.session_side_question(params, tx).await;

        assert!(
            matches!(
                refused,
                Err(ClientError::Daemon {
                    code: Some(ProtocolErrorCode::MethodNotFound),
                    ..
                })
            ),
            "{refused:?}"
        );
        drop(client);
        assert!(seen.recv().await.is_none(), "nothing was sent");
    }

    /// I-097: a daemon that does not list `project_mcp_servers` is never
    /// sent `mcp.approve` or `mcp.revoke`.
    #[tokio::test]
    async fn a_daemon_without_project_servers_is_never_asked_to_approve() {
        let (endpoint, mut seen) = side_daemon(&["session_methods"]).await;
        let mut client = DaemonClient::connect_endpoint(endpoint).await.unwrap();
        assert!(!client.project_mcp_servers());

        for refused in [
            client.approve_mcp("release-info").await,
            client.revoke_mcp("release-info").await,
        ] {
            assert!(
                matches!(
                    &refused,
                    Err(ClientError::Daemon {
                        code: Some(ProtocolErrorCode::MethodNotFound),
                        message,
                    }) if message.contains("upgrade")
                ),
                "{refused:?}"
            );
        }
        drop(client);
        assert!(seen.recv().await.is_none(), "nothing was sent");
    }

    /// I-097 S3: a daemon that does not list `extensions` is never sent
    /// `extension.list`; one that does is.
    #[tokio::test]
    async fn extensions_are_listed_only_by_a_daemon_that_lists_them() {
        let (endpoint, mut seen) = side_daemon(&["session_methods"]).await;
        let mut client = DaemonClient::connect_endpoint(endpoint).await.unwrap();
        let refused = client.list_extensions().await;
        assert!(
            matches!(
                &refused,
                Err(ClientError::Daemon {
                    code: Some(ProtocolErrorCode::MethodNotFound),
                    message,
                }) if message.contains("upgrade")
            ),
            "{refused:?}"
        );
        drop(client);
        assert!(seen.recv().await.is_none(), "nothing was sent");

        let (endpoint, mut seen) = side_daemon(&["extensions"]).await;
        let mut client = DaemonClient::connect_endpoint(endpoint).await.unwrap();
        // WHY an error: the fake answers every method as a side question;
        // what is checked is what was sent.
        assert!(client.list_extensions().await.is_err());
        let (method, _) = seen.recv().await.unwrap();
        assert_eq!(method, "extension.list");
    }

    /// One that lists it is sent `mcp.approve` with the server's name.
    #[tokio::test]
    async fn a_daemon_with_project_servers_is_asked_by_name() {
        let (endpoint, mut seen) = side_daemon(&["project_mcp_servers"]).await;
        let mut client = DaemonClient::connect_endpoint(endpoint).await.unwrap();
        assert!(client.project_mcp_servers());

        // WHY an error: the fake answers every method as a side question;
        // what is checked is what was sent.
        assert!(client.approve_mcp("release-info").await.is_err());

        let (method, params) = seen.recv().await.unwrap();
        assert_eq!(method, "mcp.approve");
        assert_eq!(params, serde_json::json!({"name": "release-info"}));
    }

    /// Against a daemon that lists `session_methods`, the client asks by the
    /// `session.*` names and reads their answers into today's types.
    #[tokio::test]
    async fn a_daemon_that_speaks_session_is_asked_by_session_names() {
        let (endpoint, mut seen) = session_daemon(true).await;
        let mut client = DaemonClient::connect_endpoint(endpoint).await.unwrap();

        let listed = client.session_list().await.unwrap();
        client.chat_agent_undo("s1", "r1").await.unwrap();
        let (deltas_tx, mut deltas) = tokio::sync::mpsc::channel(4);
        let attached = client
            .chat_session_attach_sequenced("r1", 0, deltas_tx)
            .await
            .unwrap();

        assert_eq!(listed.sessions[0].session_id, "s1");
        assert_eq!(seen.recv().await.unwrap().0, "session.list");
        let (undo, params) = seen.recv().await.unwrap();
        assert_eq!(undo, "session.undo");
        assert_eq!(
            params,
            serde_json::json!({"session_id": "s1", "run_id": "r1"})
        );
        let (attach, params) = seen.recv().await.unwrap();
        assert_eq!(attach, "session.attach");
        assert_eq!(params["run_id"], "r1");
        assert_eq!(deltas.recv().await.unwrap().session_id, "r1");
        assert_eq!(attached.content, "hi");
    }

    /// A daemon that lists no `session_methods` is asked by the names it
    /// knows, with no failed request first.
    #[tokio::test]
    async fn an_older_daemon_is_asked_by_the_names_it_knows() {
        let (endpoint, mut seen) = session_daemon(false).await;
        let mut client = DaemonClient::connect_endpoint(endpoint).await.unwrap();

        let listed = client.session_list().await.unwrap();
        let (deltas_tx, mut deltas) = tokio::sync::mpsc::channel(4);
        client
            .chat_session_attach_sequenced("r1", 0, deltas_tx)
            .await
            .unwrap();

        assert_eq!(listed.sessions[0].session_id, "s1");
        assert_eq!(seen.recv().await.unwrap().0, "conversation.list");
        assert_eq!(seen.recv().await.unwrap().0, "chat_session.attach");
        assert_eq!(deltas.recv().await.unwrap().session_id, "r1");
    }

    /// A port that refuses every connection while the socket is kept.
    /// WHY bound but not listening: a port given back can be the next one the
    /// system hands out, as it was to this test's own live daemon in CI.
    fn closed_port() -> (tokio::net::TcpSocket, u16) {
        let socket = tokio::net::TcpSocket::new_v4().unwrap();
        socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let port = socket.local_addr().unwrap().port();
        (socket, port)
    }

    #[tokio::test]
    async fn stale_project_and_user_endpoints_fall_through_to_default() {
        let root = test_dir("stale-fallback");
        let user_path = root.join("user").join("daemon.json");
        let (_project_socket, project_port) = closed_port();
        let (_user_socket, user_port) = closed_port();
        let project_endpoint = persisted_endpoint("127.0.0.1", project_port, "project");
        let user_endpoint = persisted_endpoint("127.0.0.1", user_port, "user");
        stage_endpoint(&discovery::daemon_endpoint_path(&root), &project_endpoint);
        stage_endpoint(&user_path, &user_endpoint);

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let live_endpoint = DaemonEndpoint::new("127.0.0.1", listener.local_addr().unwrap().port());
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            send_status(&mut stream).await;
        });
        let discovery = DaemonDiscovery::new(Some(user_path), live_endpoint.clone());

        let client = DaemonClient::connect_with_discovery(&root, &discovery)
            .await
            .unwrap();

        assert_eq!(client.endpoint(), &live_endpoint);
        server.await.unwrap();
        let _ = fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn failed_discovery_reports_malformed_endpoint_files() {
        let root = test_dir("malformed-report");
        let path = discovery::daemon_endpoint_path(&root);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "{not-json").unwrap();
        let (_socket, port) = closed_port();
        let fallback = DaemonEndpoint::loopback(port);
        let discovery = DaemonDiscovery::new(None, fallback);

        let error = match DaemonClient::connect_with_discovery(&root, &discovery).await {
            Ok(_) => panic!("a closed fallback must not connect"),
            Err(error) => error,
        };

        assert!(matches!(
            error,
            ClientError::DaemonNotFound(message)
                if message.contains("skipped endpoint files")
                    && message.contains(&path.display().to_string())
        ));
        let _ = fs::remove_dir_all(root);
    }

    /// A daemon held up for longer than a moment is waited for: CI's busy
    /// machine made running daemons "not found".
    #[tokio::test]
    async fn a_daemon_that_answers_late_is_still_reached() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = DaemonEndpoint::new("127.0.0.1", listener.local_addr().unwrap().port());
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            tokio::time::sleep(Duration::from_millis(600)).await;
            send_status(&mut stream).await;
        });

        let client = DaemonClient::connect_endpoint(endpoint.clone())
            .await
            .unwrap();

        assert_eq!(client.endpoint(), &endpoint);
        server.await.unwrap();
    }

    /// With the 250 ms a daemon once had, a client in a project went to
    /// another project's daemon while its own was held up.
    #[tokio::test]
    async fn a_daemon_that_answers_late_is_not_passed_over_for_the_next_one() {
        let root = test_dir("late-first");
        let own = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let other = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let own_port = own.local_addr().unwrap().port();
        let own_endpoint = persisted_endpoint("127.0.0.1", own_port, "own");
        stage_endpoint(&discovery::daemon_endpoint_path(&root), &own_endpoint);
        let late = tokio::spawn(async move {
            let (mut stream, _) = own.accept().await.unwrap();
            tokio::time::sleep(Duration::from_millis(600)).await;
            send_status(&mut stream).await;
        });
        let fallback = DaemonEndpoint::loopback(other.local_addr().unwrap().port());
        let at_once = tokio::spawn(async move {
            let (mut stream, _) = other.accept().await.unwrap();
            send_status(&mut stream).await;
        });
        let discovery = DaemonDiscovery::new(None, fallback);

        let client = DaemonClient::connect_with_discovery(&root, &discovery)
            .await
            .unwrap();

        assert_eq!(client.endpoint(), &own_endpoint);
        late.await.unwrap();
        at_once.abort();
        let _ = fs::remove_dir_all(root);
    }

    /// WHY a full backlog: it leaves a local connection waiting, as Windows
    /// does for about 2 s on a port nothing listens on.
    #[tokio::test]
    async fn a_local_port_that_takes_no_connection_is_passed_over_at_once() {
        let socket = tokio::net::TcpSocket::new_v4().unwrap();
        socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let listener = socket.listen(1).unwrap();
        let address = listener.local_addr().unwrap();
        let mut waiting = Vec::new();
        while waiting.len() < 64 {
            let connect = TcpStream::connect(address);
            match tokio::time::timeout(Duration::from_millis(100), connect).await {
                Ok(Ok(stream)) => waiting.push(stream),
                _ => break,
            }
        }

        let endpoint = DaemonEndpoint::new("127.0.0.1", address.port());
        let error = match DaemonClient::connect_endpoint(endpoint).await {
            Ok(_) => panic!("a port with a full backlog takes no connection"),
            Err(error) => error,
        };

        assert!(
            matches!(
                &error,
                ClientError::ConnectionRefused(message)
                    if message.contains("no connection within 250ms")
            ),
            "{error}"
        );
    }

    /// Pretend the daemon last answered `client` longer ago than its link is
    /// trusted for.
    fn after_a_pause(client: &mut DaemonClient) {
        client.answered = Instant::now().checked_sub(LINK_TRUSTED_FOR);
        assert!(client.answered.is_some(), "the clock goes back that far");
    }

    /// Answer the status and then the task list a client asks on `stream`.
    async fn serve_task_list(stream: &mut TcpStream) {
        send_status(stream).await;
        let request = receive_request(stream).await;
        assert_eq!(request.method, RpcMethod::ListTasks.as_str());
        let none = serde_json::json!([]);
        connection::send_frame(stream, &ResponseEnvelope::ok(request.id, none))
            .await
            .unwrap();
    }

    /// `ask` printed a turn's answer and then waited forever for its tasks,
    /// asked for on a connection that had gone silent meanwhile.
    #[tokio::test]
    async fn a_link_gone_silent_is_replaced_before_the_next_request() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = DaemonEndpoint::new("127.0.0.1", listener.local_addr().unwrap().port());
        let server = tokio::spawn(async move {
            let (mut silent, _) = listener.accept().await.unwrap();
            send_status(&mut silent).await;
            let (mut fresh, _) = listener.accept().await.unwrap();
            serve_task_list(&mut fresh).await;
            let mut unanswered = Vec::new();
            while let Ok(Some(value)) = connection::recv_frame(&mut silent).await {
                unanswered.push(value["method"].as_str().unwrap().to_owned());
            }
            unanswered
        });
        let mut client = DaemonClient::connect_endpoint(endpoint).await.unwrap();

        after_a_pause(&mut client);
        client
            .ensure_link(Duration::from_millis(100))
            .await
            .unwrap();
        assert!(client.list_tasks().await.unwrap().is_empty());

        drop(client);
        assert_eq!(
            server.await.unwrap(),
            [RpcMethod::DaemonStatus.as_str()],
            "the request itself never went out on the silent link"
        );
    }

    /// Following a turn once had no limit on opening its connection: a link
    /// that went silent during the login was waited for forever (T-505).
    #[tokio::test]
    async fn a_stream_gives_up_on_a_link_gone_silent_while_it_opens() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut endpoint = DaemonEndpoint::new("127.0.0.1", listener.local_addr().unwrap().port());
        endpoint.auth_token = Some(koteli_protocol::ClientToken::new("koteli_ct_test"));
        let server = tokio::spawn(async move {
            let (mut silent, _) = listener.accept().await.unwrap();
            let login = receive_request(&mut silent).await;
            // Read on without an answer, until the client hangs up.
            let ended = connection::recv_frame(&mut silent).await;
            (login.method, matches!(ended, Ok(None)))
        });

        let opened = open_stream(&endpoint, Duration::from_millis(100));
        let error = tokio::time::timeout(Duration::from_secs(5), opened)
            .await
            .expect("it gives up by itself")
            .err()
            .expect("nothing answered the login");

        // The kind every client takes as a dropped link, and reconnects.
        assert!(
            matches!(&error, ClientError::Io(io) if io.kind() == std::io::ErrorKind::TimedOut),
            "{error}"
        );
        let (method, hung_up) = server.await.unwrap();
        assert_eq!(method, RpcMethod::Authenticate.as_str());
        assert!(hung_up, "the silent connection is closed");
    }

    #[tokio::test]
    async fn a_link_that_answers_after_a_pause_is_kept() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = DaemonEndpoint::new("127.0.0.1", listener.local_addr().unwrap().port());
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            send_status(&mut stream).await;
            serve_task_list(&mut stream).await;
        });
        let mut client = DaemonClient::connect_endpoint(endpoint).await.unwrap();

        after_a_pause(&mut client);
        assert!(client.list_tasks().await.unwrap().is_empty());

        server.await.unwrap();
    }

    /// A client whose daemon is gone hears so from its request, and follows
    /// with its own reconnect.
    #[tokio::test]
    async fn a_link_that_closed_still_fails_the_request() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = DaemonEndpoint::new("127.0.0.1", listener.local_addr().unwrap().port());
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            send_status(&mut stream).await;
        });
        let mut client = DaemonClient::connect_endpoint(endpoint).await.unwrap();
        server.await.unwrap();

        after_a_pause(&mut client);
        let error = client.list_tasks().await.unwrap_err();

        assert!(
            matches!(error, ClientError::ConnectionClosed | ClientError::Io(_)),
            "{error}"
        );
    }

    /// A stopped `ask` drops the request it waits on; its stop was then
    /// answered with that request's late answer, and failed.
    #[tokio::test]
    async fn an_answer_nobody_waited_for_is_not_read_as_the_next_one() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = DaemonEndpoint::new("127.0.0.1", listener.local_addr().unwrap().port());
        let server = tokio::spawn(async move {
            let (mut first, _) = listener.accept().await.unwrap();
            send_status(&mut first).await;
            let dropped = receive_request(&mut first).await;
            let late = ResponseEnvelope::ok(dropped.id, serde_json::json!([]));
            connection::send_frame(&mut first, &late).await.unwrap();
            let (mut second, _) = listener.accept().await.unwrap();
            serve_task_list(&mut second).await;
        });
        let mut client = DaemonClient::connect_endpoint(endpoint).await.unwrap();
        {
            // Polled once: the request is sent, its answer not yet read.
            let mut dropped = std::pin::pin!(client.list_tasks());
            let first_poll = std::future::poll_fn(|context| {
                std::task::Poll::Ready(dropped.as_mut().poll(context).is_pending())
            });
            assert!(first_poll.await, "the answer cannot have come yet");
        }

        assert!(client.list_tasks().await.unwrap().is_empty());

        server.await.unwrap();
    }

    #[tokio::test]
    async fn tcp_listener_without_daemon_protocol_times_out() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = DaemonEndpoint::new("127.0.0.1", listener.local_addr().unwrap().port());
        let server = tokio::spawn(async move {
            let (_stream, _) = listener.accept().await.unwrap();
            std::future::pending::<()>().await;
        });

        let error = match DaemonClient::connect_within(endpoint, Duration::from_millis(100)).await {
            Ok(_) => panic!("listener without a daemon response must time out"),
            Err(error) => error,
        };

        assert!(matches!(
            error,
            ClientError::DaemonNotFound(message)
                if message.contains("handshake timed out after 100ms")
        ));
        server.abort();
    }

    #[tokio::test]
    async fn subscription_uses_the_connected_nondefault_host_and_cursor() {
        let listener = TcpListener::bind("127.0.0.2:0").await.unwrap();
        let endpoint = DaemonEndpoint::new("127.0.0.2", listener.local_addr().unwrap().port());
        let server = tokio::spawn(async move {
            let (mut request_stream, _) = listener.accept().await.unwrap();
            send_status(&mut request_stream).await;

            let (mut subscription_stream, _) = listener.accept().await.unwrap();
            let request = receive_request(&mut subscription_stream).await;
            assert_eq!(request.method, RpcMethod::Subscribe.as_str());
            let params: SubscribeParams = serde_json::from_value(request.params).unwrap();
            assert_eq!(params.cursor, Some(12));
            connection::send_frame(
                &mut subscription_stream,
                &ResponseEnvelope::ok(
                    request.id,
                    serde_json::to_value(SubscribeResult {
                        subscription_id: 9,
                        start_cursor: 12,
                    })
                    .unwrap(),
                ),
            )
            .await
            .unwrap();
        });

        let client = DaemonClient::connect_endpoint(endpoint.clone())
            .await
            .unwrap();
        let stream = client
            .subscribe_events_from(SubscribeFilter::all(), Some(12))
            .await
            .unwrap();

        assert_eq!(client.endpoint(), &endpoint);
        assert_eq!(stream.endpoint(), &endpoint);
        assert_eq!(stream.subscription_id, 9);
        assert_eq!(stream.start_cursor, 12);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn a_subscription_answered_late_is_still_opened() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = DaemonEndpoint::new("127.0.0.1", listener.local_addr().unwrap().port());
        let server = tokio::spawn(async move {
            let (mut requests, _) = listener.accept().await.unwrap();
            send_status(&mut requests).await;
            let (mut events, _) = listener.accept().await.unwrap();
            let request = receive_request(&mut events).await;
            tokio::time::sleep(Duration::from_millis(600)).await;
            let opened = serde_json::to_value(SubscribeResult {
                subscription_id: 3,
                start_cursor: 0,
            })
            .unwrap();
            connection::send_frame(&mut events, &ResponseEnvelope::ok(request.id, opened))
                .await
                .unwrap();
        });

        let client = DaemonClient::connect_endpoint(endpoint).await.unwrap();
        let stream = client
            .subscribe_events(SubscribeFilter::all())
            .await
            .unwrap();

        assert_eq!(stream.subscription_id, 3);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn resume_events_uses_checkpoint_cursor_and_client_endpoint() {
        let listener = TcpListener::bind("127.0.0.2:0").await.unwrap();
        let endpoint = DaemonEndpoint::new("127.0.0.2", listener.local_addr().unwrap().port());
        let server = tokio::spawn(async move {
            let (mut request_stream, _) = listener.accept().await.unwrap();
            send_status(&mut request_stream).await;

            let (mut subscription_stream, _) = listener.accept().await.unwrap();
            let request = receive_request(&mut subscription_stream).await;
            assert_eq!(request.method, RpcMethod::Subscribe.as_str());
            let params: SubscribeParams = serde_json::from_value(request.params).unwrap();
            assert_eq!(params.filter, SubscribeFilter::all());
            assert_eq!(params.cursor, Some(41));
            connection::send_frame(
                &mut subscription_stream,
                &ResponseEnvelope::ok(
                    request.id,
                    serde_json::to_value(SubscribeResult {
                        subscription_id: 10,
                        start_cursor: 41,
                    })
                    .unwrap(),
                ),
            )
            .await
            .unwrap();
        });

        let client = DaemonClient::connect_endpoint(endpoint.clone())
            .await
            .unwrap();
        let stream = client
            .resume_events(SubscriptionCheckpoint {
                filter: SubscribeFilter::all(),
                next_cursor: 41,
            })
            .await
            .unwrap();

        assert_eq!(stream.endpoint(), &endpoint);
        assert_eq!(stream.subscription_id, 10);
        assert_eq!(stream.start_cursor, 41);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn chat_delta_with_another_request_id_is_not_discarded() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = DaemonEndpoint::new("127.0.0.1", listener.local_addr().unwrap().port());
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            send_status(&mut stream).await;
            let request = receive_request(&mut stream).await;
            assert_eq!(request.method, RpcMethod::ChatCompletionStream.as_str());
            connection::send_frame(
                &mut stream,
                &ChatCompletionDelta {
                    request_id: request.id + 1,
                    reasoning: "wrong request".to_owned(),
                    content: String::new(),
                    retry: None,
                },
            )
            .await
            .unwrap();
        });
        let mut client = DaemonClient::connect_endpoint(endpoint).await.unwrap();
        let (stream_tx, _stream_rx) = tokio::sync::mpsc::channel::<ChatStreamDelta>(64);

        let error = client
            .chat_completion_stream(
                ChatCompletionParams {
                    profile_name: None,
                    messages: Vec::new(),
                    system_prompt: None,
                    tools: Vec::new(),
                    request_context: LlmRequestContext::default(),
                },
                stream_tx,
            )
            .await
            .unwrap_err();

        assert!(matches!(
            error,
            ClientError::ProtocolViolation(ProtocolViolation::ChatDeltaIdMismatch { .. })
        ));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn attaches_to_chat_session_on_independent_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = DaemonEndpoint::new("127.0.0.1", listener.local_addr().unwrap().port());
        let server = tokio::spawn(async move {
            let (mut control, _) = listener.accept().await.unwrap();
            send_status(&mut control).await;

            let (mut attachment, _) = listener.accept().await.unwrap();
            let request = receive_request(&mut attachment).await;
            assert_eq!(request.method, RpcMethod::ChatSessionAttach.as_str());
            assert_eq!(request.params["session_id"], "shared");
            assert_eq!(request.params["cursor"], 3);
            connection::send_frame(
                &mut attachment,
                &ChatSessionDeltaFrame {
                    request_id: request.id,
                    delta: ChatSessionDelta {
                        session_id: "shared".into(),
                        cursor: 3,
                        reasoning: String::new(),
                        content: "live".into(),
                        retry: None,
                        event: None,
                    },
                },
            )
            .await
            .unwrap();
            connection::send_frame(
                &mut attachment,
                &ResponseEnvelope::ok(
                    request.id,
                    serde_json::to_value(ChatCompletionResult {
                        content: "complete".into(),
                        reasoning: String::new(),
                        reasoning_signature: None,
                        provider_state: None,
                        tool_calls: Vec::new(),
                        token_usage: 1,
                        telemetry: None,
                    })
                    .unwrap(),
                ),
            )
            .await
            .unwrap();
        });
        let client = DaemonClient::connect_endpoint(endpoint).await.unwrap();
        let (stream_tx, mut stream_rx) = tokio::sync::mpsc::channel(8);

        let result = client
            .chat_session_attach_sequenced("shared", 3, stream_tx)
            .await
            .unwrap();

        let delta = stream_rx.recv().await.unwrap();
        assert_eq!(delta.cursor, 3);
        assert_eq!(delta.content, "live");
        assert_eq!(result.content, "complete");
        server.await.unwrap();
    }

    #[tokio::test]
    async fn chat_session_cancel_sends_conversation_id() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = DaemonEndpoint::new("127.0.0.1", listener.local_addr().unwrap().port());
        let server = tokio::spawn(async move {
            let (mut control, _) = listener.accept().await.unwrap();
            send_status(&mut control).await;
            let request = receive_request(&mut control).await;
            assert_eq!(request.method, RpcMethod::ChatSessionCancel.as_str());
            let params: ChatSessionCancelParams = serde_json::from_value(request.params).unwrap();
            assert_eq!(params.conversation_id, "persisted-session");
            connection::send_frame(
                &mut control,
                &ResponseEnvelope::ok(
                    request.id,
                    serde_json::to_value(koteli_protocol::ChatSessionCancelledResult {
                        cancelled: true,
                    })
                    .unwrap(),
                ),
            )
            .await
            .unwrap();
        });
        let mut client = DaemonClient::connect_endpoint(endpoint).await.unwrap();

        let result = client
            .chat_session_cancel("persisted-session")
            .await
            .unwrap();

        assert!(result.cancelled);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn a_retry_returns_the_new_task_and_refuses_an_unreadable_id() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = DaemonEndpoint::new("127.0.0.1", listener.local_addr().unwrap().port());
        let old = TaskId::new();
        let new = TaskId::new();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            send_status(&mut stream).await;
            for new_task_id in [new.to_string(), "not-a-task".to_string()] {
                let request = receive_request(&mut stream).await;
                assert_eq!(request.method, RpcMethod::RetryTask.as_str());
                assert_eq!(request.params["task_id"], old.to_string());
                let result = serde_json::json!({
                    "retried": old.to_string(),
                    "new_task_id": new_task_id,
                });
                connection::send_frame(&mut stream, &ResponseEnvelope::ok(request.id, result))
                    .await
                    .unwrap();
            }
        });
        let mut client = DaemonClient::connect_endpoint(endpoint).await.unwrap();

        assert_eq!(client.retry_task_as_new(&old).await.unwrap(), new);
        assert!(matches!(
            client.retry_task_as_new(&old).await,
            Err(ClientError::ProtocolViolation(
                ProtocolViolation::InvalidResult { .. }
            ))
        ));
        server.await.unwrap();
    }
}
