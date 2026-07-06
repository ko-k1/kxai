use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use kxai_client::DaemonClient;
use kxai_core::chat::{ChatBackend, ChatConfig};
use kxai_core::tool::ChatMessage;
use kxai_shared::{id::TaskId, protocol::TaskSummary};
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::daemon::DaemonHandle;
use crate::model::{
    ManualConnectField, Mode,
    chat::{AgentType, ChatModel},
    submit::SubmitForm,
    tasks::TaskListModel,
};
use crate::session::SessionStore;
use crate::shell::{ShellKeyAction, ShellSession, key_event_to_shell_action};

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
    pub session_store: SessionStore,

    pub manual_port: String,
    pub manual_path: String,
    pub manual_focus: ManualConnectField,

    pub shell_sessions: HashMap<Uuid, ShellSession>,
    pub active_shell_session: Option<Uuid>,
    transient_shell_session: Option<Uuid>,
}

impl App {
    pub async fn new() -> Result<Self, kxai_client::ClientError> {
        let (daemon, tasks) = DaemonHandle::connect().await?;

        let current_dir = std::env::current_dir()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let session_kxai_dir = resolve_session_kxai_dir(Path::new(&current_dir), &daemon);
        let status_message = provider_status_message(&daemon).unwrap_or_else(|| "Connected".into());

        Ok(Self {
            mode: Mode::TaskList,
            connected: true,
            status_message,
            thinking_wave_phase: 0.0,
            tasks: TaskListModel {
                tasks,
                ..TaskListModel::new()
            },
            submit: SubmitForm::new(),
            chat_model: None,
            daemon,
            current_dir,
            token_usage: 0,
            max_tokens: 200_000,
            session_store: SessionStore::from_kxai_dir(&session_kxai_dir),
            manual_port: String::new(),
            manual_path: String::new(),
            manual_focus: ManualConnectField::Port,
            shell_sessions: HashMap::new(),
            active_shell_session: None,
            transient_shell_session: None,
        })
    }

