use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use koteli_client::discovery;
use koteli_client::{ClientError, DaemonClient};
use koteli_protocol::{DaemonEndpoint, DaemonStatusResult, SubscribeFilter, TaskSummary};
use tokio::sync::Mutex;

use super::DaemonHandle;
use super::service::DaemonService;

impl DaemonHandle {
    pub async fn connect() -> Result<(Self, Vec<TaskSummary>), ClientError> {
        let client = DaemonClient::connect(Path::new(".")).await?;
        Self::finish_connect(client).await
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

    async fn finish_connect(client: DaemonClient) -> Result<(Self, Vec<TaskSummary>), ClientError> {
        let endpoint = client.endpoint().clone();
        // WHY a probe: a live subscription starts where new events begin, so
        // the replay's frames before that cursor are history, which only
        // rebuilds the graph, as the web and GUI do.
        let live_from = client
            .subscribe_events(SubscribeFilter::all())
            .await?
            .start_cursor;
        let sub = client
            .subscribe_events_from(SubscribeFilter::all(), Some(0))
            .await?;
        let mut client = client;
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
                llm_model: status.llm_model,
                provider_status: status.provider_status,
                provider_statuses: status.provider_statuses,
                context_window: status.context_window,
                auto_compact: status.auto_compact,
                auto_compact_threshold: status.auto_compact_threshold.unwrap_or(80),
                endpoint: Some(endpoint),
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
            llm_model: None,
            provider_status: None,
            provider_statuses: HashMap::new(),
            context_window: None,
            auto_compact: true,
            auto_compact_threshold: 80,
            endpoint: None,
        }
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
            },
        );
        handle.auto_compact = auto_compact;
        handle.auto_compact_threshold = auto_compact_threshold;
        handle
    }

    pub(super) fn apply_status(&mut self, status: DaemonStatusResult) {
        self.project_root = status.project_root;
        self.llm_model = status.llm_model;
        self.provider_status = status.provider_status;
        self.provider_statuses = status.provider_statuses;
        self.context_window = status.context_window;
        self.auto_compact = status.auto_compact;
        self.auto_compact_threshold = status.auto_compact_threshold.unwrap_or(80);
    }
}
