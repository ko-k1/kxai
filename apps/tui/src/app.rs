use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use kxai_client::DaemonClient;
use kxai_core::chat::{ChatBackend, ChatConfig};
use kxai_shared::id::TaskId;
use tokio::sync::Mutex;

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
            let project_root = kxai_client::discovery::find_project_root(Path::new(&root))
                .or_else(|| self.daemon.get_project_root().map(PathBuf::from));
            if let Some((backend, model_name, system_prompt)) = project_root
                .as_ref()
                .and_then(|pr| load_agent_backend(agent_type, pr, &self.daemon))
            {
                let daemon_client = self.daemon.daemon_client();
                let ignore_set = project_root.as_ref()
                    .and_then(|pr| kxai_infrastructure::chat_tools::load_agentignore(&pr.join(".koteli")));
                let tools = load_agent_tools(agent_type, &root, daemon_client, ignore_set);
                let allow_destructive = resolve_allow_destructive(agent_type.allows_write(), project_root.as_ref());
                let config = ChatConfig {
                    allow_destructive,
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
        let project_root = kxai_client::discovery::find_project_root(Path::new(&root))
            .or_else(|| self.daemon.get_project_root().map(PathBuf::from));
        if let Some((backend, model_name, system_prompt)) = project_root
            .as_ref()
            .and_then(|pr| load_agent_backend(agent_type, pr, &self.daemon))
        {
            let ignore_set = project_root.as_ref()
                .and_then(|pr| kxai_infrastructure::chat_tools::load_agentignore(&pr.join(".koteli")));
            let tools = load_agent_tools(agent_type, &root, self.daemon.daemon_client(), ignore_set);
            let allow_destructive = resolve_allow_destructive(agent_type.allows_write(), project_root.as_ref());
            let config = ChatConfig {
                allow_destructive,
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
            Mode::Graph(task_id) => *task_id,
            Mode::TaskList => self.tasks.selected_task().and_then(|t| t.id.parse().ok()),
            Mode::Submit | Mode::Chat | Mode::ManualConnect => None,
        }
    }

}

fn load_agent_backend(
    agent_type: AgentType,
    project_root: &Path,
    daemon: &DaemonHandle,
) -> Option<(Arc<dyn ChatBackend>, String, String)> {
    let profile_name = agent_type.profile_name();
    let daemon_profiles = daemon.get_agent_profiles();

    // Helper: try to create a backend from a provider config, skip "mock"
    let try_backend = |provider: &str, api_key: Option<&str>, model: Option<&str>,
                       base_url: Option<&str>, temperature: f64|
     -> Option<(Arc<dyn ChatBackend>, String, String)> {
        if provider == "mock" {
            return None;
        }
        let resolved_key = api_key
            .map(|s| s.to_string())
            .or_else(|| kxai_infrastructure::llm::provider::resolve_api_key(provider, None))
            .or_else(|| std::env::var("KXAI_LLM_API_KEY").ok().filter(|k| !k.is_empty()));
        let result = kxai_infrastructure::llm::provider::create_backend(
            provider, resolved_key, model, base_url, temperature,
        );
        match result {
            Ok((backend, model)) => Some((
                Arc::new(kxai_infrastructure::chat::SamplingChatBackend(backend)),
                model,
                agent_type.system_prompt().to_string(),
            )),
            Err(_) => None,
        }
    };

    // 1. Try filesystem agent profiles (only when daemon has no cached profiles —
    //    otherwise skip: the daemon already resolved env vars server-side)
    let profiles = if daemon_profiles.is_empty() {
        kxai_infrastructure::agent_profiles::load_agent_profiles(project_root)
    } else {
        HashMap::new()
    };
    if let Some(profile) = profiles.get(profile_name) {
        if let Some(result) = try_backend(
            &profile.provider,
            Some(&profile.api_key),
            Some(&profile.model),
            profile.base_url.as_deref(),
            profile.temperature,
        ) {
            return Some(result);
        }
    }

    // 2. Try daemon cached profiles (loaded from daemon's project_root agents.toml)
    if let Some(profile) = daemon_profiles.get(profile_name) {
        if let Some(result) = try_backend(
            &profile.provider,
            Some(&profile.api_key),
            Some(&profile.model),
            profile.base_url.as_deref(),
            profile.temperature,
        ) {
            return Some(result);
        }
    }

    // 3. Fall back to kxai.toml config
    if let Some(cfg) = load_chat_config(project_root) {
        if let Some(provider) = cfg.llm_provider.as_deref() {
            if let Some(result) = try_backend(
                provider,
                cfg.llm_api_key.as_deref(),
                cfg.llm_model.as_deref(),
                cfg.llm_base_url.as_deref(),
                cfg.llm_temperature.unwrap_or(0.7),
            ) {
                return Some(result);
            }
        }
    }

    // 4. Fall back to daemon's own provider config (CLI arg or file_config)
    if let Some(provider) = daemon.get_llm_provider() {
        if let Some(result) = try_backend(
            provider,
            daemon.get_llm_api_key(),
            daemon.get_llm_model(),
            daemon.get_llm_base_url(),
            daemon.get_llm_temperature().unwrap_or(0.7),
        ) {
            return Some(result);
        }
    }

    tracing::info!("all 4 fallback attempts failed — no LLM backend available for '{profile_name}'");
    None
}

fn load_chat_config(project_root: &Path) -> Option<ChatCfg> {
    let contents = std::fs::read_to_string(project_root.join(".kxai/kxai.toml")).ok()?;
    toml::from_str(&contents).ok()
}

fn load_agent_tools(
    agent_type: AgentType,
    root_dir: &str,
    daemon_client: Option<Arc<Mutex<DaemonClient>>>,
    ignore_set: Option<globset::GlobSet>,
) -> Vec<Arc<dyn kxai_core::tool::Tool>> {
    if let Some(client) = daemon_client {
        kxai_infrastructure::chat_tools::tools_with_daemon_agent(
            root_dir,
            agent_type.allows_write(),
            client,
            ignore_set,
        )
    } else {
        kxai_infrastructure::chat_tools::per_agent_tools(
            root_dir,
            agent_type.allows_write(),
            agent_type.allows_command(),
            ignore_set,
        )
    }
}

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
struct ChatCfg {
    llm_provider: Option<String>,
    llm_api_key: Option<String>,
    llm_model: Option<String>,
    llm_base_url: Option<String>,
    llm_temperature: Option<f64>,
    allow_destructive: Option<bool>,
}

fn read_project_cfg(project_root: &Path) -> Option<ProjectCfg> {
    let path = project_root.join("koteli/koteli.toml");
    let contents = std::fs::read_to_string(path).ok()?;
    toml::from_str(&contents).ok()
}

fn resolve_allow_destructive(agent_default: bool, project_root: Option<&PathBuf>) -> bool {
    let kxai_val = project_root
        .and_then(|pr| load_chat_config(pr))
        .and_then(|c| c.allow_destructive);
    let project_val = project_root.and_then(|pr| read_project_cfg(pr)).and_then(|c| c.allow_destructive);
    project_val.or(kxai_val).unwrap_or(agent_default)
}

pub(crate) fn persist_allow_destructive(koteli_path: &Path) {
    if let Err(e) = std::fs::create_dir_all(koteli_path) {
        tracing::error!("failed to create koteli dir: {e}");
        return;
    }
    let toml_path = koteli_path.join("koteli.toml");
    let mut cfg = if toml_path.exists() {
        std::fs::read_to_string(&toml_path)
            .ok()
            .and_then(|s| toml::from_str::<ProjectCfg>(&s).ok())
            .unwrap_or_default()
    } else {
        ProjectCfg::default()
    };
    cfg.allow_destructive = Some(true);
    let contents = toml::to_string_pretty(&cfg).unwrap_or_default();
    let _ = std::fs::write(&toml_path, contents);
}

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
struct ProjectCfg {
    allow_destructive: Option<bool>,
}
