use std::path::Path;

use async_trait::async_trait;
use koteli_client::{ClientError, DaemonClient, SubscriptionCheckpoint};
use koteli_protocol::{
    AgentSteeredResult, ChatAgentConfirmParams, ChatAgentConfirmResult, ChatAgentStartParams,
    ChatAgentUndoParams, ChatAgentUndoResult, ChatSessionDelta, ChatSessionStartResult,
    DaemonEndpoint, DaemonStatusResult, EventGapReason, GraphNodeDetail, ProtocolErrorCode,
    SubscribeFilter, TaskSummary,
};
use koteli_shared::id::{AgentId, TaskId};

use crate::error::{CliError, CliResult};

use super::{
    AgentGateway, AuditGateway, ChatAgentGateway, EventGateway, EventSubscription, ModelGateway,
    SessionTaskGateway, StatusGateway, TaskGateway,
};

/// Daemon-backed implementation used by non-self-contained commands.
pub struct DaemonGateway {
    client: DaemonClient,
}

/// The remote daemon `--daemon` (or `KOTELI_DAEMON`) named for this
/// process, set once by [`select_remote`] before any command connects.
static REMOTE: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();

/// Connect every command of this process to the remote `name` instead of
/// discovering a local daemon (ADR-0016 Decision 3).
///
/// WHY process-wide: every command connects through [`DaemonGateway::connect`],
/// and the choice is one global option.
pub fn select_remote(name: Option<String>) {
    let _ = REMOTE.set(name.filter(|name| !name.is_empty()));
}

/// The remote daemon this process connects to, if `--daemon` named one.
pub fn selected_remote() -> Option<&'static str> {
    REMOTE.get().and_then(Option::as_deref)
}

/// The root a daemon turn names, from `--root` (default `.`).
///
/// WHY two rules: a local daemon shares this machine's paths, so the root is
/// made absolute here; a remote daemon does not, so the root stays relative
/// and the daemon resolves it against its own project.
pub fn turn_root(given: Option<&Path>) -> CliResult<String> {
    turn_root_for(selected_remote().is_some(), given)
}

fn turn_root_for(remote: bool, given: Option<&Path>) -> CliResult<String> {
    let given = given.unwrap_or_else(|| Path::new("."));
    if remote {
        if given.is_absolute() {
            return Err(CliError::InvalidInput(format!(
                "--root {} is a path on this machine; with --daemon give a path relative to \
                 the remote daemon's project",
                given.display()
            )));
        }
        return Ok(given.to_string_lossy().into_owned());
    }
    std::fs::canonicalize(given)
        .map(|root| root.to_string_lossy().into_owned())
        .map_err(|error| {
            CliError::InvalidInput(format!("invalid root {}: {error}", given.display()))
        })
}

impl DaemonGateway {
    pub async fn connect(start_dir: &Path) -> CliResult<Self> {
        let client = match REMOTE.get().and_then(Option::as_deref) {
            Some(name) => connect_remote(name).await?,
            None => DaemonClient::connect(start_dir)
                .await
                .map_err(map_connection_error)?,
        };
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

    /// The same connection, for running chat turns in the daemon.
    pub fn into_chat(self) -> DaemonChatGateway {
        let endpoint = self.client.endpoint().clone();
        DaemonChatGateway {
            client: tokio::sync::Mutex::new(self.client),
            endpoint,
        }
    }
}

/// Chat turns run by the daemon, for `koteli-cli ask`.
///
/// WHY a lock and a second connection: a turn is answered (confirmations)
/// while it streams, so requests share the control connection under a lock
/// while the stream reads on a connection of its own.
pub struct DaemonChatGateway {
    client: tokio::sync::Mutex<DaemonClient>,
    endpoint: DaemonEndpoint,
}

#[async_trait]
impl super::ExtensionGateway for DaemonChatGateway {
    async fn extensions(&self) -> CliResult<koteli_protocol::ExtensionListResult> {
        Ok(self.client.lock().await.list_extensions().await?)
    }
}

#[async_trait]
impl super::McpGateway for DaemonChatGateway {
    async fn mcp(&self) -> CliResult<koteli_protocol::McpListResult> {
        Ok(self.client.lock().await.list_mcp().await?)
    }

    async fn approve_mcp(&self, name: &str) -> CliResult<koteli_protocol::McpApprovalResult> {
        Ok(self.client.lock().await.approve_mcp(name).await?)
    }

    async fn revoke_mcp(&self, name: &str) -> CliResult<koteli_protocol::McpApprovalResult> {
        Ok(self.client.lock().await.revoke_mcp(name).await?)
    }
}

#[async_trait]
impl super::SkillsGateway for DaemonChatGateway {
    async fn skills(&self) -> CliResult<koteli_protocol::SkillsListResult> {
        Ok(self.client.lock().await.list_skills().await?)
    }
}

#[async_trait]
impl super::TaughtMemoryGateway for DaemonChatGateway {
    async fn taught(&self) -> CliResult<Vec<koteli_protocol::TaughtItemSummary>> {
        Ok(self.client.lock().await.list_memory(None).await?.taught)
    }

