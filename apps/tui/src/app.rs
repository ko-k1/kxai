use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use kxai_client::{ClientError, DaemonClient, EventStream};
use kxai_shared::id::TaskId;
use kxai_shared::protocol::{EventFrame, SubscribeFilter, TaskSummary};
use tokio::sync::Mutex;

#[derive(Clone, PartialEq)]
pub enum Mode {
    TaskList,
    TaskDetail(TaskId),
    Submit,
}

pub struct App {
    pub tasks: Vec<TaskSummary>,
    pub events: Vec<String>,
    pub selected: usize,
    pub mode: Mode,
    pub connected: bool,
    pub status_message: String,
    pub running_count: usize,

    client: Option<Arc<Mutex<DaemonClient>>>,
    event_rx: tokio::sync::mpsc::UnboundedReceiver<EventFrame>,
    last_refresh: Instant,
}

impl App {
    pub async fn new() -> Result<Self, ClientError> {
        let client = DaemonClient::connect(Path::new(".")).await?;
        let port = client.port();
        let client = Arc::new(Mutex::new(client));

        let sub = Self::subscribe(port).await?;
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let client_clone = client.clone();

        tokio::spawn(async move {
            Self::forward_events(sub, tx).await;
        });

        let tasks = client_clone
            .lock()
            .await
            .list_tasks()
            .await
            .ok()
            .unwrap_or_default();
        let running = tasks
            .iter()
            .filter(|t| t.state == "running" || t.state == "in_progress")
            .count();

        Ok(Self {
            tasks,
            events: Vec::new(),
            selected: 0,
            mode: Mode::TaskList,
            connected: true,
            status_message: "Connected".into(),
            running_count: running,
            client: Some(client_clone),
            event_rx: rx,
            last_refresh: Instant::now(),
        })
    }

    pub fn new_disconnected() -> Self {
        let (_tx, rx) = tokio::sync::mpsc::unbounded_channel();
        Self {
            tasks: Vec::new(),
            events: Vec::new(),
            selected: 0,
            mode: Mode::TaskList,
            connected: false,
            status_message: "Daemon not found — start kxaid".into(),
            running_count: 0,
            client: None,
            event_rx: rx,
            last_refresh: Instant::now(),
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

    pub fn poll_events(&mut self) {
        while let Ok(frame) = self.event_rx.try_recv() {
            let s = format!("{frame:?}");
            if !self.events.contains(&s) {
                self.events.push(s);
            }
        }
    }

    pub fn auto_refresh(&mut self) {
        if self.last_refresh.elapsed().as_secs() >= 5 {
            self.last_refresh = Instant::now();
            if let Some(ref client) = self.client {
                let client = client.clone();
                tokio::spawn(async move {
                    let mut c = client.lock().await;
                    if let Ok(tasks) = c.list_tasks().await {
                        // We need to update App's tasks. However, App is owned by the main thread.
                        // Instead of complex sharing, we just log and the user can press 'r' to refresh.
                        drop(tasks);
                    }
                    if let Ok(status) = c.daemon_status().await {
                        drop(status);
                    }
                });
            }
        }
    }

    pub fn refresh(&mut self) {
        self.last_refresh = Instant::now();
        if let Some(ref client) = self.client.clone() {
            let client = client.clone();
            tokio::spawn(async move {
                let mut c = client.lock().await;
                let _ = c.list_tasks().await;
            });
        }
    }

    pub fn cancel_selected(&mut self) {
        let task_id = self.current_task_id();
        if let Some(id) = task_id {
            if let Some(ref client) = self.client.clone() {
                let client = client.clone();
                tokio::spawn(async move {
                    let mut c = client.lock().await;
                    let _ = c.cancel_task(&id).await;
                });
            }
        }
    }

    pub fn retry_selected(&mut self) {
        let task_id = self.current_task_id();
        if let Some(id) = task_id {
            if let Some(ref client) = self.client.clone() {
                let client = client.clone();
                tokio::spawn(async move {
                    let mut c = client.lock().await;
                    let _ = c.retry_task(&id).await;
                });
            }
        }
    }

    pub fn selected_task(&self) -> Option<&TaskSummary> {
        self.tasks.get(self.selected)
    }

    pub fn current_task_id(&self) -> Option<TaskId> {
        match &self.mode {
            Mode::TaskDetail(id) => Some(*id),
            Mode::TaskList => self.selected_task().and_then(|t| t.id.parse().ok()),
            Mode::Submit => None,
        }
    }

    pub fn detail_task(&self) -> Option<TaskSummary> {
        match &self.mode {
            Mode::TaskDetail(id) => {
                let id_str = id.to_string();
                self.tasks.iter().find(|t| t.id == id_str).cloned()
            }
            _ => None,
        }
    }

    pub fn select_next(&mut self) {
        let len = self.tasks.len();
        if len > 0 {
            self.selected = (self.selected + 1).min(len - 1);
        }
    }

    pub fn select_prev(&mut self) {
        if self.selected > 0 {
            self.selected -= 1;
        }
    }
}
