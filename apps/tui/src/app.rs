use std::path::Path;
use std::sync::Arc;

use kxai_core::chat::{ChatBackend, ChatConfig};
use kxai_shared::id::TaskId;

use crate::daemon::DaemonHandle;
use crate::model::{
    chat::{AgentType, ChatModel}, submit::SubmitForm, tasks::TaskListModel, Mode,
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
        let agent_type = AgentType::Ask;
        if self.chat_model.is_none() {
            let root = std::env::current_dir()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            let project_root = kxai_client::discovery::find_project_root(Path::new(&root));
            let (backend, model_name, system_prompt) = project_root
                .as_ref()
                .map(|pr| load_agent_backend(agent_type, pr))
                .unwrap_or_else(|| load_fallback_backend());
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
        } else if let Some(chat) = self.chat_model.as_mut() {
            chat.current_agent = agent_type;
        }
        self.mode = Mode::Chat;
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
        let (backend, model_name, system_prompt) = project_root
            .as_ref()
            .map(|pr| load_agent_backend(agent_type, pr))
            .unwrap_or_else(|| load_fallback_backend());
        let tools = load_agent_tools(agent_type, &root);
        let config = ChatConfig {
            allow_destructive: agent_type.allows_write(),
            system_prompt,
            ..Default::default()
        };
        chat.switch_agent(backend, tools, config, model_name);
        chat.current_agent = agent_type;
    }

    pub fn current_task_id(&self) -> Option<TaskId> {
        match &self.mode {
            Mode::TaskDetail(id) => Some(*id),
            Mode::TaskList => self.tasks.selected_task().and_then(|t| t.id.parse().ok()),
            Mode::Submit | Mode::Chat => None,
        }
    }

}

fn load_agent_backend(agent_type: AgentType, project_root: &Path) -> (Arc<dyn ChatBackend>, String, String) {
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
                return (Arc::new(kxai_infrastructure::chat::SamplingChatBackend(backend)), model, agent_type.system_prompt().to_string());
            }
            Err(e) => {
                tracing::warn!("failed to create backend for agent '{profile_name}': {e}, using fallback");
            }
        }
    }

    // Fall back to kxai.toml config
    if let Some(cfg) = load_chat_config(project_root) {
        let result = kxai_infrastructure::llm::provider::create_backend(
            cfg.llm_provider.as_deref().unwrap_or("mock"),
            cfg.llm_api_key,
            cfg.llm_model.as_deref(),
            cfg.llm_base_url.as_deref(),
            cfg.llm_temperature.unwrap_or(0.7),
        );
        if let Ok((backend, model)) = result {
            return (Arc::new(kxai_infrastructure::chat::SamplingChatBackend(backend)), model, agent_type.system_prompt().to_string());
        }
    }

    load_fallback_backend()
}

fn load_fallback_backend() -> (Arc<dyn ChatBackend>, String, String) {
    let backend: Box<dyn kxai_infrastructure::llm::SamplingBackend> =
        Box::new(kxai_infrastructure::llm::MockBackend);
    (Arc::new(kxai_infrastructure::chat::SamplingChatBackend(backend)), "mock".into(), String::new())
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
