use std::sync::Arc;

use kxai_core::chat::ChatConfig;
use kxai_shared::id::TaskId;

use crate::daemon::DaemonHandle;
use crate::model::{
    chat::ChatModel, submit::SubmitForm, tasks::TaskListModel, Mode,
};

pub struct App {
    pub mode: Mode,
    pub connected: bool,
    pub status_message: String,
    pub thinking_wave_phase: f64,

    pub tasks: TaskListModel,
    pub submit: SubmitForm,
    pub chat_model: Option<ChatModel>,

    pub daemon: DaemonHandle,

    pub current_dir: String,
    pub token_usage: u64,
    pub max_tokens: u64,
}

impl App {
    pub async fn new() -> Result<Self, kxai_client::ClientError> {
        let (daemon, tasks) = DaemonHandle::connect().await?;

        let current_dir = std::env::current_dir()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();

        Ok(Self {
            mode: Mode::TaskList,
            connected: true,
            status_message: "Connected".into(),
            thinking_wave_phase: 0.0,
            tasks: TaskListModel { tasks, ..TaskListModel::new() },
            submit: SubmitForm::new(),
            chat_model: None,
            daemon,
            current_dir,
            token_usage: 0,
            max_tokens: 200_000,
        })
    }

    pub fn new_disconnected() -> Self {
        let current_dir = std::env::current_dir()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();

        Self {
            mode: Mode::TaskList,
            connected: false,
            status_message: "Daemon not found — start kxaid".into(),
            thinking_wave_phase: 0.0,
            tasks: TaskListModel::new(),
            submit: SubmitForm::new(),
            chat_model: None,
            daemon: DaemonHandle::disconnected(),
            current_dir,
            token_usage: 0,
            max_tokens: 200_000,
        }
    }

    pub fn switch_to_chat(&mut self) {
        if self.chat_model.is_none() {
            let backend: Arc<dyn kxai_core::chat::ChatBackend> = load_chat_backend();
            let root = std::env::current_dir()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            let tools = kxai_infrastructure::chat_tools::builtin_tools(&root);
            let config = ChatConfig {
                allow_destructive: true,
                ..ChatConfig::default()
            };
            self.chat_model = Some(ChatModel::new(backend, tools, config));
        }
        self.mode = Mode::Chat;
    }

    pub fn current_task_id(&self) -> Option<TaskId> {
        match &self.mode {
            Mode::TaskDetail(id) => Some(*id),
            Mode::TaskList => self.tasks.selected_task().and_then(|t| t.id.parse().ok()),
            Mode::Submit | Mode::Chat => None,
        }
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