    async fn remove_taught(
        &self,
        number: u32,
        text: &str,
    ) -> CliResult<koteli_protocol::MemoryRemoveResult> {
        Ok(self.client.lock().await.remove_memory(number, text).await?)
    }
}

#[async_trait]
impl ChatAgentGateway for DaemonChatGateway {
    async fn start_agent_turn(
        &self,
        params: ChatAgentStartParams,
    ) -> CliResult<ChatSessionStartResult> {
        Ok(self.client.lock().await.chat_agent_start(params).await?)
    }

    /// Follow the turn; when the link to the daemon drops after it was
    /// made, reconnect from the last update received for up to
    /// [`RECONNECT_WINDOW`], saying so once as a retry line (I-092, D36),
    /// then fail as an unreachable daemon.
    async fn attach(
        &self,
        session_id: &str,
        cursor: u64,
        events: &[&str],
        deltas: tokio::sync::mpsc::Sender<ChatSessionDelta>,
    ) -> CliResult<()> {
        // WHY no retry for the first connection: a daemon that never
        // answered is reported at once, as before.
        let first = DaemonClient::connect_endpoint(self.endpoint.clone())
            .await
            .map_err(|error| map_stream_connection_error(&self.endpoint, error))?;
        let mut next = cursor;
        let mut lost: Option<std::time::Instant> = None;
        let mut client = Some(first);
        loop {
            let attempt = match client.take() {
                Some(client) => Ok(client),
                None => match DaemonClient::connect_endpoint(self.endpoint.clone()).await {
                    Ok(client) => {
                        // WHY the control connection too: it rode the same
                        // dropped link, and the turn's prompts are answered
                        // and its tasks listed over it.
                        if let Ok(control) =
                            DaemonClient::connect_endpoint(self.endpoint.clone()).await
                        {
                            *self.client.lock().await = control;
                        }
                        Ok(client)
                    }
                    Err(error) => Err(error),
                },
            };
            let (result, unreached) = match attempt {
                Ok(client) => (
                    follow_once(&client, session_id, &mut next, events, &deltas, &mut lost).await,
                    false,
                ),
                Err(error) => (Err(error), true),
            };
            let error = match result {
                Ok(()) => return Ok(()),
                // WHY any failure to reach it: this daemon answered before,
                // so within the window that is the link, however it fails.
                Err(error) if unreached || link_dropped(&error) => error,
                Err(error) => return Err(error.into()),
            };
            match lost {
                None => {
                    lost = Some(std::time::Instant::now());
                    let notice = reconnect_notice(session_id, next);
                    if deltas.send(notice).await.is_err() {
                        return Ok(());
                    }
                }
                Some(since) if since.elapsed() >= RECONNECT_WINDOW => {
                    return Err(map_stream_connection_error(&self.endpoint, error));
                }
                Some(_) => {}
            }
            tokio::time::sleep(RECONNECT_PAUSE).await;
        }
    }

    async fn confirm_agent_tool(
        &self,
        params: ChatAgentConfirmParams,
    ) -> CliResult<ChatAgentConfirmResult> {
        Ok(self
            .client
            .lock()
            .await
            .chat_agent_confirm(params.session_id, params.confirmation_id, params.action)
            .await?)
    }

    async fn cancel_turn(&self, conversation_id: &str) -> CliResult<()> {
        self.client
            .lock()
            .await
            .chat_session_cancel(conversation_id)
            .await?;
        Ok(())
    }

    async fn undo_agent_turn(&self, params: ChatAgentUndoParams) -> CliResult<ChatAgentUndoResult> {
        Ok(self
            .client
            .lock()
            .await
            .chat_agent_undo(params.conversation_id, params.session_id)
            .await?)
    }
}

#[async_trait]
impl super::ConversationGateway for DaemonChatGateway {
    async fn list_conversations(&self) -> CliResult<koteli_protocol::SessionListResult> {
        Ok(self.client.lock().await.session_list().await?)
    }

    async fn read_conversation(
        &self,
        conversation_id: &str,
    ) -> CliResult<koteli_protocol::SessionMessagesResult> {
        Ok(self
            .client
            .lock()
            .await
            .session_read_all(conversation_id)
            .await?)
    }

    async fn send_to_conversation(
        &self,
        params: koteli_protocol::SessionSendParams,
    ) -> CliResult<ChatSessionStartResult> {
        Ok(self.client.lock().await.session_send(params).await?)
    }

    async fn fork_conversation(
        &self,
        conversation_id: &str,
        title: Option<String>,
    ) -> CliResult<koteli_protocol::SessionSummary> {
        Ok(self
            .client
            .lock()
            .await
            .session_fork(conversation_id, title)
            .await?)
    }

