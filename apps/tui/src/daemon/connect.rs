use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use koteli_client::discovery;
use koteli_client::{ClientError, DaemonClient};
use koteli_protocol::{
    DaemonEndpoint, DaemonStatusResult, ProtocolErrorCode, SubscribeFilter, TaskSummary,
};
use tokio::sync::Mutex;

use koteli_protocol::GraphSnapshotResult;

use super::DaemonHandle;
use super::service::DaemonService;

impl DaemonHandle {
    pub async fn connect() -> Result<(Self, Vec<TaskSummary>), ClientError> {
        let client = DaemonClient::connect(Path::new(".")).await?;
        Self::finish_connect(client).await
    }

    /// Connect to the remote daemon `name` the user stored with
    /// `koteli-cli remote add`.
    pub async fn connect_remote(name: String) -> Result<(Self, Vec<TaskSummary>), ClientError> {
        let client = DaemonClient::connect_remote(&name).await?;
        let (mut handle, tasks) = Self::finish_connect(client).await?;
        handle.remote = true;
        Ok((handle, tasks))
    }

    /// The root a turn names: `local_root` on this machine's daemon, the
    /// daemon's project root (`.`) on a remote one.
    pub fn turn_root(&self, local_root: &str) -> String {
        if self.remote {
            ".".to_owned()
        } else {
            local_root.to_owned()
        }
    }

    pub async fn connect_to(port: u16) -> Result<(Self, Vec<TaskSummary>), ClientError> {
        let client = DaemonClient::connect_endpoint(DaemonEndpoint::loopback(port)).await?;
        Self::finish_connect(client).await
    }

    pub async fn connect_path(path: &str) -> Result<(Self, Vec<TaskSummary>), ClientError> {
        let endpoint = discovery::read_endpoint_file(Path::new(path))?;
        let client = DaemonClient::connect_endpoint(endpoint).await?;
        Self::finish_connect(client).await
    }

    /// The project root of the connected daemon, on this machine; `None` for
    /// a remote one, whose paths mean nothing here.
    pub(crate) fn local_project_root(&self) -> Option<&Path> {
        self.project_root
            .as_deref()
            .filter(|_| !self.remote)
            .map(Path::new)
    }

    /// A handle with no connection to a daemon of the project at `root`, for
    /// tests of the app.
    #[cfg(test)]
    pub(crate) fn disconnected_from(root: &Path) -> Self {
        Self {
            project_root: Some(root.to_string_lossy().into_owned()),
            ..Self::disconnected()
        }
    }

    /// A remote daemon's handle with no connection, for tests of the app.
    #[cfg(test)]
    pub(crate) fn disconnected_remote() -> Self {
        Self {
            remote: true,
            ..Self::disconnected()
        }
    }

    async fn finish_connect(
        mut client: DaemonClient,
    ) -> Result<(Self, Vec<TaskSummary>), ClientError> {
        let endpoint = client.endpoint().clone();
        // The daemon's graph, then the events after it.
        let (graph_snapshot, live_from, sub) = match client.graph_snapshot().await {
            Ok(snapshot) => {
                let live_from = snapshot.next_cursor;
                let sub = client
                    .subscribe_events_from(SubscribeFilter::all(), Some(live_from))
                    .await?;
                (Some(snapshot), live_from, sub)
            }
            // WHY: a daemon from before the graph API; its retained history
            // rebuilds the graph instead. A live subscription starts where
            // new events begin, so the replay's frames before that cursor
            // are history, which only rebuilds the graph.
            Err(ClientError::Daemon {
                code: Some(ProtocolErrorCode::MethodNotFound),
                ..
            }) => {
                let live_from = client
                    .subscribe_events(SubscribeFilter::all())
                    .await?
                    .start_cursor;
                let sub = client
                    .subscribe_events_from(SubscribeFilter::all(), Some(0))
                    .await?;
                (None, live_from, sub)
            }
            Err(error) => return Err(error),
        };
        let tasks = client.list_tasks().await?;
        let status = client.daemon_status().await?;
        let agent_profiles = client.get_agent_profiles().await?;
        let client = Arc::new(Mutex::new(client));
        let service = DaemonService::spawn(client.clone(), sub, live_from);

        Ok((
            Self {
                client: Some(client),
                service,
                last_refresh: Instant::now(),
                pending_error: None,
                project_root: status.project_root,
                agent_profiles,
                llm_provider: status.llm_provider,
                llm_model: status.llm_model,
                default_agent: status.default_agent,
                provider_status: status.provider_status,
                provider_statuses: status.provider_statuses,
                context_window: status.context_window,
                auto_compact: status.auto_compact,
                auto_compact_threshold: status.auto_compact_threshold.unwrap_or(80),
                endpoint: Some(endpoint),
                graph_snapshot,
                remote: false,
            },
            tasks,
        ))
    }