    pub fn new_disconnected() -> Self {
        let current_dir = std::env::current_dir()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let session_kxai_dir =
            resolve_session_kxai_dir(Path::new(&current_dir), &DaemonHandle::disconnected());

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
            session_store: SessionStore::from_kxai_dir(&session_kxai_dir),
            manual_port: String::new(),
            manual_path: String::new(),
            manual_focus: ManualConnectField::Port,
            shell_sessions: HashMap::new(),
            active_shell_session: None,
            transient_shell_session: None,
        }
    }

    pub fn switch_to_chat(&mut self) {
        if self.chat_model.is_none() {
            self.open_chat_with_agent(AgentType::Ask);
        } else {
            self.mode = Mode::Chat;
        }
    }

    pub fn switch_active_agent(&mut self, agent_type: AgentType) {
        let chat = match self.chat_model.as_mut() {
            Some(c) => c,
            None => {
                self.open_chat_with_agent(agent_type);
                return;
            }
        };

        if chat.agent_busy {
            self.status_message =
                "Agent is busy. Interrupt or wait before switching agents.".into();
            chat.notify_warn("Agent is busy. Interrupt or wait before switching agents.");
            return;
        }

        let root = std::env::current_dir()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let project_root = resolve_project_root(Path::new(&root), &self.daemon);
        if let Some((backend, model_name, system_prompt)) =
            load_agent_backend(agent_type, &project_root, &self.daemon)
        {
            let ignore_set =
                kxai_infrastructure::chat_tools::load_agentignore(&project_root.join(".koteli"));
            let tools =
                load_agent_tools(agent_type, &root, self.daemon.daemon_client(), ignore_set);
            let allow_destructive =
                resolve_allow_destructive(agent_type.allows_write(), Some(&project_root));
            let config = ChatConfig {
                allow_destructive,
                system_prompt,
                ..Default::default()
            };
            chat.current_agent = agent_type;
            chat.switch_agent(backend, tools, config, model_name);
            if let Some(session_id) = self.session_store.current_id {
                self.session_store.update_agent_model(
                    session_id,
                    chat.current_agent.name(),
                    &chat.model_name,
                );
            }
        } else {
            self.status_message = "No LLM provider configured for this agent".into();
        }
    }

    pub fn switch_chat_session(&mut self, session_id: Uuid) {
        if self.chat_model.as_ref().is_some_and(|chat| chat.agent_busy) {
            self.status_message =
                "Agent is busy. Interrupt or wait before switching sessions.".into();
            if let Some(chat) = self.chat_model.as_mut() {
                chat.notify_warn("Agent is busy. Interrupt or wait before switching sessions.");
            }
            return;
        }

        self.sync_chat_session();

        let Some(info) = self
            .session_store
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .cloned()
        else {
            return;
        };

        let agent_type = agent_type_from_name(&info.agent)
            .or_else(|| self.chat_model.as_ref().map(|chat| chat.current_agent))
            .unwrap_or(AgentType::Ask);
        let root = std::env::current_dir()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let project_root = resolve_project_root(Path::new(&root), &self.daemon);

        let Some((backend, model_name, system_prompt)) =
            load_agent_backend(agent_type, &project_root, &self.daemon)
        else {
            self.status_message = "No LLM provider configured for this session's agent".into();
            return;
        };

        let ignore_set =
            kxai_infrastructure::chat_tools::load_agentignore(&project_root.join(".koteli"));
        let tools = load_agent_tools(agent_type, &root, self.daemon.daemon_client(), ignore_set);
        let allow_destructive =
            resolve_allow_destructive(agent_type.allows_write(), Some(&project_root));
        let config = ChatConfig {
            allow_destructive,
            system_prompt,
            ..Default::default()
        };
        let messages: Vec<ChatMessage> = self
            .session_store
            .load_messages(session_id)
            .into_iter()
            .map(|message| message.message)
            .collect();
        let token_usage = info.token_usage;

        let (agent_name, model_name) = {
            let chat = self.chat_model.get_or_insert_with(|| {
                let mut chat = ChatModel::new(backend.clone(), tools.clone(), config.clone());
                chat.current_agent = agent_type;
                chat.model_name = model_name.clone();
                chat
            });
            chat.current_agent = agent_type;
            chat.switch_agent(backend, tools, config, model_name);
            chat.restore_session(messages, token_usage);
            chat.show_session_picker = false;
            chat.session_search.clear();
            chat.session_picker_selection =
                session_selection_index(&self.session_store.sessions, session_id);
            chat.notify_info(format!("Loaded session: {}", session_display_title(&info)));
            (
                chat.current_agent.name().to_string(),
                chat.model_name.clone(),
            )
        };

        self.session_store.current_id = Some(session_id);
        self.discard_transient_shell_session();
        self.active_shell_session = None;
        self.session_store
            .update_agent_model(session_id, &agent_name, &model_name);
        self.mode = Mode::Chat;
    }

    fn open_chat_with_agent(&mut self, agent_type: AgentType) {
        let root = std::env::current_dir()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let project_root = resolve_project_root(Path::new(&root), &self.daemon);
        if let Some((backend, model_name, system_prompt)) =
            load_agent_backend(agent_type, &project_root, &self.daemon)
        {
            let daemon_client = self.daemon.daemon_client();
            let ignore_set =
                kxai_infrastructure::chat_tools::load_agentignore(&project_root.join(".koteli"));
            let tools = load_agent_tools(agent_type, &root, daemon_client, ignore_set);
            let allow_destructive =
                resolve_allow_destructive(agent_type.allows_write(), Some(&project_root));
            let config = ChatConfig {
                allow_destructive,
                system_prompt,
                ..Default::default()
            };
            let mut chat = ChatModel::new(backend, tools, config);
            chat.current_agent = agent_type;
            chat.model_name = model_name;
            self.session_store.current_id = None;
            self.discard_transient_shell_session();
            self.active_shell_session = None;
            self.chat_model = Some(chat);
            self.mode = Mode::Chat;
        } else {
            self.status_message =
                "No LLM provider configured. Set --llm-provider or configure .kxai/kxai.toml"
                    .into();
        }
    }

    pub fn sync_chat_session(&mut self) {
        let Some((has_token_update, agent, model, token_usage, pending)) = (|| {
            let chat = self.chat_model.as_mut()?;
            let has_pending_messages = !chat.pending_session_messages().is_empty();
            let has_token_update = chat.session_token_needs_sync();
            if !has_pending_messages && !has_token_update {
                return None;
            }
            if self.session_store.current_id.is_none() && !has_pending_messages {
                chat.mark_session_token_synced();
                return None;
            }

            Some((
                has_token_update,
                chat.current_agent.name().to_string(),
                chat.model_name.clone(),
                chat.token_usage,
                chat.pending_session_messages().to_vec(),
            ))
        })() else {
            return;
        };

        let session_id = self.session_store.ensure_current_session(&agent, &model);
        self.rebind_transient_shell_to_session(session_id);
        for message in pending {
            self.session_store.append_chat_message(
                session_id,
                message,
                &agent,
                &model,
                token_usage,
            );
        }
        if has_token_update {
            self.session_store
                .update_token_usage(session_id, token_usage);
        }
        if let Some(chat) = self.chat_model.as_mut() {
            chat.mark_session_messages_synced();
            if has_token_update {
                chat.mark_session_token_synced();
            }
        }
    }

    fn rebind_session_store_to_daemon(&mut self) {
        let kxai_dir = resolve_session_kxai_dir(Path::new(&self.current_dir), &self.daemon);
        if self.session_store.kxai_dir() == kxai_dir.as_path() {
            return;
        }

        self.session_store = SessionStore::from_kxai_dir(&kxai_dir);
        if let Some(chat) = self.chat_model.as_mut() {
            chat.reset_session_sync_tracking();
        }
        self.sync_chat_session();
    }

    pub fn start_new_chat_session(&mut self) {
        if self.chat_model.as_ref().is_some_and(|chat| chat.agent_busy) {
            self.status_message =
                "Agent is busy. Interrupt or wait before starting a new session.".into();
            if let Some(chat) = self.chat_model.as_mut() {
                chat.notify_warn("Agent is busy. Interrupt or wait before starting a new session.");
            }
            return;
        }

        self.sync_chat_session();
        self.session_store.current_id = None;
        self.discard_transient_shell_session();
        self.active_shell_session = None;

        if let Some(chat) = self.chat_model.as_mut() {
            chat.start_new_session();
            chat.mark_session_messages_synced();
            chat.mark_session_token_synced();
        }
        self.status_message = "Started new session.".into();
        self.mode = Mode::Chat;
    }

    pub fn compact_chat_session(&mut self) {
        self.sync_chat_session();
        let Some(session_id) = self.session_store.current_id else {
            return;
        };
        let raw_message_count = self.session_store.raw_message_count(session_id);
        let keep = 5;
        let Some((agent, model, compaction)) = self.chat_model.as_mut().and_then(|chat| {
            if chat.agent_busy {
                chat.notify_warn("Agent is busy. Interrupt or wait before compacting.");
                return None;
            }
            let summary = chat.default_compaction_summary(keep);
            chat.compact_with_summary(summary, keep).map(|compaction| {
                (
                    chat.current_agent.name().to_string(),
                    chat.model_name.clone(),
                    compaction,
                )
            })
        }) else {
            return;
        };

        self.session_store
            .archive_compacted_messages(session_id, &compaction.compacted_messages);
        self.session_store
            .set_compact_head(session_id, raw_message_count);
        for message in compaction.active_messages {
            self.session_store
                .append_chat_message(session_id, message, &agent, &model, 0);
        }
        self.session_store.update_token_usage(session_id, 0);
        if let Some(chat) = self.chat_model.as_mut() {
            chat.mark_session_messages_synced();
            chat.mark_session_token_synced();
        }
    }

    fn apply_daemon_connection(&mut self, daemon: DaemonHandle, tasks: Vec<TaskSummary>) {
        self.daemon = daemon;
        self.tasks = TaskListModel {
            tasks,
            ..TaskListModel::new()
        };
        self.rebind_session_store_to_daemon();
        self.connected = true;
        self.status_message = "Connected".into();
        self.mode = Mode::TaskList;
    }

    pub fn retry_connect_default(&mut self) {
        let (daemon, tasks) = match tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(DaemonHandle::connect())
        }) {
            Ok(result) => result,
            Err(_) => return,
        };
        self.apply_daemon_connection(daemon, tasks);
    }

    pub fn retry_connect_with_port(&mut self, port: u16) {
        let (daemon, tasks) = match tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(DaemonHandle::connect_to(port))
        }) {
            Ok(result) => result,
            Err(_) => return,
        };
        self.apply_daemon_connection(daemon, tasks);
    }

    pub fn retry_connect_with_path(&mut self, path: &str) {
        let (daemon, tasks) = match tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(DaemonHandle::connect_path(path))
        }) {
            Ok(result) => result,
            Err(_) => return,
        };
        self.apply_daemon_connection(daemon, tasks);
    }

    pub fn current_task_id(&self) -> Option<TaskId> {
        match &self.mode {
            Mode::TaskDetail(id) => Some(*id),
            Mode::Graph(task_id) => *task_id,
            Mode::TaskList => self.tasks.selected_task().and_then(|t| t.id.parse().ok()),
            Mode::Submit | Mode::Chat | Mode::ManualConnect => None,
        }
    }

    pub fn tui_log_dir(&self) -> Option<PathBuf> {
        self.daemon
            .get_project_root()
            .map(|_| self.session_store.sessions_dir().to_path_buf())
    }

    pub fn shell_pane_visible(&self) -> bool {
        self.active_shell_session
            .is_some_and(|session_id| self.shell_sessions.contains_key(&session_id))
    }

    pub fn shell_input_active(&self) -> bool {
        if self.mode != Mode::Chat || !self.shell_pane_visible() {
            return false;
        }

        self.chat_model.as_ref().is_some_and(|chat| {
            chat.pending_confirmation.is_none()
                && !chat.show_help
                && !chat.show_agent_picker
                && !chat.show_session_picker
        })
    }

    pub fn open_shell_pane(&mut self) {
        self.sync_chat_session();

        if self.chat_model.is_none() {
            return;
        }
        let session_id = self.shell_session_id_for_open();

        let should_restart = self
            .shell_sessions
            .get(&session_id)
            .is_none_or(|shell| !shell.is_alive());
        if should_restart {
            match ShellSession::new(Path::new(&self.current_dir)) {
                Ok(shell) => {
                    self.shell_sessions.insert(session_id, shell);
                }
                Err(err) => {
                    if let Some(chat) = self.chat_model.as_mut() {
                        chat.notify_error(format!("Failed to open shell: {err}"));
                    }
                    return;
                }
            }
        }

        if let Some(chat) = self.chat_model.as_mut() {
            chat.input.clear();
            chat.cursor = 0;
        }
        self.active_shell_session = Some(session_id);
    }

    pub fn hide_shell_pane(&mut self) {
        self.active_shell_session = None;
    }

    pub fn handle_shell_key(&mut self, key: &crossterm::event::KeyEvent) -> bool {
        match key_event_to_shell_action(key) {
            ShellKeyAction::Hide => self.hide_shell_pane(),
            ShellKeyAction::Send(bytes) => {
                if let Some(shell) = self.active_shell_mut() {
                    shell.send(bytes);
                }
            }
            ShellKeyAction::Ignore => {}
        }
        false
    }

    pub fn send_shell_paste(&mut self, text: &str) {
        if let Some(shell) = self.active_shell_mut() {
            shell.send(text.as_bytes().to_vec());
        }
    }

    fn active_shell_mut(&mut self) -> Option<&mut ShellSession> {
        let session_id = self.active_shell_session?;
        self.shell_sessions.get_mut(&session_id)
    }

    fn shell_session_id_for_open(&mut self) -> Uuid {
        if let Some(session_id) = self.session_store.current_id {
            self.rebind_transient_shell_to_session(session_id);
            return session_id;
        }

        *self
            .transient_shell_session
            .get_or_insert_with(Uuid::now_v7)
    }

    fn rebind_transient_shell_to_session(&mut self, session_id: Uuid) {
        let Some(transient_id) = self.transient_shell_session.take() else {
            return;
        };
        if transient_id == session_id {
            return;
        }
        if let Some(shell) = self.shell_sessions.remove(&transient_id) {
            self.shell_sessions.entry(session_id).or_insert(shell);
        }
        if self.active_shell_session == Some(transient_id) {
            self.active_shell_session = Some(session_id);
        }
    }

    fn discard_transient_shell_session(&mut self) {
        let Some(transient_id) = self.transient_shell_session.take() else {
            return;
        };
        self.shell_sessions.remove(&transient_id);
        if self.active_shell_session == Some(transient_id) {
            self.active_shell_session = None;
        }
    }
}