    async fn latest_turn(&self, conversation_id: &str) -> CliResult<Option<super::LatestTurn>> {
        let resolved = self
            .client
            .lock()
            .await
            .chat_session_resolve(conversation_id)
            .await;
        match resolved {
            // WHY only agent turns: a plain completion bound to the
            // conversation (an older client's provider call) is no turn.
            Ok(binding)
                if binding.request.request_context.purpose
                    == koteli_protocol::CHAT_AGENT_PURPOSE =>
            {
                Ok(Some(super::LatestTurn {
                    running: binding.status == koteli_protocol::ChatSessionStatus::Running,
                    session_id: binding.session_id,
                    oldest_cursor: binding.oldest_cursor,
                }))
            }
            Ok(_) => Ok(None),
            Err(ClientError::Daemon {
                code: Some(ProtocolErrorCode::NotFound),
                ..
            }) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }
}

#[async_trait]
impl super::SideQuestionGateway for DaemonChatGateway {
    /// WHY a connection of its own: the answer streams on its request, and
    /// the control connection answers the running turn's prompts meanwhile.
    async fn side_question(
        &self,
        conversation_id: &str,
        question: &str,
        history: Vec<koteli_protocol::SideQuestionExchange>,
        deltas: tokio::sync::mpsc::Sender<koteli_protocol::ChatStreamDelta>,
    ) -> CliResult<koteli_protocol::SessionSideQuestionResult> {
        let mut client = DaemonClient::connect_endpoint(self.endpoint.clone())
            .await
            .map_err(|error| map_stream_connection_error(&self.endpoint, error))?;
        let params = koteli_protocol::SessionSideQuestionParams {
            session_id: conversation_id.to_owned(),
            question: question.to_owned(),
            history,
        };
        Ok(client.session_side_question(params, deltas).await?)
    }
}

#[async_trait]
impl SessionTaskGateway for DaemonChatGateway {
    async fn list_tasks(&self) -> CliResult<Vec<TaskSummary>> {
        Ok(self.client.lock().await.list_tasks().await?)
    }
}

#[async_trait]
impl TaskGateway for DaemonGateway {
    async fn list_tasks(&mut self) -> CliResult<Vec<TaskSummary>> {
        Ok(self.client.list_tasks().await?)
    }

    fn runs_coding_tasks(&self) -> Option<bool> {
        self.client.runs_coding_tasks()
    }

    async fn get_task(&mut self, task_id: &TaskId) -> CliResult<TaskSummary> {
        Ok(self.client.get_task(task_id).await?)
    }

    async fn cancel_task(&mut self, task_id: &TaskId) -> CliResult<()> {
        Ok(self.client.cancel_task(task_id).await?)
    }

    async fn retry_task(&mut self, task_id: &TaskId, fresh: bool) -> CliResult<super::Retry> {
        let (new_task_id, resume) = self.client.retry_task_resuming(task_id, fresh).await?;
        Ok(super::Retry {
            new_task_id,
            resume,
        })
    }

    async fn approve_task(&mut self, task_id: &TaskId, deny: bool) -> CliResult<bool> {
        Ok(self.client.approve_task(task_id, deny).await?)
    }
}

#[async_trait]
impl AgentGateway for DaemonGateway {
    async fn list_agents(&mut self) -> CliResult<Vec<String>> {
        Ok(self.client.list_agents().await?)
    }

    fn runs_coding_tasks(&self) -> Option<bool> {
        self.client.runs_coding_tasks()
    }

    async fn kill_agent(&mut self, agent_id: &AgentId) -> CliResult<()> {
        Ok(self.client.kill_agent(agent_id).await?)
    }

    async fn inspect_agent(&mut self, agent_id: &AgentId) -> CliResult<GraphNodeDetail> {
        Ok(self.client.graph_node(agent_id, None).await?)
    }

    async fn steer_agent(
        &mut self,
        agent_id: &AgentId,
        steer: koteli_shared::message::AgentSteer,
    ) -> CliResult<AgentSteeredResult> {
        Ok(self.client.steer_agent(agent_id, steer).await?)
    }
}

/// Client tokens (ADR-0016), managed with the per-start token.
impl DaemonGateway {
    /// Issue a token another machine connects with.
    pub async fn issue_client_token(
        &mut self,
        params: koteli_protocol::ClientTokenIssueParams,
    ) -> CliResult<koteli_protocol::ClientTokenIssueResult> {
        Ok(self.client.issue_client_token(params).await?)
    }

    /// The client tokens the daemon keeps.
    pub async fn list_client_tokens(
        &mut self,
    ) -> CliResult<Vec<koteli_protocol::ClientTokenSummary>> {
        Ok(self.client.list_client_tokens().await?.tokens)
    }