    pub fn disconnected() -> Self {
        Self {
            client: None,
            service: DaemonService::disconnected(),
            last_refresh: Instant::now(),
            pending_error: None,
            project_root: None,
            agent_profiles: HashMap::new(),
            llm_provider: None,
            llm_model: None,
            default_agent: None,
            provider_status: None,
            provider_statuses: HashMap::new(),
            context_window: None,
            auto_compact: true,
            auto_compact_threshold: 80,
            endpoint: None,
            graph_snapshot: None,
            remote: false,
        }
    }

    /// The daemon's graph as this connection found it, once; none from a
    /// daemon without the graph API.
    pub fn take_graph_snapshot(&mut self) -> Option<GraphSnapshotResult> {
        self.graph_snapshot.take()
    }

    /// A disconnected handle reporting `profiles`, as a connection would.
    #[cfg(test)]
    pub(crate) fn with_test_profiles(
        profiles: HashMap<String, koteli_protocol::AgentProfileEntry>,
    ) -> Self {
        let mut handle = Self::disconnected();
        handle.agent_profiles = profiles;
        handle
    }

    /// A disconnected handle reporting one agent profile's context window and
    /// the daemon's auto-compaction defaults, as a connection would.
    #[cfg(test)]
    pub(crate) fn with_test_limits(
        profile: &str,
        context_window: Option<u64>,
        auto_compact: bool,
        auto_compact_threshold: u8,
    ) -> Self {
        let mut handle = Self::disconnected();
        handle.agent_profiles.insert(
            profile.to_owned(),
            koteli_protocol::AgentProfileEntry {
                name: profile.to_owned(),
                description: String::new(),
                provider: "mock".into(),
                model: "offline".into(),
                context_window,
                tool_permissions: koteli_shared::task::ToolPermissions::default(),
                reasoning: None,
            },
        );
        handle.auto_compact = auto_compact;
        handle.auto_compact_threshold = auto_compact_threshold;
        handle
    }

    /// A disconnected handle reporting `status`, as a connection would.
    #[cfg(test)]
    pub(crate) fn with_test_status(status: DaemonStatusResult) -> Self {
        let mut handle = Self::disconnected();
        handle.apply_status(status);
        handle
    }

    /// A disconnected handle reporting `default_agent`, as a connection would.
    #[cfg(test)]
    pub(crate) fn with_test_default_agent(default_agent: &str) -> Self {
        let mut handle = Self::disconnected();
        handle.default_agent = Some(default_agent.to_owned());
        handle
    }

