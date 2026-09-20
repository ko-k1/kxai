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
        let sub = client.subscribe_events(SubscribeFilter::all()).await?;
        let mut client = client;
        let tasks = client.list_tasks().await?;
        let status = client.daemon_status().await?;
        let agent_profiles = client.get_agent_profiles().await?;
        let client = Arc::new(Mutex::new(client));
        let service = DaemonService::spawn(client.clone(), sub);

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
