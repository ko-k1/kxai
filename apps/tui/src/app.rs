use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use kxai_client::{ClientError, DaemonClient, EventStream};
use kxai_infrastructure::thinking::{ThinkingAnimation, ThinkingPattern};
use kxai_shared::event::Event;
use kxai_shared::id::TaskId;
use kxai_shared::protocol::{EventFrame, SubscribeFilter, TaskSummary};
use tokio::sync::Mutex;

use crate::chat_ui::ChatUi;

#[derive(Clone, PartialEq)]
pub enum Mode {
    TaskList,
    TaskDetail(TaskId),
    Submit,
    Chat,
}

#[derive(Clone, Copy, PartialEq)]
pub enum FocusField {
    Description,
    Targets,
}

pub struct App {
    pub tasks: Vec<TaskSummary>,
    pub events: Vec<String>,
    pub selected: usize,
    pub mode: Mode,
    pub connected: bool,
    pub status_message: String,
    pub description: String,
    pub targets: String,
    pub focus_field: FocusField,
    pub chat_ui: Option<ChatUi>,
    pub thinking_buffer: Option<String>,
    pub think_event_index: Option<usize>,
    pub thinking_animation: Option<ThinkingAnimation>,
    pub thinking_display: Option<String>,
    pub think_tick: u64,
    pub thinking_wave_phase: f64,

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
        Ok(Self {
            tasks,
            events: Vec::new(),
            selected: 0,
            mode: Mode::TaskList,
            connected: true,
            status_message: "Connected".into(),
            description: String::new(),
            targets: String::new(),
            focus_field: FocusField::Description,
            chat_ui: None,
            thinking_buffer: None,
            think_event_index: None,
            thinking_animation: None,
            thinking_display: None,
            think_tick: 0,
            thinking_wave_phase: 0.0,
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
            description: String::new(),
            targets: String::new(),
            focus_field: FocusField::Description,
            chat_ui: None,
            thinking_buffer: None,
            think_event_index: None,
            thinking_animation: None,
            thinking_display: None,
            think_tick: 0,
            thinking_wave_phase: 0.0,
            client: None,
            event_rx: rx,
            last_refresh: Instant::now(),
        }
    }

    pub fn reset_form(&mut self) {
        self.description.clear();
        self.targets.clear();
        self.focus_field = FocusField::Description;
    }

    pub fn switch_to_chat(&mut self) {
        if self.chat_ui.is_none() {
            let backend: Arc<dyn kxai_core::chat::ChatBackend> = load_chat_backend();
            let root = std::env::current_dir()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            let tools = kxai_infrastructure::chat_tools::builtin_tools(&root);
            let config = kxai_core::chat::ChatConfig {
                allow_destructive: true,
                ..kxai_core::chat::ChatConfig::default()
            };
            self.chat_ui = Some(ChatUi::with_config(backend, tools, config));
        }
        self.mode = Mode::Chat;
    }