    pub(super) fn apply_status(&mut self, status: DaemonStatusResult) {
        self.project_root = status.project_root;
        self.llm_provider = status.llm_provider;
        self.llm_model = status.llm_model;
        self.provider_status = status.provider_status;
        self.provider_statuses = status.provider_statuses;
        self.context_window = status.context_window;
        self.auto_compact = status.auto_compact;
        self.auto_compact_threshold = status.auto_compact_threshold.unwrap_or(80);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex as StdMutex;

    use koteli_protocol::frame::{recv_frame, send_frame};
    use koteli_protocol::{RequestEnvelope, ResponseEnvelope, RpcMethod, SubscribeParams};
    use tokio::net::TcpListener;

    use super::*;

    #[test]
    fn a_remote_daemon_gets_its_project_root_as_the_turn_root() {
        let mut handle = DaemonHandle::disconnected();
        assert_eq!(handle.turn_root("/home/me/project"), "/home/me/project");
        handle.remote = true;
        assert_eq!(handle.turn_root("/home/me/project"), ".");
    }

    /// I-088 S2: the setup line is offered only while the daemon reports no
    /// provider; a refreshed status with a model (a pick) takes it away.
    #[test]
    fn the_setup_hint_lasts_while_the_daemon_reports_no_model() {
        let status = |provider: Option<&str>| -> DaemonStatusResult {
            serde_json::from_value(serde_json::json!({
                "running_tasks": 0,
                "queued_tasks": 0,
                "total_events": 0,
                "uptime_secs": 0,
                "llm_provider": provider,
                "provider_status": {
                    "provider": "",
                    "state": "invalid_config",
                    "last_error_kind": "auth",
                    "last_error_message": "No model is set up: log in first.",
                    "updated_at": "2026-12-07T00:00:00Z"
                }
            }))
            .unwrap()
        };
        let mut handle = DaemonHandle::disconnected();
        assert_eq!(handle.model_setup_hint(), None);

        handle.apply_status(status(None));
        assert_eq!(
            handle.model_setup_hint(),
            Some("No model is set up: log in first.")
        );

        handle.apply_status(status(Some("lm-studio")));
        assert_eq!(handle.model_setup_hint(), None);
    }

    /// The cursors each subscription asked for (`None` for the live tail).
    type Subscriptions = Arc<StdMutex<Vec<Option<u64>>>>;

    /// A daemon with an empty task list whose graph, when it has the graph
    /// API, holds one agent as of cursor 5; a live tail starts at 9.
    async fn fake_daemon(listener: TcpListener, graph_api: bool, subscriptions: Subscriptions) {
        while let Ok((mut stream, _)) = listener.accept().await {
            let subscriptions = subscriptions.clone();
            tokio::spawn(async move {
                while let Ok(Some(value)) = recv_frame(&mut stream).await {
                    let request: RequestEnvelope = serde_json::from_value(value).unwrap();
                    let result = match request.method.parse::<RpcMethod>() {
                        Ok(RpcMethod::GraphSnapshot) if graph_api => serde_json::json!({
                            "next_cursor": 5,
                            "complete": true,
                            "sessions": [],
                            "nodes": [{
                                "id": "agent-01a17c86-ca2f-7722-b848-a48832948031",
                                "label": "implement",
                                "title": "edit src/lib.rs",
                                "task_id": "task-01a17c86-ca2f-7722-b848-a4ab6b07f22c",
                                "state": "thinking",
                                "control": "running",
                                "steerable": true,
                                "latest_line": "reading",
                                "metrics": {"model_calls": 1, "tokens": 900, "estimated": false}
                            }]
                        }),
                        Ok(RpcMethod::GraphSnapshot) => {
                            let refused = ResponseEnvelope::coded_err(
                                request.id,
                                ProtocolErrorCode::MethodNotFound,
                                "unknown RPC method \"graph.snapshot\"",
                            );
                            send_frame(&mut stream, &refused).await.unwrap();
                            continue;
                        }
                        Ok(RpcMethod::Subscribe) => {
                            let params: SubscribeParams =
                                serde_json::from_value(request.params).unwrap();
                            subscriptions.lock().unwrap().push(params.cursor);
                            serde_json::json!({
                                "subscription_id": 1,
                                "start_cursor": params.cursor.unwrap_or(9)
                            })
                        }
                        Ok(RpcMethod::ListTasks) => serde_json::json!([]),
                        Ok(RpcMethod::GetAgentProfiles) => serde_json::json!({}),
                        Ok(RpcMethod::DaemonStatus) => serde_json::json!({
                            "running_tasks": 0,
                            "queued_tasks": 0,
                            "total_events": 9,
                            "uptime_secs": 0
                        }),
                        other => panic!("unexpected request {other:?}"),
                    };
                    send_frame(&mut stream, &ResponseEnvelope::ok(request.id, result))
                        .await
                        .unwrap();
                }
            });
        }
    }

    async fn connect(graph_api: bool) -> (DaemonHandle, Vec<Option<u64>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let subscriptions = Subscriptions::default();
        tokio::spawn(fake_daemon(listener, graph_api, subscriptions.clone()));
        let (handle, _) = DaemonHandle::connect_to(port).await.unwrap();
        let asked = subscriptions.lock().unwrap().clone();
        (handle, asked)
    }

    #[tokio::test]
    async fn connecting_starts_from_the_daemons_graph_and_the_events_after_it() {
        let (mut handle, subscriptions) = connect(true).await;

        assert_eq!(subscriptions, [Some(5)]);
        let snapshot = handle.take_graph_snapshot().expect("the daemon's graph");
        assert_eq!(snapshot.nodes.len(), 1);
        assert!(handle.take_graph_snapshot().is_none(), "taken once");
    }

    #[tokio::test]
    async fn a_daemon_without_the_graph_api_is_replayed_from_its_history() {
        let (mut handle, subscriptions) = connect(false).await;

        assert_eq!(subscriptions, [None, Some(0)]);
        assert!(handle.take_graph_snapshot().is_none());
    }
}
