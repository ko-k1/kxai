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
        let llm_provider = status.as_ref().and_then(|s| s.llm_provider.clone());
        let llm_api_key = status.as_ref().and_then(|s| s.llm_api_key.clone());
        let llm_model = status.as_ref().and_then(|s| s.llm_model.clone());
        let llm_base_url = status.as_ref().and_then(|s| s.llm_base_url.clone());
        let llm_temperature = status.as_ref().and_then(|s| s.llm_temperature);
        let provider_status = status.as_ref().and_then(|s| s.provider_status.clone());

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
                llm_provider,
                llm_api_key,
                llm_model,
                llm_base_url,
                llm_temperature,
                provider_status,
            },
            tasks,
        ))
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
        let llm_provider = status.as_ref().and_then(|s| s.llm_provider.clone());
        let llm_api_key = status.as_ref().and_then(|s| s.llm_api_key.clone());
        let llm_model = status.as_ref().and_then(|s| s.llm_model.clone());
        let llm_base_url = status.as_ref().and_then(|s| s.llm_base_url.clone());
        let llm_temperature = status.as_ref().and_then(|s| s.llm_temperature);
        let provider_status = status.as_ref().and_then(|s| s.provider_status.clone());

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
                llm_provider,
                llm_api_key,
                llm_model,
                llm_base_url,
                llm_temperature,
                provider_status,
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
            llm_provider: None,
            llm_api_key: None,
            llm_model: None,
            llm_base_url: None,
            llm_temperature: None,
            provider_status: None,
        }
    }
}