fn agent_type_from_name(name: &str) -> Option<AgentType> {
    let normalized = name.trim().to_ascii_lowercase();
    AgentType::list()
        .iter()
        .copied()
        .find(|agent| agent.name().eq_ignore_ascii_case(&normalized))
        .or(match normalized.as_str() {
            "builder" | "build" => Some(AgentType::Build),
            "planner" | "plan" => Some(AgentType::Plan),
            "architect" | "ask" => Some(AgentType::Ask),
            "code-reviewer" | "reviewer" | "refactor" => Some(AgentType::Refactor),
            _ => None,
        })
}

fn session_selection_index(sessions: &[crate::session::SessionInfo], session_id: Uuid) -> usize {
    let mut recent: Vec<_> = sessions.iter().enumerate().collect();
    recent.sort_by_key(|(_, info)| info.updated_at);
    recent.reverse();
    recent
        .iter()
        .position(|(_, info)| info.id == session_id)
        .unwrap_or(0)
}

fn session_display_title(info: &crate::session::SessionInfo) -> String {
    let title = info.title.trim();
    if title.is_empty() {
        info.id.to_string()
    } else {
        title.to_string()
    }
}

fn resolve_project_root(current_dir: &Path, daemon: &DaemonHandle) -> PathBuf {
    daemon
        .get_project_root()
        .map(PathBuf::from)
        .or_else(|| kxai_client::discovery::find_project_root(current_dir))
        .unwrap_or_else(|| current_dir.to_path_buf())
}

