use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Instant;

use kxai_client::discovery;
use kxai_client::{ClientError, DaemonClient};
use kxai_shared::protocol::{DaemonInfo, TaskSummary};
use tokio::sync::Mutex;

use super::DaemonHandle;

impl DaemonHandle {
    pub async fn connect() -> Result<(Self, Vec<TaskSummary>), ClientError> {
        let client = DaemonClient::connect(Path::new(".")).await?;
        Self::finish_connect(client).await
    }

    pub async fn connect_to(port: u16) -> Result<(Self, Vec<TaskSummary>), ClientError> {
        Self::connect_with_info(DaemonInfo {
            port,
            pid: 0,
            version: "unknown".into(),
        })
        .await
    }

    pub async fn connect_path(path: &str) -> Result<(Self, Vec<TaskSummary>), ClientError> {
        let info = discovery::read_port_file(Path::new(path))?;
        Self::connect_with_info(info).await
    }

    async fn connect_with_info(info: DaemonInfo) -> Result<(Self, Vec<TaskSummary>), ClientError> {
        let client = DaemonClient::connect_to("127.0.0.1", info.port).await?;
        Self::finish_connect(client).await
    }

    async fn finish_connect(client: DaemonClient) -> Result<(Self, Vec<TaskSummary>), ClientError> {
        let port = client.port();
        let client = Arc::new(Mutex::new(client));

        let sub = Self::subscribe(port).await?;
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();

        tokio::spawn(async move {
            Self::forward_events(sub, tx).await;
        });

        let tasks = client
            .lock()
            .await
            .list_tasks()
            .await
            .ok()
            .unwrap_or_default();

        let status = client.lock().await.daemon_status().await.ok();

        let project_root = status.as_ref().and_then(|s| s.project_root.clone());
        let llm_model = status.as_ref().and_then(|s| s.llm_model.clone());
        let provider_status = status.as_ref().and_then(|s| s.provider_status.clone());
        let provider_statuses = status
            .as_ref()
            .map(|status| status.provider_statuses.clone())
            .unwrap_or_default();
        let context_window = status.as_ref().and_then(|s| s.context_window);
        let auto_compact = status.as_ref().is_some_and(|s| s.auto_compact);
        let auto_compact_threshold = status
            .as_ref()
            .and_then(|s| s.auto_compact_threshold)
            .unwrap_or(80);

        let agent_profiles = client
            .lock()
            .await
            .get_agent_profiles()
            .await
            .unwrap_or_default();

        Ok((
            Self {
                client: Some(client),
                event_rx: rx,
                pending_tasks: Arc::new(StdMutex::new(None)),
                last_refresh: Instant::now(),
                project_root,
                agent_profiles,
                llm_model,
                provider_status,
                provider_statuses,
                context_window,
                auto_compact,
                auto_compact_threshold,
                port: Some(port),
            },
            tasks,
        ))
    }

    pub fn disconnected() -> Self {
        let (_tx, rx) = tokio::sync::mpsc::unbounded_channel();
        Self {
            client: None,
            event_rx: rx,
            pending_tasks: Arc::new(StdMutex::new(None)),
            last_refresh: Instant::now(),
            project_root: None,
            agent_profiles: HashMap::new(),
            llm_model: None,
            provider_status: None,
            provider_statuses: HashMap::new(),
            context_window: None,
            auto_compact: true,
            auto_compact_threshold: 80,
            port: None,
        }
    }
}
