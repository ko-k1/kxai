mod chat;
pub(crate) use chat::MCP_USAGE;
#[cfg(test)]
pub(crate) use chat::{mcp_notices, memory_notices, skills_notices};
mod chat_runtime;
mod config;
mod connection;
pub(crate) mod fade;
mod git_head;
pub(crate) mod motion;
mod project_context;
mod shell;
mod sidebar;
mod state;

pub(crate) use self::config::{
    FileIcons, MouseMode, SynchronizedOutputMode, TuiPreferences, initialize_project_config,
    persist_allow_destructive, persist_tui_preferences,
};
#[cfg(test)]
pub(crate) use self::config::{MousePreferences, RenderPreferences, UiPreferences};
pub(crate) use self::motion::{Motion, PaneMotion};

use std::path::PathBuf;

use crate::model::{
    Mode,
    chat::{ChatModel, ChatTabId, ChatWorkspace},
};
use crate::session::SessionStore;

use self::config::resolve_session_koteli_dir;
pub(crate) use self::state::{
    AgentTabHitArea, ChatEntryRenderCache, ChatPaneRenderState, ChatWorkspaceRenderState,
    DetailToggleHitArea, HitArea, PagerRequest, ScrollAnchor, ScrollbarThumb, SearchMatch,
    SelectionEnd, SessionCatalogView, SessionListItem, ToolHeadingRenderCache, TranscriptGeometry,
    TranscriptMode, TranscriptRow, TranscriptSearch, TranscriptSelection, short_session_id,
};
use self::state::{
    ChatWorkspaceState, ConnectionState, OverlayState, RenderState, SessionState,
    ShellWorkspaceState, SidebarState, TaskWorkspaceState,
};

pub struct App {
    pub mode: Mode,
    pub connection: ConnectionState,
    pub task: TaskWorkspaceState,
    pub chat: ChatWorkspaceState,
    pub session: SessionState,
    pub overlay: OverlayState,
    pub shell: ShellWorkspaceState,
    pub sidebar: SidebarState,
    pub render: RenderState,
}

impl App {
    pub fn new_disconnected() -> Self {
        let current_dir = std::env::current_dir()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let terminal_dir = current_dir.clone();
        let session_koteli_dir = resolve_session_koteli_dir(None);

        let mut app = Self {
            mode: Mode::Chat,
            connection: ConnectionState::disconnected(),
            task: TaskWorkspaceState::default(),
            chat: ChatWorkspaceState::default(),
            session: SessionState {
                current_dir,
                terminal_dir,
                store: SessionStore::from_koteli_dir(&session_koteli_dir),
                git_head: git_head::GitHead::default(),
            },
            overlay: OverlayState::default(),
            shell: ShellWorkspaceState::default(),
            sidebar: SidebarState::default(),
            render: RenderState::new(config::load_tui_preferences()),
        };
        // WHY: chat is the start page (offline-capable); this keeps the
        // Chat-mode/workspace invariant so no caller boots half-initialized.
        app.switch_to_chat();
        app
    }

    pub(crate) fn tui_preferences(&self) -> TuiPreferences {
        TuiPreferences {
            render: self.render.preferences,
            mouse: self.render.mouse,
            copy: self.render.copy,
            ui: self.render.ui,
        }
    }

    pub(crate) fn apply_tui_preferences(&mut self, preferences: TuiPreferences) {
        self.render.preferences = preferences.render;
        self.render.mouse = preferences.mouse;
        self.render.copy = preferences.copy;
        self.render.ui = preferences.ui;
        if preferences.mouse.mode != MouseMode::Full {
            for pane in self.render.chat_panes.values_mut() {
                pane.selection = None;
            }
        }
        self.render.preferences_generation = self.render.preferences_generation.wrapping_add(1);
    }
    pub fn chat_model(&self) -> Option<&ChatModel> {
        self.chat
            .workspace
            .as_ref()
            .and_then(ChatWorkspace::focused_chat)
    }

    pub fn chat_model_mut(&mut self) -> Option<&mut ChatModel> {
        self.chat
            .workspace
            .as_mut()
            .and_then(ChatWorkspace::focused_chat_mut)
    }

    /// Type `input` into the running interactive `bash` call `call_id` of
    /// `conversation_id`. The daemon delivers it to the call's terminal; a
    /// disconnected daemon or a full input queue surfaces a notification.
    pub fn send_agent_input(&mut self, conversation_id: &str, call_id: &str, input: &str) {
        if let Err(error) = self
            .connection
            .daemon
            .send_agent_input(conversation_id, call_id, input)
            && let Some(chat) = self.chat_model_mut()
        {
            chat.notify_error(format!("bash input could not be delivered: {error}"));
        }
    }

    pub fn set_chat_model(&mut self, chat: ChatModel) {
        self.chat.workspace = Some(ChatWorkspace::new(chat));
        self.render.chat_panes.clear();
        self.sync_active_shell_session();
    }

    pub fn chat_workspace(&self) -> Option<&ChatWorkspace> {
        self.chat.workspace.as_ref()
    }

    pub fn chat_workspace_mut(&mut self) -> Option<&mut ChatWorkspace> {
        self.chat.workspace.as_mut()
    }

    pub fn current_task_id(&self) -> Option<koteli_shared::id::TaskId> {
        state::current_task_id(self.mode, &self.task.list)
    }

    /// Where `tui.log` goes: the directory the session store opens. Known
    /// before an app exists, so logging can start before the app loads
    /// anything that may need to report a problem.
    pub fn log_dir() -> PathBuf {
        SessionStore::sessions_dir_in(&resolve_session_koteli_dir(None))
    }

    /// Copy `text` out of the TUI; `tab`'s pane gets the notice once the
    /// clipboard worker reports.
    pub(crate) fn copy_to_clipboard(&mut self, tab: ChatTabId, text: String) {
        let route = crate::clipboard::CopyRoute::new(
            self.render.copy.clipboard,
            crate::clipboard::ClipboardEnv::current(),
        );
        crate::clipboard::copy(route, text, tab, self.render.copy_sender.clone());
        self.poll_copy_reports();
    }

    /// Report a finished `/export` pager run in `tab`'s pane; a clean run
    /// needs no notice.
    pub(crate) fn finish_pager(&mut self, tab: ChatTabId, outcome: Result<(), String>) {
        let Err(error) = outcome else {
            return;
        };
        if let Some(tab) = self
            .chat
            .workspace
            .as_mut()
            .and_then(|workspace| workspace.tab_mut(tab))
        {
            tab.chat
                .notify_warn(format!("{error}. Try /export <file> instead."));
        }
    }

    /// Turn finished copies into notices and queued OSC 52 writes. Returns
    /// whether any finished.
    pub(crate) fn poll_copy_reports(&mut self) -> bool {
        let mut finished = false;
        while let Ok(report) = self.render.copy_reports.try_recv() {
            finished = true;
            let (notice, sequence) = report.outcome();
            if let Some(sequence) = sequence {
                self.render.terminal_writes.push(sequence);
            }
            let Some(chat) = self
                .chat
                .workspace
                .as_mut()
                .and_then(|workspace| workspace.tab_mut(report.key))
                .map(|tab| &mut tab.chat)
            else {
                continue;
            };
            match notice {
                Ok(notice) => chat.notify_info(notice),
                Err(notice) => chat.notify_warn(notice),
            }
        }
        finished
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disconnected_app_boots_to_agent_chat_start_page() {
        let app = App::new_disconnected();

        // WHY: agent chat is the start page; tasks/graph need a daemon.
        assert!(matches!(app.mode, Mode::Chat));
    }
}