    /// Revoke the token labelled `label`.
    pub async fn revoke_client_token(
        &mut self,
        label: &str,
    ) -> CliResult<koteli_protocol::ClientTokenSummary> {
        Ok(self.client.revoke_client_token(label).await?.revoked)
    }
}

#[async_trait]
impl StatusGateway for DaemonGateway {
    async fn status(&mut self) -> CliResult<DaemonStatusResult> {
        Ok(self.client.daemon_status().await?)
    }
}

struct DaemonEventSubscription(koteli_client::EventStream);

#[async_trait]
impl EventSubscription for DaemonEventSubscription {
    async fn recv(&mut self) -> CliResult<Option<koteli_shared::event::EventRecord>> {
        loop {
            match self.0.recv().await {
                // WHY: retention is bounded, so the history's start may be
                // gone. Before anything was shown, the oldest retained event
                // is where the history now starts; later, a gap is lost
                // events and stays an error.
                Err(ClientError::EventGap(gap))
                    if gap.reason == EventGapReason::HistoryUnavailable
                        && self.0.last_cursor().is_none() =>
                {
                    let checkpoint = SubscriptionCheckpoint {
                        filter: self.0.checkpoint().filter,
                        next_cursor: gap.oldest_available_cursor,
                    };
                    let client = DaemonClient::connect_endpoint(self.0.endpoint().clone()).await?;
                    self.0 = client.resume_events(checkpoint).await?;
                }
                result => {
                    return Ok(result?.map(|frame| frame.event));
                }
            }
        }
    }
}

#[async_trait]
impl super::PeerGateway for DaemonGateway {
    async fn peer_delegate(
        &mut self,
        params: koteli_protocol::PeerDelegateParams,
    ) -> CliResult<koteli_protocol::PeerTaskResult> {
        Ok(self.client.peer_delegate(params).await?)
    }

    async fn peer_task_of(
        &mut self,
        params: koteli_protocol::PeerReadParams,
    ) -> CliResult<koteli_protocol::TaskSummary> {
        Ok(self.client.peer_task_of(params).await?)
    }

    async fn peer_events_of(
        &mut self,
        params: koteli_protocol::PeerReadParams,
    ) -> CliResult<koteli_protocol::PeerEventsResult> {
        Ok(self.client.peer_events_of(params).await?)
    }
}

#[async_trait]
impl super::GrantGateway for DaemonGateway {
    async fn verify_grant(&mut self, token: &str) -> CliResult<koteli_protocol::GrantVerifyResult> {
        Ok(self.client.verify_grant(token).await?)
    }
}

#[async_trait]
impl super::WaitsGateway for DaemonGateway {
    async fn task_waits(&mut self) -> CliResult<koteli_protocol::TaskWaitsResult> {
        Ok(self.client.task_waits().await?)
    }
}

#[async_trait]
impl super::WorldGateway for DaemonGateway {
    async fn world_status(&mut self) -> CliResult<koteli_protocol::WorldStatusResult> {
        Ok(self.client.world_status().await?)
    }

    fn runs_coding_tasks(&self) -> Option<bool> {
        self.client.runs_coding_tasks()
    }

    async fn world_entity(
        &mut self,
        target: &str,
    ) -> CliResult<koteli_protocol::WorldEntityResult> {
        Ok(self.client.world_entity(target).await?)
    }