fn resolve_session_kxai_dir(_current_dir: &Path, daemon: &DaemonHandle) -> PathBuf {
    if let Some(project_root) = daemon.get_project_root() {
        return PathBuf::from(project_root).join(".kxai");
    }

    disconnected_session_kxai_dir()
}

fn provider_status_message(daemon: &DaemonHandle) -> Option<String> {
    let status = daemon.get_provider_status()?;
    if let Some(message) = &status.last_error_message {
        return Some(format!("LLM {}: {message}", status.state));
    }
    Some(format!("LLM {}: {}", status.state, status.provider))
}

fn disconnected_session_kxai_dir() -> PathBuf {
    if cfg!(windows) {
        if let Some(base) = std::env::var_os("LOCALAPPDATA").or_else(|| std::env::var_os("APPDATA"))
        {
            return PathBuf::from(base).join("kxai").join("tui").join(".kxai");
        }
    } else {
        if let Some(base) = std::env::var_os("XDG_STATE_HOME") {
            return PathBuf::from(base).join("kxai").join("tui").join(".kxai");
        }
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home)
                .join(".local")
                .join("state")
                .join("kxai")
                .join("tui")
                .join(".kxai");
        }
    }

    std::env::temp_dir().join("kxai-tui").join(".kxai")
}

fn load_agent_backend(
    agent_type: AgentType,
    project_root: &Path,
    daemon: &DaemonHandle,
) -> Option<(Arc<dyn ChatBackend>, String, String)> {
    let profile_name = agent_type.profile_name();
    let daemon_profiles = daemon.get_agent_profiles();

    // Helper: try to create a backend from a provider config, skip "mock"
    let try_backend = |provider: &str,
                       api_key: Option<&str>,
                       model: Option<&str>,
                       base_url: Option<&str>,
                       temperature: f64|
     -> Option<(Arc<dyn ChatBackend>, String, String)> {
        if provider == "mock" {
            return None;
        }
        let resolved_key = api_key
            .map(|s| s.to_string())
            .or_else(|| kxai_infrastructure::llm::provider::resolve_api_key(provider, None))
            .or_else(|| {
                std::env::var("KXAI_LLM_API_KEY")
                    .ok()
                    .filter(|k| !k.is_empty())
            });
        let result = kxai_infrastructure::llm::provider::create_backend(
            provider,
            resolved_key,
            model,
            base_url,
            temperature,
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
    if let Some(profile) = profiles.get(profile_name)
        && let Some(result) = try_backend(
            &profile.provider,
            Some(&profile.api_key),
            Some(&profile.model),
            profile.base_url.as_deref(),
            profile.temperature,
        )
    {
        return Some(result);
    }

    // 2. Try daemon cached profiles (loaded from daemon's project_root agents.toml)
    if let Some(profile) = daemon_profiles.get(profile_name)
        && let Some(result) = try_backend(
            &profile.provider,
            Some(&profile.api_key),
            Some(&profile.model),
            profile.base_url.as_deref(),
            profile.temperature,
        )
    {
        return Some(result);
    }

    // 3. Fall back to kxai.toml config
    if let Some(cfg) = load_chat_config(project_root)
        && let Some(provider) = cfg.llm_provider.as_deref()
        && let Some(result) = try_backend(
            provider,
            cfg.llm_api_key.as_deref(),
            cfg.llm_model.as_deref(),
            cfg.llm_base_url.as_deref(),
            cfg.llm_temperature.unwrap_or(0.7),
        )
    {
        return Some(result);
    }

    // 4. Fall back to daemon's own provider config (CLI arg or file_config)
    if let Some(provider) = daemon.get_llm_provider()
        && let Some(result) = try_backend(
            provider,
            daemon.get_llm_api_key(),
            daemon.get_llm_model(),
            daemon.get_llm_base_url(),
            daemon.get_llm_temperature().unwrap_or(0.7),
        )
    {
        return Some(result);
    }

    tracing::info!(
        "all 4 fallback attempts failed — no LLM backend available for '{profile_name}'"
    );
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
    let project_val = project_root
        .and_then(|pr| read_project_cfg(pr))
        .and_then(|c| c.allow_destructive);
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
