use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Instant;

use kxai_client::discovery;
use kxai_client::{ClientError, DaemonClient, EventStream};
use kxai_shared::event::Event;
use kxai_shared::id::TaskId;
use kxai_shared::protocol::{
    AgentProfileEntry, DaemonInfo, EventFrame, ProviderStatus, SubmitTaskParams, SubscribeFilter,
    TaskSummary,
};
use tokio::sync::Mutex;

use crate::model::tasks::TaskListModel;

pub struct DaemonHandle {
    client: Option<Arc<Mutex<DaemonClient>>>,
    event_rx: tokio::sync::mpsc::UnboundedReceiver<EventFrame>,
    pending_tasks: Arc<StdMutex<Option<Vec<TaskSummary>>>>,
    last_refresh: Instant,
    project_root: Option<String>,
    agent_profiles: HashMap<String, AgentProfileEntry>,
    llm_provider: Option<String>,
    llm_api_key: Option<String>,
    llm_model: Option<String>,
    llm_base_url: Option<String>,
    llm_temperature: Option<f64>,
    provider_status: Option<ProviderStatus>,
}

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

    pub fn get_project_root(&self) -> Option<&str> {
        self.project_root.as_deref()
    }

    pub fn get_agent_profiles(&self) -> &HashMap<String, AgentProfileEntry> {
        &self.agent_profiles
    }

    pub fn get_llm_provider(&self) -> Option<&str> {
        self.llm_provider.as_deref()
    }

    pub fn get_llm_api_key(&self) -> Option<&str> {
        self.llm_api_key.as_deref()
    }

    pub fn get_llm_model(&self) -> Option<&str> {
        self.llm_model.as_deref()
    }

    pub fn get_llm_base_url(&self) -> Option<&str> {
        self.llm_base_url.as_deref()
    }

    pub fn get_llm_temperature(&self) -> Option<f64> {
        self.llm_temperature
    }

    pub fn get_provider_status(&self) -> Option<&ProviderStatus> {
        self.provider_status.as_ref()
    }

    pub fn daemon_client(&self) -> Option<Arc<tokio::sync::Mutex<DaemonClient>>> {
        self.client.clone()
    }

    pub fn poll_events(&mut self, tasks: &mut TaskListModel, token_usage: &mut u64) {
        while let Ok(frame) = self.event_rx.try_recv() {
            match &frame.event.event {
                Event::TaskCreated(_)
                | Event::TaskStarted(_)
                | Event::TaskCompleted(_, _)
                | Event::TaskFailed(_, _) => {
                    self.auto_refresh_now();
                }
                Event::AIThinkStarted { .. } => {
                    tasks.start_thinking();
                }
                Event::AIThinkToken { token, .. } => {
                    tasks.add_think_token(token);
                }
                Event::AIThinkCompleted {
                    token_usage: usage, ..
                } => {
                    *token_usage = token_usage.saturating_add(*usage);
                    let reasoning = frame.event.reasoning.as_deref().unwrap_or("").to_string();
                    tasks.finish_thinking(reasoning);
                }
                Event::AgentNodeSpawned {
                    id,
                    parent_id,
                    label,
                    task_id,
                } => {
                    tasks
                        .graph
                        .add_node(*id, *parent_id, label, &task_id.to_string());
                }
                Event::AgentNodeThinking { id, step } => {
                    tasks.graph.add_thinking_step(*id, step);
                }
                Event::AgentNodeToolCall {
                    id,
                    tool,
                    args: _,
                    result,
                } => {
                    tasks.graph.add_tool_call(*id, tool, "", result);
                }
                Event::AgentNodeOutput { id, summary } => {
                    tasks.graph.set_output(*id, summary);
                }
                _ => {
                    let s = frame
                        .event
                        .event
                        .format_readable_with_reasoning(frame.event.reasoning.as_deref());
                    tasks.push_event(&s);
                }
            }
        }

        if let Ok(mut pending) = self.pending_tasks.try_lock()
            && let Some(new_tasks) = pending.take()
        {
            tasks.tasks = new_tasks;
        }
    }

    pub fn auto_refresh(&mut self) {
        if self.last_refresh.elapsed().as_secs() >= 5 {
            self.auto_refresh_now();
        }
    }

    fn auto_refresh_now(&mut self) {
        self.last_refresh = Instant::now();
        if let Some(ref client) = self.client {
            let client = client.clone();
            let pending = self.pending_tasks.clone();
            tokio::spawn(async move {
                let mut c = client.lock().await;
                if let Ok(list) = c.list_tasks().await
                    && let Ok(mut p) = pending.lock()
                {
                    *p = Some(list);
                }
                let _ = c.daemon_status().await;
            });
        }
    }

    pub fn refresh(&mut self) {
        self.auto_refresh_now();
    }

    pub fn cancel_task(&self, id: &TaskId) {
        if let Some(ref client) = self.client.clone() {
            let client = client.clone();
            let id = *id;
            tokio::spawn(async move {
                let mut c = client.lock().await;
                let _ = c.cancel_task(&id).await;
            });
        }
    }

    pub fn retry_task(&self, id: &TaskId) {
        if let Some(ref client) = self.client.clone() {
            let client = client.clone();
            let id = *id;
            tokio::spawn(async move {
                let mut c = client.lock().await;
                let _ = c.retry_task(&id).await;
            });
        }
    }

    pub fn submit_task(&self, description: &str, targets: &str) {
        if let Some(ref client) = self.client.clone() {
            let desc = description.to_string();
            let targets_str = targets.to_string();
            let client = client.clone();
            tokio::spawn(async move {
                let targets_list: Vec<&str> = targets_str
                    .lines()
                    .map(|l| l.trim())
                    .filter(|l| !l.is_empty())
                    .collect();
                let mut c = client.lock().await;
                let _ = c
                    .submit_task(SubmitTaskParams::new(
                        &desc,
                        targets_list.iter().copied(),
                        "auto",
                    ))
                    .await;
            });
        }
    }

    async fn subscribe(port: u16) -> Result<EventStream, ClientError> {
        let c = DaemonClient::connect_to("127.0.0.1", port).await?;
        c.subscribe_events(SubscribeFilter::all()).await
    }

    async fn forward_events(
        mut sub: EventStream,
        tx: tokio::sync::mpsc::UnboundedSender<EventFrame>,
    ) {
        loop {
            match sub.recv().await {
                Ok(Some(frame)) => {
                    if tx.send(frame).is_err() {
                        break;
                    }
                }
                Ok(None) => break,
                Err(_) => break,
            }
        }
    }
}