    async fn world_why(
        &mut self,
        target: &str,
        depth: Option<usize>,
    ) -> CliResult<koteli_protocol::WorldWhyResult> {
        Ok(self.client.world_why(target, depth).await?)
    }
}

#[async_trait]
impl super::MemoryGateway for DaemonGateway {
    async fn list_memory(
        &mut self,
        file: Option<&str>,
    ) -> CliResult<koteli_protocol::MemoryListResult> {
        Ok(self.client.list_memory(file).await?)
    }
}

#[async_trait]
impl ModelGateway for DaemonGateway {
    async fn list_models(
        &mut self,
        params: koteli_protocol::ModelListParams,
    ) -> CliResult<koteli_protocol::ModelListResult> {
        Ok(self.client.list_models(params).await?)
    }
}

#[async_trait]
impl AuditGateway for DaemonGateway {
    async fn security_decisions(&self) -> CliResult<Vec<koteli_shared::event::EventRecord>> {
        // WHY a probe: opened without a cursor, a subscription starts at the
        // daemon's next cursor, which is where the history to read ends.
        let mut probe = self.client.subscribe_events(SubscribeFilter::all()).await?;
        let head = probe.start_cursor();
        let _ = probe.close().await;
        let mut decisions = Vec::new();
        if head == 0 {
            return Ok(decisions);
        }
        let mut stream = self
            .client
            .subscribe_events_from(SubscribeFilter::all(), Some(0))
            .await?;
        loop {
            match stream.recv().await {
                Ok(Some(frame)) => {
                    let cursor = frame.cursor;
                    if matches!(
                        frame.event.event,
                        koteli_shared::event::Event::SecurityDecision(_)
                    ) {
                        decisions.push(frame.event);
                    }
                    if cursor.saturating_add(1) >= head {
                        return Ok(decisions);
                    }
                }
                Ok(None) => return Ok(decisions),
                // A pruned start: read from the oldest retained event, or
                // stop when nothing older than the head is left.
                Err(ClientError::EventGap(gap))
                    if gap.reason == EventGapReason::HistoryUnavailable
                        && stream.last_cursor().is_none() =>
                {
                    if gap.oldest_available_cursor >= head {
                        return Ok(decisions);
                    }
                    stream = self
                        .client
                        .resume_events(SubscriptionCheckpoint {
                            filter: SubscribeFilter::all(),
                            next_cursor: gap.oldest_available_cursor,
                        })
                        .await?;
                }
                Err(error) => return Err(error.into()),
            }
        }
    }
}

#[async_trait]
impl EventGateway for DaemonGateway {
    async fn subscribe_task(
        &self,
        task_id: TaskId,
    ) -> CliResult<Box<dyn EventSubscription + Send>> {
        // WHY typed: the daemon reads the filter as a bare UUID, and a
        // `TaskId` printed for `task_str` carries the `task-` prefix. WHY
        // from cursor 0: a subscription otherwise starts at the live tail,
        // and a task that already ended would show nothing.
        let stream = self
            .client
            .subscribe_events_from(SubscribeFilter::task(task_id), Some(0))
            .await?;
        Ok(Box::new(DaemonEventSubscription(stream)))
    }
}

/// Connect to the stored remote `name`, with errors that say what to fix:
/// the name, the tunnel, or the token, never "start a daemon".
async fn connect_remote(name: &str) -> CliResult<DaemonClient> {
    let endpoint = koteli_client::remotes::Remotes::user()
        .endpoint(name)
        .map_err(|error| match error {
            koteli_client::remotes::RemoteError::Unavailable(_) => {
                CliError::internal(anyhow::anyhow!(error.to_string()))
            }
            _ => CliError::InvalidInput(error.to_string()),
        })?;
    let authority = endpoint.authority();
    DaemonClient::connect_endpoint(endpoint)
        .await
        .map_err(|error| remote_connection_error(name, &authority, error))
}

fn remote_connection_error(name: &str, authority: &str, error: ClientError) -> CliError {
    match error {
        // WHY the shared line: every client words a refusal alike (I-101 M3).
        refused @ ClientError::Refused { .. } => {
            CliError::Unavailable(refused.connect_failure(Some(name)))
        }
        error => CliError::Unavailable(koteli_protocol::daemon_not_reachable(
            Some(name),
            &format!("{authority}: {error}"),
        )),
    }
}

/// A further connection to the daemon this gateway reached: a remote's
/// failure says what to fix there, as its first connection's does.
/// How long a client following a turn keeps reconnecting after its link to
/// the daemon drops (I-092, D36), and how long it waits between tries.
const RECONNECT_WINDOW: std::time::Duration = std::time::Duration::from_secs(60);
const RECONNECT_PAUSE: std::time::Duration = std::time::Duration::from_secs(1);

/// Follow `session_id` from `next` on one connection until the turn ends or
/// the link drops, passing each update on; `next` moves past each one, and
/// an update clears `lost`, the link being back.
async fn follow_once(
    client: &DaemonClient,
    session_id: &str,
    next: &mut u64,
    events: &[&str],
    deltas: &tokio::sync::mpsc::Sender<ChatSessionDelta>,
    lost: &mut Option<std::time::Instant>,
) -> Result<(), ClientError> {
    let (tx, mut rx) = tokio::sync::mpsc::channel(64);
    let from = *next;
    let attach = client.chat_session_attach_with_events(session_id, from, events, tx);
    let forward = async {
        while let Some(delta) = rx.recv().await {
            *next = delta.cursor.saturating_add(1);
            *lost = None;
            if deltas.send(delta).await.is_err() {
                break;
            }
        }
    };
    let (result, ()) = tokio::join!(attach, forward);
    result.map(|_| ())
}

/// Whether `error` says the link to the daemon dropped, not that the daemon
/// refused or failed the turn.
fn link_dropped(error: &ClientError) -> bool {
    matches!(
        error,
        ClientError::Io(_) | ClientError::ConnectionClosed | ClientError::ConnectionRefused(_)
    )
}

/// The one line a client shows when its link drops, as a retry line every
/// client already draws.
fn reconnect_notice(session_id: &str, next: u64) -> ChatSessionDelta {
    let window = RECONNECT_WINDOW.as_secs();
    let pause = RECONNECT_PAUSE.as_secs().max(1);
    ChatSessionDelta {
        session_id: session_id.to_owned(),
        cursor: next.saturating_sub(1),
        reasoning: String::new(),
        content: String::new(),
        retry: None,
        event: Some(Box::new(koteli_protocol::ChatAgentEvent::Retry(
            koteli_protocol::ChatRetryStatus {
                attempt: 1,
                max_attempts: usize::try_from(window / pause).unwrap_or(usize::MAX),
                delay_ms: RECONNECT_PAUSE.as_millis().try_into().unwrap_or(u64::MAX),
                kind: koteli_shared::error::ProviderErrorKind::Network,
                message: format!(
                    "the link to the daemon dropped; reconnecting for up to {window} s"
                ),
                reset_partial: false,
            },
        ))),
    }
}

fn map_stream_connection_error(endpoint: &DaemonEndpoint, error: ClientError) -> CliError {
    match selected_remote() {
        Some(name) => remote_connection_error(name, &endpoint.authority(), error),
        None => map_connection_error(error),
    }
}

/// A daemon not reached, or one that answered and refused this client,
/// worded as every client words it (I-101 M3); exit 3 either way.
fn map_connection_error(error: ClientError) -> CliError {
    CliError::Unavailable(error.connect_failure(None))
}

/// WHY one mapping for every request: a daemon refusal's category is the
/// exit status a script sees, so each command must read it the same way.
/// Connecting keeps its own mappings, which say what to fix.
impl From<ClientError> for CliError {
    fn from(error: ClientError) -> Self {
        match error {
            ClientError::DaemonNotFound(_)
            | ClientError::Refused { .. }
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
            ClientError::Chat(failure) => match super::setup_refusal(&failure.error) {
                Some(refusal) => refusal,
                // WHY no prefix: the failure is a sentence for the user, not
                // a fault of the daemon's (I-105 S3).
                None => CliError::internal(anyhow::anyhow!(failure)),
            },
            error => CliError::internal(anyhow::anyhow!("daemon request failed: {error}")),
        }
    }
}

#[cfg(test)]
mod remote_error_tests {
    use super::*;

