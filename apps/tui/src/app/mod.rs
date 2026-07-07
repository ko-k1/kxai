mod chat;
mod config;
mod connection;
mod shell;

pub(crate) use self::config::persist_allow_destructive;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use kxai_shared::id::TaskId;
use uuid::Uuid;

use crate::daemon::DaemonHandle;
use crate::model::{
    ManualConnectField, Mode, chat::ChatModel, submit::SubmitForm, tasks::TaskListModel,
};
use crate::session::SessionStore;
use crate::shell::ShellSession;

use self::config::{provider_status_message, resolve_session_kxai_dir};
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
}
