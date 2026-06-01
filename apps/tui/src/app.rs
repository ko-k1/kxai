use std::path::Path;
use std::sync::Arc;

use kxai_core::chat::{ChatBackend, ChatConfig};
use kxai_shared::id::TaskId;

use crate::daemon::DaemonHandle;
use crate::model::{
    chat::{AgentType, ChatModel}, submit::SubmitForm, tasks::TaskListModel, ManualConnectField, Mode,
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

    pub manual_port: String,
    pub manual_path: String,
    pub manual_focus: ManualConnectField,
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
            manual_port: String::new(),
            manual_path: String::new(),
            manual_focus: ManualConnectField::Port,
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
            manual_port: String::new(),
            manual_path: String::new(),
            manual_focus: ManualConnectField::Port,
        }
    }

    pub fn switch_to_chat(&mut self) {
        let agent_type = AgentType::Ask;
        if self.chat_model.is_none() {
            let root = std::env::current_dir()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            let project_root = kxai_client::discovery::find_project_root(Path::new(&root));
            if let Some((backend, model_name, system_prompt)) = project_root
                .as_ref()
                .and_then(|pr| load_agent_backend(agent_type, pr))
            {
                let tools = load_agent_tools(agent_type, &root);
                let config = ChatConfig {
                    allow_destructive: agent_type.allows_write(),
                    system_prompt,
                    ..Default::default()
                };
                let mut chat = ChatModel::new(backend, tools, config);
                chat.current_agent = agent_type;
                chat.model_name = model_name;
                self.chat_model = Some(chat);
                self.mode = Mode::Chat;
            } else {
                self.status_message = "No LLM provider configured. Set --llm-provider or configure .kxai/kxai.toml".into();
            }
        } else if let Some(chat) = self.chat_model.as_mut() {
            chat.current_agent = agent_type;
            self.mode = Mode::Chat;
        }
    }

    pub fn switch_active_agent(&mut self, agent_type: AgentType) {
        let chat = match self.chat_model.as_mut() {
            Some(c) => c,
            None => {
                self.switch_to_chat();
                if let Some(c) = self.chat_model.as_mut() {
                    c.current_agent = agent_type;
                }
                return;
            }
        };

        let root = std::env::current_dir()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let project_root = kxai_client::discovery::find_project_root(Path::new(&root));
        if let Some((backend, model_name, system_prompt)) = project_root
            .as_ref()
            .and_then(|pr| load_agent_backend(agent_type, pr))
        {
            let tools = load_agent_tools(agent_type, &root);
            let config = ChatConfig {
                allow_destructive: agent_type.allows_write(),
                system_prompt,
                ..Default::default()
            };
            chat.switch_agent(backend, tools, config, model_name);
            chat.current_agent = agent_type;
        } else {
            self.status_message = "No LLM provider configured for this agent".into();
        }
    }

    pub fn retry_connect_default(&mut self) {
        let (daemon, tasks) = match tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(DaemonHandle::connect())
        }) {
            Ok(result) => result,
            Err(_) => return,
        };
        self.daemon = daemon;
        self.tasks = TaskListModel { tasks, ..TaskListModel::new() };
        self.connected = true;
        self.status_message = "Connected".into();
        self.mode = Mode::TaskList;
    }

    pub fn retry_connect_with_port(&mut self, port: u16) {
        let (daemon, tasks) = match tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(DaemonHandle::connect_to(port))
        }) {
            Ok(result) => result,
            Err(_) => return,
        };
        self.daemon = daemon;
        self.tasks = TaskListModel { tasks, ..TaskListModel::new() };
        self.connected = true;
        self.status_message = "Connected".into();
        self.mode = Mode::TaskList;
    }

    pub fn retry_connect_with_path(&mut self, path: &str) {
        let (daemon, tasks) = match tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(DaemonHandle::connect_path(path))
        }) {
            Ok(result) => result,
            Err(_) => return,
        };
        self.daemon = daemon;
        self.tasks = TaskListModel { tasks, ..TaskListModel::new() };
        self.connected = true;
        self.status_message = "Connected".into();
        self.mode = Mode::TaskList;
    }

    pub fn current_task_id(&self) -> Option<TaskId> {
        match &self.mode {
            Mode::TaskDetail(id) => Some(*id),
            Mode::TaskList => self.tasks.selected_task().and_then(|t| t.id.parse().ok()),
            Mode::Submit | Mode::Chat | Mode::ManualConnect => None,
        }
    }

}

fn load_agent_backend(agent_type: AgentType, project_root: &Path) -> Option<(Arc<dyn ChatBackend>, String, String)> {
    let profiles = kxai_infrastructure::agent_profiles::load_agent_profiles(project_root);
    let profile_name = agent_type.profile_name();

    if let Some(profile) = profiles.get(profile_name) {
        let result = kxai_infrastructure::llm::provider::create_backend(
            &profile.provider,
            Some(profile.api_key.clone()),
            Some(&profile.model),
            profile.base_url.as_deref(),
            profile.temperature,
        );
        match result {
            Ok((backend, model)) => {
                return Some((Arc::new(kxai_infrastructure::chat::SamplingChatBackend(backend)), model, agent_type.system_prompt().to_string()));
            }
            Err(e) => {
                tracing::warn!("failed to create backend for agent '{profile_name}': {e}");
            }
        }
    }

    // Fall back to kxai.toml config
    if let Some(cfg) = load_chat_config(project_root) {
        if let Some(provider) = cfg.llm_provider.as_deref() {
            let result = kxai_infrastructure::llm::provider::create_backend(
                provider,
                cfg.llm_api_key,
                cfg.llm_model.as_deref(),
                cfg.llm_base_url.as_deref(),
                cfg.llm_temperature.unwrap_or(0.7),
            );
            if let Ok((backend, model)) = result {
                return Some((Arc::new(kxai_infrastructure::chat::SamplingChatBackend(backend)), model, agent_type.system_prompt().to_string()));
            }
        }
    }

    None
}

fn load_chat_config(project_root: &Path) -> Option<ChatCfg> {
    let contents = std::fs::read_to_string(project_root.join(".kxai/kxai.toml")).ok()?;
    toml::from_str(&contents).ok()
}

fn load_agent_tools(agent_type: AgentType, root_dir: &str) -> Vec<Arc<dyn kxai_core::tool::Tool>> {
    kxai_infrastructure::chat_tools::per_agent_tools(
        root_dir,
        agent_type.allows_write(),
        agent_type.allows_command(),
    )
}

#[derive(serde::Deserialize)]
struct ChatCfg {
    llm_provider: Option<String>,
    llm_api_key: Option<String>,
    llm_model: Option<String>,
    llm_base_url: Option<String>,
    llm_temperature: Option<f64>,
}