    #[test]
    fn a_remote_failure_says_what_to_fix() {
        let refused = remote_connection_error(
            "home",
            "127.0.0.1:43137",
            ClientError::Refused {
                authority: "127.0.0.1:43137".into(),
                reason: "invalid daemon token".into(),
            },
        );
        assert!(refused.to_string().contains("koteli-cli pair"), "{refused}");
        assert!(!refused.to_string().contains("kotelid"), "{refused}");
        assert_eq!(refused.exit_status(), 3);
        // I-101 M3: the local daemon's refusal is named, not "not found".
        let local = map_connection_error(ClientError::Refused {
            authority: "127.0.0.1:42137".into(),
            reason: "authentication required".into(),
        });
        let text = local.to_string();
        assert!(
            text.starts_with("a daemon answered at 127.0.0.1:42137 but refused this client")
                && text.contains("koteli-cli pair")
                && !text.contains("start `kotelid`"),
            "{text}"
        );
        assert_eq!(local.exit_status(), 3);
        let unreachable = remote_connection_error(
            "home",
            "127.0.0.1:43137",
            ClientError::ConnectionRefused("127.0.0.1:43137: refused".into()),
        );
        assert!(unreachable.to_string().contains("tunnel"), "{unreachable}");
        assert_eq!(unreachable.exit_status(), 3);
    }