    pub fn submit_task_to_daemon(&mut self) {
        if self.description.is_empty() {
            self.status_message = "Cannot submit: description is empty".into();
            return;
        }
        let desc = self.description.clone();
        let targets_str = self.targets.clone();
        self.reset_form();
        if let Some(ref client) = self.client.clone() {
            self.status_message = format!("Submitting task: {desc}");
            let client = client.clone();
            tokio::spawn(async move {
                let targets: Vec<&str> = targets_str
                    .lines()
                    .map(|l| l.trim())
                    .filter(|l| !l.is_empty())
                    .collect();
                let mut c = client.lock().await;
                let _ = c.submit_task(&desc, &targets, "auto", None).await;
            });
        } else {
            self.status_message = "Cannot submit: daemon not connected (start kxaid)".into();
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

    pub fn advance_thinking(&mut self) {
        self.thinking_wave_phase += 0.7;
        if self.thinking_wave_phase > std::f64::consts::TAU {
            self.thinking_wave_phase -= std::f64::consts::TAU;
        }
        if self.thinking_animation.is_some() {
            self.think_tick += 1;
            let spinner = self.thinking_animation.as_mut().unwrap().next();
            let text = self.thinking_display.as_deref().unwrap_or("Agent thinking...");
            let display = format!("{spinner} {text}");
            if let Some(idx) = self.think_event_index
                && idx < self.events.len()
            {
                self.events[idx] = display;
            }
        }
        if let Some(ref mut chat) = self.chat_ui {
            chat.advance_thinking();
        }
    }

    pub fn poll_events(&mut self) {
        if let Some(ref mut chat) = self.chat_ui {
            chat.poll_events();
        }
        while let Ok(frame) = self.event_rx.try_recv() {
            match &frame.event.event {
                Event::AIThinkStarted { .. } => {
                    self.thinking_buffer = Some(String::new());
                    self.thinking_animation = Some(ThinkingAnimation::new(ThinkingPattern::Spinner));
                    self.thinking_display = Some("Agent thinking...".into());
                    self.think_tick = 0;
                    let display = format!("{} Agent thinking...", self.thinking_animation.as_mut().unwrap().next());
                    self.events.push(display);
                    self.think_event_index = Some(self.events.len() - 1);
                }
                Event::AIThinkToken { token, .. } => {
                    if let Some(buf) = &mut self.thinking_buffer {
                        buf.push_str(token);
                        let truncated = truncate(buf, 600);
                        self.thinking_display = Some(truncated.clone());
                        let spinner = self.thinking_animation.as_mut().map_or("", |a| a.current());
                        let display = format!("{spinner} {truncated}");
                        if let Some(idx) = self.think_event_index
                            && idx < self.events.len()
                        {
                            self.events[idx] = display;
                        }
                    }
                }
                Event::AIThinkCompleted { .. } => {
                    let reasoning = frame.event.reasoning.as_deref().unwrap_or("").to_string();
                    let final_text = if !reasoning.is_empty() {
                        truncate(&reasoning, 800).to_string()
                    } else if let Some(buf) = &self.thinking_buffer {
                        let text = buf.trim();
                        if text.is_empty() {
                            "Agent finished thinking".into()
                        } else {
                            truncate(text, 800).to_string()
                        }
                    } else {
                        "Agent finished thinking".into()
                    };
                    if let Some(idx) = self.think_event_index
                        && idx < self.events.len()
                    {
                        self.events[idx] = final_text;
                    } else {
                        self.events.push(final_text);
                    }
                    self.thinking_buffer = None;
                    self.think_event_index = None;
                    self.thinking_animation = None;
                    self.thinking_display = None;
                }
                _ => {
                    let s = frame.event.event.format_readable_with_reasoning(
                        frame.event.reasoning.as_deref(),
                    );
                    if !s.is_empty() && !self.events.contains(&s) {
                        self.events.push(s);
                    }
                }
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
                        drop(tasks);
                    }
                    if let Ok(_status) = c.daemon_status().await {}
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
        if let Some(id) = task_id
            && let Some(ref client) = self.client.clone()
        {
            let client = client.clone();
            tokio::spawn(async move {
                let mut c = client.lock().await;
                let _ = c.cancel_task(&id).await;
            });
        }
    }

    pub fn retry_selected(&mut self) {
        let task_id = self.current_task_id();
        if let Some(id) = task_id
            && let Some(ref client) = self.client.clone()
        {
            let client = client.clone();
            tokio::spawn(async move {
                let mut c = client.lock().await;
                let _ = c.retry_task(&id).await;
            });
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
            Mode::Chat => None,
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

    pub fn is_thinking(&self) -> bool {
        self.thinking_buffer.is_some()
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        s.to_string()
    } else {
        format!("{}...\n   [truncated, {} more chars]", &s[..max], s.len() - max)
    }
}

fn load_chat_backend() -> Arc<dyn kxai_core::chat::ChatBackend> {
    let backend = load_chat_config()
        .and_then(|cfg| {
            let provider = cfg.llm_provider.as_deref().unwrap_or("mock");
            kxai_infrastructure::llm::provider::create_backend(
                provider,
                cfg.llm_api_key,
                cfg.llm_model.as_deref(),
                cfg.llm_base_url.as_deref(),
                cfg.llm_temperature.unwrap_or(0.7),
            )
            .ok()
            .map(|(b, _)| b)
        })
        .unwrap_or_else(|| Box::new(kxai_infrastructure::llm::MockBackend));
    Arc::new(kxai_infrastructure::chat::SamplingChatBackend(backend))
}

fn load_chat_config() -> Option<ChatCfg> {
    let cwd = std::env::current_dir().ok()?;
    let project_root = kxai_client::discovery::find_project_root(&cwd)?;
    let contents = std::fs::read_to_string(project_root.join(".kxai/kxai.toml")).ok()?;
    toml::from_str(&contents).ok()
}

#[derive(serde::Deserialize)]
struct ChatCfg {
    llm_provider: Option<String>,
    llm_api_key: Option<String>,
    llm_model: Option<String>,
    llm_base_url: Option<String>,
    llm_temperature: Option<f64>,
}
