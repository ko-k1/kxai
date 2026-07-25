mod chat;
mod config;
mod connection;
mod project_context;
mod shell;

pub(crate) use self::config::persist_allow_destructive;

use std::collections::HashMap;
use std::path::PathBuf;

use kxai_shared::id::TaskId;
use uuid::Uuid;

use crate::daemon::{DaemonHandle, SharedDaemonEndpoint};
use crate::model::{
    ManualConnectField, Mode,
    chat::{ChatModel, ChatTabId, ChatWorkspace},
    submit::SubmitForm,
    tasks::TaskListModel,
};
use crate::session::SessionStore;
use crate::shell::ShellSession;

use self::config::resolve_session_kxai_dir;
pub struct App {
    pub mode: Mode,
    pub connected: bool,
    pub status_message: String,
    pub thinking_wave_phase: f64,

    pub tasks: TaskListModel,
    pub submit: SubmitForm,
    pub chat_workspace: Option<ChatWorkspace>,

    pub daemon: DaemonHandle,
    pub chat_daemon_endpoint: SharedDaemonEndpoint,
    connection_rx: Option<tokio::sync::oneshot::Receiver<connection::ConnectionResult>>,
    initial_connection: bool,

    pub current_dir: String,
    pub token_usage: u64,
    pub session_store: SessionStore,
    pub statusbar_show_cache: bool,
    pub statusbar_show_spend: bool,
    pub statusbar_preferences_open: bool,
    pub statusbar_preferences_selection: usize,

    pub manual_port: String,
    pub manual_path: String,
    pub manual_focus: ManualConnectField,

    pub shell_sessions: HashMap<Uuid, ShellSession>,
    pub active_shell_session: Option<Uuid>,
    pending_compactions: HashMap<ChatTabId, chat::PendingCompaction>,
}

impl App {
    pub fn new_disconnected() -> Self {
        let current_dir = std::env::current_dir()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let session_kxai_dir = resolve_session_kxai_dir(None);

        Self {
            mode: Mode::TaskList,
            connected: false,
            status_message: "Daemon not found — start kxaid".into(),
            thinking_wave_phase: 0.0,
            tasks: TaskListModel::new(),
            submit: SubmitForm::new(),
            chat_workspace: None,
            daemon: DaemonHandle::disconnected(),
            chat_daemon_endpoint: SharedDaemonEndpoint::default(),
            connection_rx: None,
            initial_connection: true,
            current_dir,
            token_usage: 0,
            session_store: SessionStore::from_kxai_dir(&session_kxai_dir),
            statusbar_show_cache: false,
            statusbar_show_spend: false,
            statusbar_preferences_open: false,
            statusbar_preferences_selection: 0,
            manual_port: String::new(),
            manual_path: String::new(),
            manual_focus: ManualConnectField::Port,
            shell_sessions: HashMap::new(),
            active_shell_session: None,
            pending_compactions: HashMap::new(),
        }
    }
    pub fn chat_model(&self) -> Option<&ChatModel> {
        self.chat_workspace
            .as_ref()
            .and_then(ChatWorkspace::focused_chat)
    }

    pub fn chat_model_mut(&mut self) -> Option<&mut ChatModel> {
        self.chat_workspace
            .as_mut()
            .and_then(ChatWorkspace::focused_chat_mut)
    }

    pub fn set_chat_model(&mut self, chat: ChatModel) {
        self.chat_workspace = Some(ChatWorkspace::new(chat));
        self.sync_active_shell_session();
    }

    pub fn chat_workspace(&self) -> Option<&ChatWorkspace> {
        self.chat_workspace.as_ref()
    }

    pub fn chat_workspace_mut(&mut self) -> Option<&mut ChatWorkspace> {
        self.chat_workspace.as_mut()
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
        Some(self.session_store.sessions_dir().to_path_buf())
    }
}