    #[test]
    fn a_remote_turn_root_stays_relative_and_a_local_one_is_absolute() {
        assert_eq!(turn_root_for(true, None).unwrap(), ".");
        assert_eq!(
            turn_root_for(true, Some(Path::new("crates/core"))).unwrap(),
            "crates/core"
        );
        let absolute = std::env::temp_dir();
        assert_eq!(
            turn_root_for(true, Some(&absolute))
                .unwrap_err()
                .exit_status(),
            2
        );
        let local = turn_root_for(false, None).unwrap();
        assert!(Path::new(&local).is_absolute(), "{local}");
    }
}

#[cfg(test)]
mod tests {
    use koteli_protocol::{EventGap, EventGapReason};
    use koteli_shared::event::Event;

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
            CliError::from(ClientError::ConnectionClosed),
            CliError::Unavailable(_)
        ));
        assert!(matches!(
            CliError::from(ClientError::EventGap(Box::new(gap()))),
            CliError::Unavailable(_)
        ));
        assert!(matches!(
            CliError::from(ClientError::Daemon {
                code: None,
                message: "rejected".into(),
            }),
            CliError::Internal(_)
        ));
        assert!(matches!(
            CliError::from(ClientError::Daemon {
                code: Some(ProtocolErrorCode::InvalidRequest),
                message: "bad params".into(),
            }),
            CliError::InvalidInput(_)
        ));
        assert!(matches!(
            CliError::from(ClientError::Daemon {
                code: Some(ProtocolErrorCode::MethodNotFound),
                message: "missing RPC".into(),
            }),
            CliError::Unsupported(_)
        ));
        assert!(matches!(
            CliError::from(ClientError::Daemon {
                code: Some(ProtocolErrorCode::Conflict),
                message: "conflict".into(),
            }),
            CliError::OperationFailed(_)
        ));
        // I-088 S1: a turn refused for no model is unavailable, with only
        // its setup line; any other chat failure keeps its category.
        let no_model = CliError::from(ClientError::Chat(Box::new(
            koteli_protocol::ChatFailure::from(koteli_shared::error::LLMError::provider_error(
                "",
                koteli_shared::error::ProviderErrorKind::Auth,
                None,
                None,
                "No model is set up: log in.",
            )),
        )));
        assert_eq!(no_model.exit_status(), 3);
        assert_eq!(no_model.to_string(), "No model is set up: log in.");
        assert!(matches!(
            CliError::from(ClientError::Chat(Box::new(
                koteli_protocol::ChatFailure::invalid("broken backend")
            ))),
            CliError::Internal(_)
        ));
    }

    #[tokio::test]
    async fn chat_turns_and_their_tasks_go_over_the_control_connection() {
        use koteli_protocol::frame::{recv_frame, send_frame};
        use koteli_protocol::{
            ChatConfirmationAction, ChatSessionCancelledResult, ChatSessionStatus, RequestEnvelope,
            ResponseEnvelope, RpcMethod,
        };

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = DaemonEndpoint::new("127.0.0.1", listener.local_addr().unwrap().port());
        let daemon = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut seen = Vec::new();
            for _ in 0..5 {
                let request: RequestEnvelope =
                    serde_json::from_value(recv_frame(&mut stream).await.unwrap().unwrap())
                        .unwrap();
                let result = match request.method.parse::<RpcMethod>().unwrap() {
                    RpcMethod::DaemonStatus => serde_json::json!({
                        "running_tasks": 0, "queued_tasks": 0,
                        "total_events": 0, "uptime_secs": 0
                    }),
                    RpcMethod::ChatAgentStart => serde_json::to_value(ChatSessionStartResult {
                        session_id: "turn-1".into(),
                        next_cursor: 0,
                        status: ChatSessionStatus::Running,
                        joined_task: None,
                    })
                    .unwrap(),
                    RpcMethod::ChatAgentConfirm => {
                        serde_json::to_value(ChatAgentConfirmResult { delivered: true }).unwrap()
                    }
                    RpcMethod::ChatSessionCancel => {
                        serde_json::to_value(ChatSessionCancelledResult { cancelled: true })
                            .unwrap()
                    }
                    RpcMethod::ListTasks => serde_json::json!([{
                        "id": "task-1", "description": "tidy", "kind": "code",
                        "state": "Running", "created_at": "now", "session": "conversation-1"
                    }]),
                    other => panic!("unexpected {other}"),
                };
                seen.push((request.method.clone(), request.params));
                send_frame(&mut stream, &ResponseEnvelope::ok(request.id, result))
                    .await
                    .unwrap();
            }
            seen
        });

        let gateway = DaemonGateway {
            client: DaemonClient::connect_endpoint(endpoint).await.unwrap(),
        }
        .into_chat();
        let started = gateway
            .start_agent_turn(ChatAgentStartParams {
                skill: None,
                conversation_id: "conversation-1".into(),
                root: "/project".into(),
                history: Vec::new(),
                messages: vec![koteli_protocol::ChatMessage::user("tidy")],
                retry: None,
                previous_manifest: None,
                profile: Some("build".into()),
                model_profile: None,
                model: None,
                reasoning_effort: None,
                system_prompt: None,
                allow_destructive: true,
                interactive_input: false,
                unattended: None,
            })
            .await
            .unwrap();
        assert_eq!(started.session_id, "turn-1");
        let confirmed = gateway
            .confirm_agent_tool(ChatAgentConfirmParams {
                session_id: "turn-1".into(),
                confirmation_id: "confirm-1".into(),
                action: ChatConfirmationAction::Deny,
            })
            .await
            .unwrap();
        assert!(confirmed.delivered);
        gateway.cancel_turn("conversation-1").await.unwrap();
        let tasks = gateway.list_tasks().await.unwrap();
        assert_eq!(tasks[0].session.as_deref(), Some("conversation-1"));

        let seen = daemon.await.unwrap();
        assert_eq!(seen[1].0, RpcMethod::ChatAgentStart.as_str());
        assert_eq!(seen[1].1["profile"], "build");
        assert_eq!(seen[1].1["allow_destructive"], true);
        assert_eq!(seen[2].1["confirmation_id"], "confirm-1");
        assert_eq!(seen[3].1["conversation_id"], "conversation-1");
        assert_eq!(seen[4].0, RpcMethod::ListTasks.as_str());
    }

    mod fake_daemon {
        use koteli_protocol::frame::{recv_frame, send_frame};
        use koteli_protocol::{
            EventFrame, EventGap, EventGapFrame, EventGapReason, RequestEnvelope, ResponseEnvelope,
            RpcMethod, SubscribeParams, SubscribeResult, SubscriptionFrame,
        };
        use koteli_shared::event::{Event, EventRecord};
        use tokio::net::{TcpListener, TcpStream};

        /// Answers the status probe `DaemonClient::connect_endpoint` sends.
        pub async fn answer_status(listener: &TcpListener) -> TcpStream {
            let (mut control, _) = listener.accept().await.unwrap();
            let status: RequestEnvelope =
                serde_json::from_value(recv_frame(&mut control).await.unwrap().unwrap()).unwrap();
            let result = serde_json::json!({
                "running_tasks": 0, "queued_tasks": 0, "total_events": 0, "uptime_secs": 0
            });
            send_frame(&mut control, &ResponseEnvelope::ok(status.id, result))
                .await
                .unwrap();
            control
        }

        /// Accepts one subscription as the daemon does (an unreadable filter
        /// refuses it), then sends `frames`.
        pub async fn answer_subscription(
            listener: &TcpListener,
            subscription_id: u64,
            frames: Vec<SubscriptionFrame>,
        ) -> (TcpStream, SubscribeParams) {
            let (mut events, _) = listener.accept().await.unwrap();
            let request: RequestEnvelope =
                serde_json::from_value(recv_frame(&mut events).await.unwrap().unwrap()).unwrap();
            assert_eq!(request.method, RpcMethod::Subscribe.as_str());
            let params: SubscribeParams = serde_json::from_value(request.params).unwrap();
            let response = match params.filter.validate() {
                Ok(()) => ResponseEnvelope::ok(
                    request.id,
                    serde_json::to_value(SubscribeResult {
                        subscription_id,
                        start_cursor: params.cursor.unwrap_or_default(),
                    })
                    .unwrap(),
                ),
                Err(error) => ResponseEnvelope::err(request.id, error),
            };
            send_frame(&mut events, &response).await.unwrap();
            for frame in frames {
                send_frame(&mut events, &frame).await.unwrap();
            }
            (events, params)
        }

        pub fn event(subscription_id: u64, cursor: u64, event: Event) -> SubscriptionFrame {
            SubscriptionFrame::Event(Box::new(EventFrame {
                subscription_id,
                cursor,
                event: EventRecord {
                    id: koteli_shared::id::EventId::new(),
                    timestamp: "2026-10-27T00:00:00Z".parse().unwrap(),
                    agent_id: None,
                    event,
                    reasoning: None,
                    parent_id: None,
                },
            }))
        }

        /// The gap a subscription from `requested` meets once retention
        /// dropped everything before `oldest`.
        pub fn history_gap(
            subscription_id: u64,
            requested: u64,
            last_delivered: Option<u64>,
            oldest: u64,
        ) -> SubscriptionFrame {
            SubscriptionFrame::Gap(EventGapFrame {
                subscription_id,
                gap: EventGap {
                    reason: EventGapReason::HistoryUnavailable,
                    requested_cursor: requested,
                    last_delivered_cursor: last_delivered,
                    oldest_available_cursor: oldest,
                    next_cursor: oldest + 10,
                    resync_required: true,
                },
            })
        }
    }

    async fn listen() -> std::sync::Arc<tokio::net::TcpListener> {
        std::sync::Arc::new(tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap())
    }

    async fn gateway_on(listener: &tokio::net::TcpListener) -> DaemonGateway {
        let endpoint = DaemonEndpoint::new("127.0.0.1", listener.local_addr().unwrap().port());
        DaemonGateway {
            client: DaemonClient::connect_endpoint(endpoint).await.unwrap(),
        }
    }

    #[tokio::test]
    async fn a_task_subscription_replays_history_with_a_filter_the_daemon_accepts() {
        let listener = listen().await;
        let task_id = TaskId::new();
        let daemon = tokio::spawn({
            let listener = listener.clone();
            async move {
                let control = fake_daemon::answer_status(&listener).await;
                let frames = vec![fake_daemon::event(1, 0, Event::TaskStarted(task_id))];
                let (events, params) = fake_daemon::answer_subscription(&listener, 1, frames).await;
                (control, events, params)
            }
        });

        let gateway = gateway_on(&listener).await;
        let mut subscription = gateway.subscribe_task(task_id).await.unwrap();
        let first = subscription.recv().await.unwrap().unwrap();

        assert!(matches!(first.event, Event::TaskStarted(id) if id == task_id));
        let (_control, _events, params) = daemon.await.unwrap();
        // From the oldest event, not the live tail: a finished task's
        // events are all history.
        assert_eq!(params.cursor, Some(0));
    }

    #[tokio::test]
    async fn a_pruned_history_start_restarts_at_the_oldest_retained_event() {
        let listener = listen().await;
        let task_id = TaskId::new();
        let daemon = tokio::spawn({
            let listener = listener.clone();
            async move {
                let first_control = fake_daemon::answer_status(&listener).await;
                let gap = vec![fake_daemon::history_gap(1, 0, None, 7)];
                let (first_events, _) = fake_daemon::answer_subscription(&listener, 1, gap).await;
                let control = fake_daemon::answer_status(&listener).await;
                let frames = vec![fake_daemon::event(2, 7, Event::TaskStarted(task_id))];
                let (events, params) = fake_daemon::answer_subscription(&listener, 2, frames).await;
                (first_control, first_events, control, events, params)
            }
        });

        let gateway = gateway_on(&listener).await;
        let mut subscription = gateway.subscribe_task(task_id).await.unwrap();
        let first = subscription.recv().await.unwrap().unwrap();

        assert!(matches!(first.event, Event::TaskStarted(id) if id == task_id));
        let (.., params) = daemon.await.unwrap();
        assert_eq!(params.cursor, Some(7));
    }

    #[tokio::test]
    async fn a_gap_after_events_were_shown_stays_an_error() {
        let listener = listen().await;
        let task_id = TaskId::new();
        let daemon = tokio::spawn({
            let listener = listener.clone();
            async move {
                let control = fake_daemon::answer_status(&listener).await;
                let frames = vec![
                    fake_daemon::event(1, 3, Event::TaskStarted(task_id)),
                    fake_daemon::history_gap(1, 4, Some(3), 9),
                ];
                let (events, _) = fake_daemon::answer_subscription(&listener, 1, frames).await;
                (control, events)
            }
        });

        let gateway = gateway_on(&listener).await;
        let mut subscription = gateway.subscribe_task(task_id).await.unwrap();
        subscription.recv().await.unwrap().unwrap();

        assert!(matches!(
            subscription.recv().await,
            Err(CliError::Unavailable(message)) if message.contains("gap")
        ));
        daemon.await.unwrap();
    }
}
