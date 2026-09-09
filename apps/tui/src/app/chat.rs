use std::path::Path;

use kxai_core::chat::ChatConfig;
use kxai_core::tool::ChatMessage;
use kxai_protocol::ChatSessionStatus;
use ratatui::layout::Rect;
use uuid::Uuid;

use crate::daemon::DaemonChatBackend;
use crate::model::{
    Mode,
    chat::{
        AgentType, ChatModel, ChatTabId, ChatWorkspace, InputMention, PreparedChatTurn,
        SpatialDirection,
    },
};
use crate::session::SessionStore;
use crate::session::{AutoCompactOverride, CompactionRecord, normalize_session_title};
use crate::supervisor::OwnedTask;

use super::App;
use super::config::{
    load_agent_backend, load_agent_tools, resolve_allow_destructive, resolve_project_root,
    resolve_session_kxai_dir,
};
use super::project_context::ProjectContext;

#[derive(Clone, Copy)]
enum ChatOpenTarget {
    FocusedPane,
    SplitPane,
}

struct ChatSyncJob {
    tab_id: ChatTabId,
    session_id: Option<Uuid>,
    has_token_update: bool,
    has_telemetry_update: bool,
    agent: String,
    model: String,
    title: Option<String>,
    token_usage: u64,
    pending: Vec<ChatMessage>,
    pending_footers: Vec<crate::model::chat::PendingTurnFooter>,
    pending_retry: Option<Vec<ChatMessage>>,
    pending_retry_allowed: bool,
    has_retry_update: bool,
    telemetry: Option<kxai_shared::context::LlmCallTelemetry>,
}

pub(super) struct PendingCompaction {
    session_id: Uuid,
    raw_message_count: usize,
    removed: Vec<ChatMessage>,
    kept: Vec<ChatMessage>,
    agent: String,
    model: String,
    queued_turn: Option<PreparedChatTurn>,
    before_tokens: u64,
    base_usage: u64,
    base_telemetry: Option<kxai_shared::context::LlmCallTelemetry>,
    rx: tokio::sync::oneshot::Receiver<CompactorOutput>,
    _task: OwnedTask,
}

pub(super) struct PendingLiveObservation {
    rx: tokio::sync::oneshot::Receiver<Result<Option<crate::daemon::LiveChatObservation>, String>>,
    _task: OwnedTask,
}

struct ChatSyncOutcome {
    tab_id: ChatTabId,
    session_id: Option<Uuid>,
    written: usize,
    footers_written: usize,
    retry_synced: bool,
    token_synced: bool,
    telemetry_synced: bool,
    error: Option<String>,
}

/// Title for a freshly created session: the queued prompt when one exists,
/// otherwise the staged retry prompt (an outputless turn whose input was
/// already consumed), otherwise untitled.
fn session_title_for_job(job: &ChatSyncJob) -> String {
    job.title
        .clone()
        .filter(|title| !title.trim().is_empty())
        .or_else(|| {
            job.pending_retry.as_ref().and_then(|retry| {
                retry
                    .iter()
                    .find(|message| message.is_direct_user_request())
                    .map(|message| normalize_session_title(&message.content))
            })
        })
        .filter(|title| !title.trim().is_empty())
        .unwrap_or_default()
}

struct CompactorOutput {
    summary: Option<String>,
    error: Option<String>,
    telemetry: Option<kxai_shared::context::LlmCallTelemetry>,
    token_usage: u64,
    method: String,
}

impl App {
    pub fn switch_to_chat(&mut self) {
        if self.chat.workspace.is_none() {
            self.open_chat_with_agent(AgentType::Ask);
        } else {
            self.mode = Mode::Chat;
            self.set_current_session_to_focused();
        }
    }

    pub fn switch_active_agent(&mut self, agent_type: AgentType) {
        if self.chat_model().is_none() {
            self.open_chat_with_agent(agent_type);
            return;
        }

        if self.chat_model().is_some_and(|chat| chat.agent_busy) {
            self.connection.status_message =
                "Agent is busy. Interrupt or wait before switching agents.".into();
            if let Some(chat) = self.chat_model_mut() {
                chat.notify_warn("Agent is busy. Interrupt or wait before switching agents.");
            }
            return;
        }

        let root = self.session.current_dir.clone();
        let project_root = resolve_project_root(Path::new(&root));
        let (backend, model_name, system_prompt, context_window) = load_agent_backend(
            agent_type,
            &self.connection.daemon,
            self.connection.chat_daemon_endpoint.clone(),
        );
        let ignore_set = kxai_infrastructure::tools::load_agentignore(&project_root);
        let tools = load_agent_tools(
            agent_type,
            &root,
            self.connection.daemon.daemon_client(),
            self.connection.daemon.get_project_root(),
            self.connection
                .daemon
                .get_agent_profiles()
                .get(agent_type.profile_name())
                .map(|profile| profile.tool_permissions),
            ignore_set,
        );
        let tools = match tools {
            Ok(tools) => tools,
            Err(error) => {
                self.connection.status_message = error.clone();
                self.notify_focused_chat(format!("Agent activation failed: {error}"));
                return;
            }
        };
        let allow_destructive =
            resolve_allow_destructive(agent_type.allows_write(), Some(&project_root));
        let config = ChatConfig {
            allow_destructive,
            system_prompt,
            context_window,
            auto_compact: self.connection.daemon.get_auto_compact(),
            auto_compact_threshold: self.connection.daemon.get_auto_compact_threshold(),
            ..Default::default()
        };
        let session_id = self.focused_session_id();
        let Some((agent_name, model_name)) = self.chat_model_mut().map(|chat| {
            chat.current_agent = agent_type;
            chat.project_root = project_root.clone();
            chat.switch_agent(backend, tools, config, model_name);
            (
                chat.current_agent.name().to_string(),
                chat.model_name.clone(),
            )
        }) else {
            return;
        };
        let persistence_error = session_id.and_then(|session_id| {
            self.session
                .store
                .update_agent_model(session_id, &agent_name, &model_name)
                .err()
        });
        if let Some(error) = persistence_error {
            self.notify_focused_chat(format!("Session write failed: {error}"));
        }
    }

    pub fn switch_chat_session(&mut self, session_id: Uuid) {
        self.open_chat_session(session_id, ChatOpenTarget::FocusedPane);
    }

    pub fn switch_chat_session_in_split(&mut self, session_id: Uuid) {
        self.open_chat_session(session_id, ChatOpenTarget::SplitPane);
    }

    fn open_chat_session(&mut self, session_id: Uuid, target: ChatOpenTarget) {
        self.sync_chat_session();
        self.close_focused_session_picker();

        if let Some(tab_id) = self
            .chat
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.tab_for_session(session_id))
        {
            match target {
                ChatOpenTarget::FocusedPane => {
                    self.focus_chat_tab_preserving_split(tab_id);
                }
                ChatOpenTarget::SplitPane => {
                    if !self.split_or_focus_tab(tab_id) {
                        self.notify_focused_chat("Split limit reached; opened as a tab.");
                    }
                }
            }
            self.set_current_session_to_focused();
            self.mode = Mode::Chat;
            return;
        }

        let Some((chat, agent_name, model_name)) = self.load_chat_session_model(session_id) else {
            return;
        };

        if self.chat.workspace.is_none() {
            let mut workspace = ChatWorkspace::new(chat);
            if let Some(tab) = workspace.focused_tab_mut() {
                tab.session_id = Some(session_id);
                tab.shell_session_id = Some(session_id);
            }
            self.chat.workspace = Some(workspace);
        } else {
            let tab_id = match self.chat.workspace.as_mut() {
                Some(workspace) => workspace.add_tab(Some(session_id), chat),
                None => return,
            };
            match target {
                ChatOpenTarget::FocusedPane => {
                    self.focus_chat_tab_preserving_split(tab_id);
                }
                ChatOpenTarget::SplitPane => {
                    if !self.split_or_focus_tab(tab_id) {
                        self.notify_focused_chat("Split limit reached; opened as a tab.");
                    }
                }
            }
        }

        self.session.store.current_id = Some(session_id);
        if let Err(error) =
            self.session
                .store
                .update_agent_model(session_id, &agent_name, &model_name)
        {
            self.notify_focused_chat(format!("Session write failed: {error}"));
        }
        self.sync_active_shell_session();
        self.queue_live_chat_observation(session_id, 20);
        self.mode = Mode::Chat;
    }

    fn load_chat_session_model(&mut self, session_id: Uuid) -> Option<(ChatModel, String, String)> {
        let info = self
            .session
            .store
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .cloned()?;

        let agent_type = agent_type_from_name(&info.agent)
            .or_else(|| self.chat_model().map(|chat| chat.current_agent))
            .unwrap_or(AgentType::Ask);
        let root = self.session.current_dir.clone();
        let project_root = resolve_project_root(Path::new(&root));

        let (backend, model_name, system_prompt, context_window) = load_agent_backend(
            agent_type,
            &self.connection.daemon,
            self.connection.chat_daemon_endpoint.clone(),
        );

        let ignore_set = kxai_infrastructure::tools::load_agentignore(&project_root);
        let tools = load_agent_tools(
            agent_type,
            &root,
            self.connection.daemon.daemon_client(),
            self.connection.daemon.get_project_root(),
            self.connection
                .daemon
                .get_agent_profiles()
                .get(agent_type.profile_name())
                .map(|profile| profile.tool_permissions),
            ignore_set,
        )
        .ok()?;
        let allow_destructive =
            resolve_allow_destructive(agent_type.allows_write(), Some(&project_root));
        let config = ChatConfig {
            allow_destructive,
            system_prompt,
            context_window,
            auto_compact: self.connection.daemon.get_auto_compact(),
            auto_compact_threshold: self.connection.daemon.get_auto_compact_threshold(),
            ..Default::default()
        };
        // A staged retry sidecar (interrupt/error with no durable output)
        // wins; the legacy orphan scan only runs when none is staged.
        let (recovered_turn, recovery_error) = self.session.store.load_recoverable_turn(session_id);
        let messages = self.session.store.load_messages(session_id);
        let footers = self.session.store.load_turn_footers(session_id);
        let token_usage = info.token_usage;
        let compact_head = info.compact_head;

        let mut chat = ChatModel::new(backend, tools, config);
        chat.bind_conversation(Some(session_id));
        chat.project_root = project_root.clone();
        chat.current_agent = agent_type;
        chat.model_name = model_name;
        chat.restore_session(
            messages,
            token_usage,
            info.last_telemetry.clone(),
            info.auto_compact_override,
            footers,
            compact_head,
        );
        if let Some(recovered) = recovered_turn {
            chat.restore_retryable_turn(recovered);
        }
        if let Some(error) = recovery_error {
            chat.notify_error(format!("Session recovery failed: {error}"));
        }
        chat.show_session_picker = false;
        chat.session_picker_split = false;
        chat.session_search.clear();
        chat.session_picker_selection =
            session_selection_index(&self.session.store.sessions, session_id);
        chat.notify_info(format!("Loaded session: {}", session_display_title(&info)));
        let agent_name = chat.current_agent.name().to_string();
        let model_name = chat.model_name.clone();
        Some((chat, agent_name, model_name))
    }

    fn open_chat_with_agent(&mut self, agent_type: AgentType) {
        let root = self.session.current_dir.clone();
        let project_root = resolve_project_root(Path::new(&root));
        let (backend, model_name, system_prompt, context_window) = load_agent_backend(
            agent_type,
            &self.connection.daemon,
            self.connection.chat_daemon_endpoint.clone(),
        );
        let daemon_client = self.connection.daemon.daemon_client();
        let ignore_set = kxai_infrastructure::tools::load_agentignore(&project_root);
        let tools = load_agent_tools(
            agent_type,
            &root,
            daemon_client,
            self.connection.daemon.get_project_root(),
            self.connection
                .daemon
                .get_agent_profiles()
                .get(agent_type.profile_name())
                .map(|profile| profile.tool_permissions),
            ignore_set,
        );
        let tools = match tools {
            Ok(tools) => tools,
            Err(error) => {
                self.connection.status_message = format!("Agent activation failed: {error}");
                return;
            }
        };
        let allow_destructive =
            resolve_allow_destructive(agent_type.allows_write(), Some(&project_root));
        let config = ChatConfig {
            allow_destructive,
            system_prompt,
            context_window,
            auto_compact: self.connection.daemon.get_auto_compact(),
            auto_compact_threshold: self.connection.daemon.get_auto_compact_threshold(),
            ..Default::default()
        };
        let mut chat = ChatModel::new(backend, tools, config);
        chat.current_agent = agent_type;
        chat.model_name = model_name;
        chat.project_root = project_root.clone();
        self.session.store.current_id = None;
        self.shell.active_session = None;
        self.set_chat_model(chat);
        self.mode = Mode::Chat;
    }

    /// Final flush for application quit: a turn still running at quit time
    /// would otherwise be aborted on drop with no footer, no retry sidecar,
    /// and its prompt only in task memory — losing the user message on
    /// reopen. Interrupting first terminates every busy turn through the
    /// normal path so the same tick persists everything.
    pub fn sync_chat_session_for_quit(&mut self) {
        if let Some(workspace) = self.chat.workspace.as_mut() {
            for tab in workspace.tabs_mut() {
                if tab.chat.agent_busy {
                    tab.chat.interrupt();
                }
            }
        }
        self.sync_chat_session();
    }

    pub fn sync_chat_session(&mut self) {
        let jobs = self.collect_chat_sync_jobs();
        if jobs.is_empty() {
            self.set_current_session_to_focused();
            return;
        }

        let mut synced = Vec::with_capacity(jobs.len());
        for job in jobs {
            let mut write_error = None;
            let session_id = match job.session_id {
                Some(session_id) => {
                    let title_is_empty = self
                        .session
                        .store
                        .sessions
                        .iter()
                        .find(|session| session.id == session_id)
                        .is_some_and(|session| session.title.trim().is_empty());
                    if title_is_empty
                        && let Some(title) = job.title.as_deref()
                        && let Err(error) = self.session.store.rename_session(session_id, title)
                    {
                        write_error = Some(error.to_string());
                    }
                    session_id
                }
                // Prefer the queued prompt for the title; fall back to a
                // staged retry prompt so outputless first turns (created
                // after `pending_input` was consumed) are still titled.
                None => match self.session.store.try_create_session_with_title(
                    &job.agent,
                    &job.model,
                    &session_title_for_job(&job),
                ) {
                    Ok(session_id) => session_id,
                    Err(error) => {
                        synced.push(ChatSyncOutcome {
                            tab_id: job.tab_id,
                            session_id: None,
                            written: 0,
                            footers_written: 0,
                            retry_synced: false,
                            token_synced: false,
                            telemetry_synced: false,
                            error: Some(error.to_string()),
                        });
                        continue;
                    }
                },
            };
            let pending_len = job.pending.len();
            let mut written = 0;
            for message in job.pending {
                match self.session.store.append_chat_message(
                    session_id,
                    message,
                    &job.agent,
                    &job.model,
                    job.token_usage,
                ) {
                    Ok(()) => written += 1,
                    Err(error) => {
                        write_error = Some(error.to_string());
                        break;
                    }
                }
            }
            let messages_complete = written == pending_len;
            let retry_synced = job.has_retry_update
                && messages_complete
                && match self.session.store.write_pending_retry(
                    session_id,
                    job.pending_retry.as_deref(),
                    job.pending_retry_allowed,
                ) {
                    Ok(()) => true,
                    Err(error) => {
                        write_error.get_or_insert_with(|| error.to_string());
                        false
                    }
                };
            let footers_complete = if messages_complete && !job.pending_footers.is_empty() {
                let compact_head = self
                    .session
                    .store
                    .sessions
                    .iter()
                    .find(|session| session.id == session_id)
                    .map(|session| session.compact_head)
                    .unwrap_or(0);
                let stored: Vec<crate::session::StoredTurnFooter> = job
                    .pending_footers
                    .iter()
                    .map(|footer| crate::session::StoredTurnFooter {
                        after_message_count: compact_head.saturating_add(footer.after_local_count),
                        agent: footer.agent.clone(),
                        model: footer.model.clone(),
                        elapsed: footer.elapsed.clone(),
                        status: footer.status.clone(),
                    })
                    .collect();
                match self.session.store.append_turn_footers(session_id, &stored) {
                    Ok(()) => stored.len(),
                    Err(error) => {
                        write_error.get_or_insert_with(|| error.to_string());
                        0
                    }
                }
            } else {
                0
            };
            let token_synced = job.has_token_update
                && messages_complete
                && match self
                    .session
                    .store
                    .update_token_usage(session_id, job.token_usage)
                {
                    Ok(()) => true,
                    Err(error) => {
                        write_error.get_or_insert_with(|| error.to_string());
                        false
                    }
                };
            let telemetry_synced = job.has_telemetry_update
                && messages_complete
                && match self
                    .session
                    .store
                    .update_telemetry(session_id, job.telemetry.clone())
                {
                    Ok(()) => true,
                    Err(error) => {
                        write_error.get_or_insert_with(|| error.to_string());
                        false
                    }
                };
            synced.push(ChatSyncOutcome {
                tab_id: job.tab_id,
                session_id: Some(session_id),
                written,
                footers_written: footers_complete,
                retry_synced,
                token_synced,
                telemetry_synced,
                error: write_error,
            });
        }

        for outcome in synced {
            if let Some(session_id) = outcome.session_id {
                self.rebind_tab_shell_to_session(outcome.tab_id, session_id);
            }
            if let Some(tab) = self
                .chat
                .workspace
                .as_mut()
                .and_then(|workspace| workspace.tab_mut(outcome.tab_id))
            {
                if let Some(session_id) = outcome.session_id {
                    tab.session_id = Some(session_id);
                    tab.chat.bind_conversation(Some(session_id));
                }
                tab.chat.mark_session_messages_synced_count(outcome.written);
                tab.chat.mark_turn_footers_synced(outcome.footers_written);
                if outcome.retry_synced {
                    tab.chat.mark_retry_turn_synced();
                }
                if outcome.token_synced {
                    tab.chat.mark_session_token_synced();
                }
                if outcome.telemetry_synced {
                    tab.chat.mark_session_telemetry_synced();
                }
                if let Some(error) = outcome.error {
                    tab.chat
                        .notify_error(format!("Session write failed: {error}"));
                }
            }
        }
        self.set_current_session_to_focused();
    }

    fn collect_chat_sync_jobs(&mut self) -> Vec<ChatSyncJob> {
        let Some(workspace) = self.chat.workspace.as_mut() else {
            return Vec::new();
        };
        let mut jobs = Vec::new();
        for tab in workspace.tabs_mut() {
            let has_pending_messages = !tab.chat.pending_session_messages().is_empty();
            let has_pending_footers = !tab.chat.pending_turn_footers().is_empty();
            let has_retry_update = tab.chat.retry_turn_needs_sync();
            let has_token_update = tab.chat.session_token_needs_sync();
            let has_telemetry_update = tab.chat.session_telemetry_needs_sync();
            let has_queued_turn = tab.chat.has_queued_turn();
            let needs_session = tab.session_id.is_none() && has_queued_turn;
            let needs_title = has_queued_turn
                && tab.session_id.is_some_and(|session_id| {
                    self.session
                        .store
                        .sessions
                        .iter()
                        .find(|session| session.id == session_id)
                        .is_some_and(|session| session.title.trim().is_empty())
                });
            if !has_pending_messages
                && !has_pending_footers
                && !has_retry_update
                && !has_token_update
                && !has_telemetry_update
                && !needs_session
                && !needs_title
            {
                continue;
            }
            if tab.session_id.is_none()
                && !has_pending_messages
                && !has_pending_footers
                && !has_retry_update
                && !needs_session
            {
                tab.chat.mark_session_token_synced();
                tab.chat.mark_session_telemetry_synced();
                continue;
            }
            jobs.push(ChatSyncJob {
                tab_id: tab.id,
                session_id: tab.session_id,
                has_token_update,
                has_telemetry_update,
                agent: tab.chat.current_agent.name().to_string(),
                model: tab.chat.model_name.clone(),
                // The "/retry" queue slot carries no prompt text (the worker
                // resumes from the failed turn): never let it become the
                // session title — fall back to the staged retry prompt.
                title: tab
                    .chat
                    .queued_turn_prompt()
                    .filter(|prompt| *prompt != crate::model::chat::RETRY_QUEUED_INPUT)
                    .map(normalize_session_title)
                    .filter(|title| !title.is_empty()),
                token_usage: tab.chat.token_usage,
                pending: tab.chat.pending_session_messages().to_vec(),
                pending_footers: tab.chat.pending_turn_footers().to_vec(),
                pending_retry: tab.chat.pending_retry_turn().map(|retry| retry.to_vec()),
                pending_retry_allowed: tab.chat.pending_retry_allowed(),
                has_retry_update,
                telemetry: tab.chat.last_telemetry.clone(),
            });
        }
        jobs
    }

    pub(super) fn rebind_session_store_to_daemon(&mut self) {
        let kxai_dir = resolve_session_kxai_dir(self.connection.daemon.get_project_root());
        if self.session.store.kxai_dir() == kxai_dir.as_path() {
            return;
        }

        self.session.store = SessionStore::from_kxai_dir(&kxai_dir);
        self.shell.sessions.clear();
        self.shell.active_session = None;
        self.chat.pending_live_observations.clear();
        self.chat.live_observation_checks.clear();
        if let Some(workspace) = self.chat.workspace.as_mut() {
            for tab in workspace.tabs_mut() {
                tab.session_id = None;
                tab.chat.bind_conversation(None);
                tab.shell_session_id = None;
                tab.shell_visible = false;
                tab.chat.reset_session_sync_tracking();
            }
        }
        self.sync_chat_session();
    }

    fn queue_live_chat_observation(&mut self, session_id: Uuid, resolve_attempts: usize) {
        let Some(endpoint) = self.connection.chat_daemon_endpoint.current() else {
            return;
        };
        let Some((tab_id, known_message_count, busy)) =
            self.chat.workspace.as_ref().and_then(|workspace| {
                let tab_id = workspace.tab_for_session(session_id)?;
                let tab = workspace.tab(tab_id)?;
                Some((tab_id, tab.chat.messages.len(), tab.chat.agent_busy))
            })
        else {
            return;
        };
        if busy || self.chat.pending_live_observations.contains_key(&tab_id) {
            return;
        }
        // A compaction is rewriting this tab: attaching now would rebuild
        // around pre-compaction messages and let a remote completion
        // overwrite the compacted state. The next tick retries.
        if self.chat.pending_compactions.contains_key(&tab_id) {
            return;
        }
        self.chat
            .live_observation_checks
            .insert(tab_id, std::time::Instant::now());

        let (tx, rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let result = crate::daemon::observe_live_conversation(
                endpoint,
                session_id.to_string(),
                known_message_count,
                resolve_attempts,
            )
            .await;
            let _ = tx.send(result);
        });
        self.chat.pending_live_observations.insert(
            tab_id,
            PendingLiveObservation {
                rx,
                _task: OwnedTask::new(task),
            },
        );
    }

    pub(crate) fn monitor_focused_live_chat(&mut self) {
        const CHECK_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);
        let Some((tab_id, session_id, busy)) = self.chat.workspace.as_ref().and_then(|workspace| {
            let tab = workspace.focused_tab()?;
            Some((tab.id, tab.session_id?, tab.chat.agent_busy))
        }) else {
            return;
        };
        let observed = self
            .chat
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.tab(tab_id));
        let suppressed = observed
            .and_then(|tab| tab.chat.live_observation_suppressed_until)
            .is_some_and(|deadline| std::time::Instant::now() < deadline);
        // A paused tab stays paused until an explicit user action resumes it.
        let stopped = observed.is_some_and(|tab| tab.chat.live_observation_stopped);
        if busy
            || stopped
            || suppressed
            || self.chat.pending_live_observations.contains_key(&tab_id)
            || self
                .chat
                .live_observation_checks
                .get(&tab_id)
                .is_some_and(|checked| checked.elapsed() < CHECK_INTERVAL)
        {
            return;
        }
        self.queue_live_chat_observation(session_id, 1);
    }

    pub(crate) fn interrupt_focused_chat(&mut self) -> bool {
        let Some(workspace) = self.chat.workspace.as_mut() else {
            return false;
        };
        let Some(tab) = workspace.focused_tab_mut() else {
            return false;
        };
        let should_interrupt = tab.chat.agent_busy && tab.chat.is_interrupt_armed();
        if !should_interrupt {
            return false;
        }
        if tab.chat.remote_observation {
            if let Some(endpoint) = self.connection.chat_daemon_endpoint.current()
                && let Some(conversation_id) = tab.chat.conversation_id()
            {
                let endpoint = endpoint.clone();
                let conversation_id = conversation_id.to_string();
                tab.chat.live_observation_stopped = true;
                tokio::spawn(async move {
                    let _ =
                        crate::daemon::cancel_live_conversation(endpoint, conversation_id).await;
                });
            }
            tab.chat.interrupt();
        } else if let Some(endpoint) = self.connection.chat_daemon_endpoint.current()
            && let Some(conversation_id) = tab.chat.conversation_id()
        {
            // Just-interrupted local authoring loop: also cancel at the daemon
            // conversation level so the orphaned daemon session is aborted and
            // any automatic continuation is refused at the session boundary.
            let endpoint = endpoint.clone();
            let conversation_id = conversation_id.to_string();
            tokio::spawn(async move {
                let _ = crate::daemon::cancel_live_conversation(endpoint, conversation_id).await;
            });
            tab.chat.interrupt();
        } else {
            tab.chat.interrupt();
        }
        true
    }

    pub(crate) fn poll_live_chat_observations(&mut self) -> bool {
        let tab_ids = self
            .chat
            .pending_live_observations
            .keys()
            .copied()
            .collect::<Vec<_>>();
        let mut changed = false;
        for tab_id in tab_ids {
            let outcome = self
                .chat
                .pending_live_observations
                .get_mut(&tab_id)
                .map(|pending| pending.rx.try_recv());
            let Some(outcome) = outcome else {
                continue;
            };
            match outcome {
                Ok(Ok(Some(observation))) => {
                    self.chat.pending_live_observations.remove(&tab_id);
                    if let Some(tab) = self
                        .chat
                        .workspace
                        .as_mut()
                        .and_then(|workspace| workspace.tab_mut(tab_id))
                    {
                        if !should_attach_live_observation(
                            observation.status,
                            &observation.initial_messages,
                            &tab.chat.messages,
                            tab.chat.pending_retry_turn(),
                        ) {
                            // Stale or already-held replay: attaching would
                            // only rebuild the transcript (visible flash) and
                            // re-report a recorded terminal.
                            continue;
                        }
                        let live = observation.status == ChatSessionStatus::Running;
                        tab.chat.observe_remote_turn(
                            observation.initial_messages,
                            observation.event_rx,
                            observation.result_rx,
                            observation.task,
                        );
                        if live {
                            tab.chat
                                .notify_info("Attached to live session from another TUI.");
                        }
                        changed = true;
                    }
                }
                Ok(Ok(None)) | Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                    self.chat.pending_live_observations.remove(&tab_id);
                }
                Ok(Err(error)) => {
                    self.chat.pending_live_observations.remove(&tab_id);
                    if let Some(tab) = self
                        .chat
                        .workspace
                        .as_mut()
                        .and_then(|workspace| workspace.tab_mut(tab_id))
                    {
                        tab.chat
                            .notify_warn(format!("Live session attach failed: {error}"));
                        changed = true;
                    }
                }
                Err(tokio::sync::oneshot::error::TryRecvError::Empty) => {}
            }
        }
        changed
    }

    pub(super) fn refresh_chat_runtime(&mut self) {
        let root = self.session.current_dir.clone();
        let project_root = resolve_project_root(Path::new(&root));
        let ignore_set = kxai_infrastructure::tools::load_agentignore(&project_root);
        let daemon_client = self.connection.daemon.daemon_client();
        let daemon_root = self.connection.daemon.get_project_root().map(str::to_owned);
        let profiles = self.connection.daemon.get_agent_profiles().clone();
        let default_model = self.connection.daemon.get_llm_model().map(str::to_owned);
        let Some(workspace) = self.chat.workspace.as_mut() else {
            return;
        };

        for tab in workspace.tabs_mut() {
            tab.chat.project_root = project_root.clone();
            let agent = tab.chat.current_agent;
            let tools = load_agent_tools(
                agent,
                &root,
                daemon_client.clone(),
                daemon_root.as_deref(),
                profiles
                    .get(agent.profile_name())
                    .map(|profile| profile.tool_permissions),
                ignore_set.clone(),
            );
            let Ok(tools) = tools else {
                continue;
            };
            let model = profiles
                .get(agent.profile_name())
                .map(|profile| profile.model.clone())
                .or_else(|| default_model.clone())
                .unwrap_or_else(|| "daemon".into());
            tab.chat.replace_runtime(tools, model);
        }
    }

    pub fn start_new_chat_session(&mut self) {
        self.create_blank_chat_tab();
    }

    pub fn create_blank_chat_tab(&mut self) {
        if self.chat.workspace.is_none() {
            self.open_chat_with_agent(AgentType::Ask);
            return;
        }

        self.sync_chat_session();
        let Some(new_chat) = self
            .chat_model()
            .map(|chat| chat.blank_with_current_defaults("Started new session."))
        else {
            return;
        };

        let focused_has_saved_session = self
            .chat
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.focused_tab())
            .is_some_and(|tab| tab.session_id.is_some());
        let replaced_tab_id = (!focused_has_saved_session)
            .then(|| {
                self.chat
                    .workspace
                    .as_ref()
                    .map(ChatWorkspace::focused_tab_id)
            })
            .flatten();
        if focused_has_saved_session {
            if let Some(workspace) = self.chat.workspace.as_mut() {
                let tab_id = workspace.add_tab(None, new_chat);
                workspace.focus_tab(tab_id);
            }
        } else {
            let old_shell_id = self
                .chat
                .workspace
                .as_ref()
                .and_then(|workspace| workspace.focused_tab())
                .and_then(|tab| tab.shell_session_id);
            if let Some(tab) = self
                .chat
                .workspace
                .as_mut()
                .and_then(|workspace| workspace.focused_tab_mut())
            {
                tab.session_id = None;
                tab.shell_session_id = None;
                tab.shell_visible = false;
                tab.chat = new_chat;
            }
            if let Some(shell_id) = old_shell_id {
                self.shell.sessions.remove(&shell_id);
            }
        }
        if let Some(tab_id) = replaced_tab_id {
            self.render.chat_panes.remove(&tab_id);
        }
        self.session.store.current_id = None;
        self.sync_active_shell_session();
        self.connection.status_message = "Started new session.".into();
        self.mode = Mode::Chat;
    }

    pub fn close_focused_chat_tab(&mut self) {
        if self.chat_model().is_some_and(|chat| chat.agent_busy) {
            let message = "Agent is busy. Interrupt or wait before closing this tab.";
            self.connection.status_message = message.into();
            self.notify_focused_chat(message);
            return;
        }

        self.sync_chat_session();
        let closing_tab_id = self
            .chat
            .workspace
            .as_ref()
            .map(ChatWorkspace::focused_tab_id);
        let Some(replacement) = self
            .chat_model()
            .map(|chat| chat.blank_with_current_defaults("Started new session."))
        else {
            return;
        };
        let remove_unsaved_shell = self
            .chat
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.focused_tab())
            .and_then(|tab| {
                tab.session_id
                    .is_none()
                    .then_some(tab.shell_session_id)
                    .flatten()
            });
        if let Some(tab_id) = closing_tab_id {
            self.chat.pending_compactions.remove(&tab_id);
            self.chat.pending_live_observations.remove(&tab_id);
            self.chat.live_observation_checks.remove(&tab_id);
            self.render.chat_panes.remove(&tab_id);
        }
        let closed = self
            .chat
            .workspace
            .as_mut()
            .and_then(|workspace| workspace.close_focused_tab(replacement));
        if let Some(shell_id) = remove_unsaved_shell {
            self.shell.sessions.remove(&shell_id);
        }
        if let Some(closed) = closed
            && closed.session_id.is_none()
            && let Some(shell_id) = closed.shell_session_id
        {
            self.shell.sessions.remove(&shell_id);
        }
        self.set_current_session_to_focused();
        self.connection.status_message = "Closed tab.".into();
        self.mode = Mode::Chat;
    }

    pub fn focus_next_chat_tab(&mut self) {
        if let Some(workspace) = self.chat.workspace.as_mut() {
            workspace.focus_next_tab();
        }
        self.set_current_session_to_focused();
    }

    pub fn focus_previous_chat_tab(&mut self) {
        if let Some(workspace) = self.chat.workspace.as_mut() {
            workspace.focus_previous_tab();
        }
        self.set_current_session_to_focused();
    }

    pub fn focus_chat_tab_index(&mut self, index: usize) {
        let tab_id = self
            .chat
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.session_tab_ids().get(index).copied());
        if let Some(tab_id) = tab_id
            && let Some(workspace) = self.chat.workspace.as_mut()
        {
            workspace.focus_tab(tab_id);
        }
        self.set_current_session_to_focused();
    }

    pub fn focus_chat_tab(&mut self, tab_id: ChatTabId) {
        if self.focus_chat_tab_preserving_split(tab_id) {
            self.set_current_session_to_focused();
        }
    }

    pub fn split_chat_tab(&mut self, tab_id: ChatTabId) {
        if !self.split_or_focus_tab(tab_id) {
            self.notify_focused_chat("Split limit reached; opened as a tab.");
        }
        self.set_current_session_to_focused();
    }

    pub fn focus_chat_pane(&mut self, tab_id: ChatTabId) {
        if let Some(workspace) = self.chat.workspace.as_mut() {
            workspace.focus_pane(tab_id);
        }
        self.set_current_session_to_focused();
    }

    pub fn focus_chat_pane_direction(&mut self, direction: SpatialDirection) {
        let pane_hit_areas = self
            .render
            .chat_workspace
            .pane_hit_areas
            .iter()
            .map(|hit| (hit.id, hit.area))
            .collect::<Vec<_>>();
        if let Some(workspace) = self.chat.workspace.as_mut() {
            workspace.focus_spatial(direction, &pane_hit_areas);
        }
        self.set_current_session_to_focused();
    }

    pub fn collapse_chat_to_focused_pane(&mut self) {
        if let Some(workspace) = self.chat.workspace.as_mut() {
            workspace.collapse_to_focused_pane();
        }
        self.set_current_session_to_focused();
    }

    fn split_or_focus_tab(&mut self, tab_id: ChatTabId) -> bool {
        if self.focused_tab_shows_new_session_page() {
            return self.focus_chat_tab_preserving_split(tab_id);
        }

        let focused_tab_id = self
            .chat
            .workspace
            .as_ref()
            .map(ChatWorkspace::focused_pane_tab_id);
        let focused_rect = focused_tab_id
            .and_then(|tab_id| self.render.chat_workspace.focused_pane_rect(tab_id))
            .unwrap_or_else(|| Rect::new(0, 0, 120, 30));
        let Some(workspace) = self.chat.workspace.as_mut() else {
            return false;
        };
        let could_split = workspace.can_split() || workspace.is_tab_visible(tab_id);
        let split_or_focused = workspace.split_focused_with_tab(tab_id, focused_rect);
        if !split_or_focused {
            workspace.focus_tab(tab_id);
        }
        split_or_focused || could_split
    }

    fn focus_chat_tab_preserving_split(&mut self, tab_id: ChatTabId) -> bool {
        let Some(workspace) = self.chat.workspace.as_mut() else {
            return false;
        };
        workspace.focus_tab(tab_id)
    }

    pub fn show_chat_session_picker(&mut self, split: bool) {
        self.sync_chat_session();
        if let Err(error) = self.session.store.refresh_index()
            && let Some(chat) = self.chat_model_mut()
        {
            chat.notify_error(format!("Session refresh failed: {error}"));
        }
        let split = split && !self.focused_tab_shows_new_session_page();
        let current_id = self.focused_session_id();
        let selection = {
            let ids = self
                .chat_model()
                .map(|chat| chat.session_picker_ids(&self.session.store.sessions))
                .unwrap_or_default();
            ids.iter()
                .position(|id| Some(*id) == current_id)
                .unwrap_or(0)
        };
        if let Some(chat) = self.chat_model_mut() {
            chat.clear_session_search();
            chat.show_session_picker = true;
            chat.session_picker_split = split;
            chat.session_picker_selection = selection;
            chat.session_rename = None;
            chat.pending_session_delete = None;
            chat.show_help = false;
            chat.show_agent_picker = false;
            chat.show_theme_picker = false;
            chat.theme_picker_items.clear();
            chat.clear_input();
        }
    }

    fn focused_tab_shows_new_session_page(&self) -> bool {
        self.chat
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.focused_tab())
            .is_some_and(|tab| {
                tab.chat.entries.is_empty()
                    && !tab.chat.agent_busy
                    && tab.chat.pending_confirmation.is_none()
                    && !tab.shell_visible
            })
    }

    pub fn delete_chat_session(&mut self, session_id: Uuid) {
        if self
            .chat
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.tab_for_session(session_id))
            .and_then(|tab_id| {
                self.chat
                    .workspace
                    .as_ref()
                    .and_then(|workspace| workspace.tab(tab_id))
            })
            .is_some_and(|tab| tab.chat.agent_busy)
        {
            let message = "Agent is busy. Interrupt or wait before deleting sessions.";
            self.connection.status_message = message.into();
            if let Some(chat) = self.chat_model_mut() {
                chat.pending_session_delete = None;
                chat.show_session_picker = true;
                chat.notify_warn(message);
            }
            return;
        }

        self.sync_chat_session();

        let Some(title) = self
            .session
            .store
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .map(session_display_title)
        else {
            if let Some(chat) = self.chat_model_mut() {
                chat.pending_session_delete = None;
                chat.show_session_picker = true;
                chat.notify_warn("Session no longer exists.");
            }
            self.clamp_session_picker_to_filter();
            return;
        };

        if !self.session.store.delete_session(session_id) {
            if let Some(chat) = self.chat_model_mut() {
                chat.pending_session_delete = None;
                chat.show_session_picker = true;
                chat.notify_warn("Session no longer exists.");
            }
            self.clamp_session_picker_to_filter();
            return;
        }

        self.shell.sessions.remove(&session_id);
        if self.shell.active_session == Some(session_id) {
            self.shell.active_session = None;
        }

        let message = format!("Deleted session: {title}");
        let mut notified = false;
        if let Some(workspace) = self.chat.workspace.as_mut() {
            for tab in workspace.tabs_mut() {
                if tab.session_id == Some(session_id) {
                    self.chat.pending_live_observations.remove(&tab.id);
                    self.chat.live_observation_checks.remove(&tab.id);
                    tab.session_id = None;
                    tab.chat.bind_conversation(None);
                    tab.shell_session_id = None;
                    tab.shell_visible = false;
                    tab.chat.clear_deleted_current_session(message.clone());
                    tab.chat.show_session_picker = true;
                    notified = true;
                }
            }
        }
        if let Some(chat) = self.chat_model_mut() {
            chat.pending_session_delete = None;
            chat.show_session_picker = true;
            if !notified {
                chat.notify_info(message);
            }
        }
        self.clamp_session_picker_to_filter();
        self.set_current_session_to_focused();
        self.mode = Mode::Chat;
    }

    fn clamp_session_picker_to_filter(&mut self) {
        let count = self
            .chat_model()
            .map(|chat| chat.session_picker_ids(&self.session.store.sessions).len())
            .unwrap_or(0);
        if let Some(chat) = self.chat_model_mut() {
            chat.clamp_session_picker_selection(count);
        }
    }

    pub fn compact_chat_session(&mut self) {
        self.start_chat_compaction(None, false);
    }

    pub fn set_chat_auto_compact(&mut self, setting: AutoCompactOverride) {
        if !(51..=95).contains(&setting.threshold) {
            return;
        }
        if let Some(chat) = self.chat_model_mut() {
            chat.auto_compact_override = Some(setting);
        }
        self.sync_chat_session();
        let session_id = match self.focused_session_id() {
            Some(session_id) => session_id,
            None => {
                let Some((agent, model, tab_id)) = self.chat.workspace.as_ref().map(|workspace| {
                    let tab = workspace.focused_tab().expect("focused chat tab");
                    (
                        tab.chat.current_agent.name().to_string(),
                        tab.chat.model_name.clone(),
                        tab.id,
                    )
                }) else {
                    return;
                };
                let session_id = self.session.store.create_session(&agent, &model);
                if let Some(tab) = self
                    .chat
                    .workspace
                    .as_mut()
                    .and_then(|workspace| workspace.tab_mut(tab_id))
                {
                    tab.session_id = Some(session_id);
                    tab.chat.bind_conversation(Some(session_id));
                    tab.shell_session_id = Some(session_id);
                }
                session_id
            }
        };
        let persistence_error = self
            .session
            .store
            .update_auto_compact_override(session_id, Some(setting))
            .err();
        if let Some(chat) = self.chat_model_mut() {
            if let Some(error) = persistence_error {
                chat.notify_error(format!("Session write failed: {error}"));
            } else {
                chat.notify_info(if setting.enabled {
                    format!("Auto-compaction enabled at {}%.", setting.threshold)
                } else {
                    "Auto-compaction disabled for this session.".into()
                });
            }
        }
        self.set_current_session_to_focused();
    }

    fn mention_project_root(&self) -> std::path::PathBuf {
        resolve_project_root(Path::new(&self.session.current_dir))
    }

    pub fn refresh_chat_mention_candidates(&mut self) {
        let supports_agents = self
            .chat_model()
            .is_some_and(|chat| chat.has_tool("run_agent_task"));
        let agents = if supports_agents {
            self.connection
                .daemon
                .get_agent_profiles()
                .iter()
                .filter(|(name, _)| name.as_str() != "compactor")
                .map(|(name, profile)| (name.clone(), profile.description.clone()))
                .collect()
        } else {
            Vec::new()
        };
        let candidates =
            ProjectContext::new(self.mention_project_root()).mention_candidates(agents);
        if let Some(chat) = self.chat_model_mut()
            && chat.mention_picker_active()
        {
            chat.set_mention_candidates(candidates);
        }
    }

    pub fn prepare_chat_turn(&self, input: String, mentions: &[InputMention]) -> PreparedChatTurn {
        ProjectContext::new(self.mention_project_root()).prepare_turn(input, mentions)
    }

    pub fn send_prepared_chat_turn(&mut self, mut turn: PreparedChatTurn) {
        let Some(tab_id) = self
            .chat
            .workspace
            .as_ref()
            .map(ChatWorkspace::focused_tab_id)
        else {
            return;
        };
        if let Some(pending) = self.chat.pending_compactions.get_mut(&tab_id) {
            if pending.queued_turn.is_none() {
                pending.queued_turn = Some(turn);
            }
            if let Some(chat) = self.chat_model_mut() {
                chat.notify_info("Queued until compaction finishes.");
            }
            return;
        }

        let should_compact = self
            .chat_model()
            .is_some_and(|chat| chat.should_auto_compact_turn(&turn.messages));
        if should_compact && self.start_chat_compaction(Some(turn.clone()), true) {
            return;
        }
        let sent = if let Some(chat) = self.chat_model_mut() {
            chat.fit_prepared_turn(&mut turn);
            chat.send_prepared(turn)
        } else {
            false
        };
        if sent {
            self.sync_chat_session();
        }
    }

    fn start_chat_compaction(
        &mut self,
        queued_turn: Option<PreparedChatTurn>,
        automatic: bool,
    ) -> bool {
        let Some(tab_id) = self
            .chat
            .workspace
            .as_ref()
            .map(ChatWorkspace::focused_tab_id)
        else {
            return false;
        };
        if self.chat.pending_compactions.contains_key(&tab_id) {
            return true;
        }
        if self.chat_model().is_some_and(|chat| chat.agent_busy) {
            if let Some(chat) = self.chat_model_mut() {
                chat.notify_warn("Agent is busy. Interrupt or wait before compacting.");
            }
            return false;
        }

        self.sync_chat_session();
        let Some(session_id) = self.focused_session_id() else {
            return false;
        };
        let raw_message_count = self.session.store.raw_message_count(session_id);
        let Some((
            messages,
            split,
            context_window,
            agent,
            model,
            before_tokens,
            base_usage,
            base_telemetry,
        )) = self.chat_model().and_then(|chat| {
            let messages = chat.messages.clone();
            let split =
                crate::compaction::whole_turn_split(&messages, chat.compaction_message_target())?;
            let before_tokens = crate::compaction::estimate_messages_tokens(&messages);
            Some((
                messages,
                split,
                chat.context_window,
                chat.current_agent.name().to_string(),
                chat.model_name.clone(),
                before_tokens,
                chat.token_usage,
                chat.last_telemetry.clone(),
            ))
        })
        else {
            if !automatic && let Some(chat) = self.chat_model_mut() {
                chat.notify_info("Nothing to compact at the 50% target.");
            }
            return false;
        };

        let removed = messages[..split].to_vec();
        let kept = messages[split..].to_vec();
        let removed_for_task = removed.clone();
        let max_output_tokens = crate::compaction::summary_output_limit(context_window);
        let backend =
            DaemonChatBackend::new(self.connection.chat_daemon_endpoint.clone(), "compactor");
        let (tx, rx) = tokio::sync::oneshot::channel();
        let task_handle = tokio::spawn(async move {
            let removed_tokens = crate::compaction::estimate_messages_tokens(&removed_for_task);
            let response = crate::compaction::llm_extract::extract_session_summary(
                &removed_for_task,
                &backend,
                max_output_tokens,
            )
            .await;
            let (candidate, telemetry, token_usage, mut method, mut error) = match response {
                Ok(response) => (
                    response.content,
                    response.telemetry,
                    response.token_usage,
                    "llm".to_string(),
                    None,
                ),
                Err(reason) => (
                    String::new(),
                    None,
                    0,
                    "local_fallback".to_string(),
                    Some(reason.to_string()),
                ),
            };
            let summary = if crate::compaction::accepts_summary(&candidate, removed_tokens) {
                Some(candidate)
            } else {
                method = "local_fallback".into();
                let fallback = crate::compaction::local_structured_summary(
                    &removed_for_task,
                    max_output_tokens,
                );
                if !crate::compaction::accepts_summary(&fallback, removed_tokens) {
                    error = Some("compaction did not shrink the removed context".into());
                    None
                } else {
                    Some(fallback)
                }
            };
            let _ = tx.send(CompactorOutput {
                summary,
                error,
                telemetry,
                token_usage,
                method,
            });
        });

        self.chat.pending_compactions.insert(
            tab_id,
            PendingCompaction {
                session_id,
                raw_message_count,
                removed,
                kept,
                agent,
                model,
                queued_turn,
                before_tokens,
                base_usage,
                base_telemetry,
                rx,
                _task: OwnedTask::new(task_handle),
            },
        );
        if let Some(chat) = self.chat_model_mut() {
            chat.notify_info(if automatic {
                "Auto-compacting before the queued turn…"
            } else {
                "Compacting conversation…"
            });
        }
        true
    }

    pub fn poll_chat_compactions(&mut self) {
        let tab_ids: Vec<_> = self.chat.pending_compactions.keys().copied().collect();
        for tab_id in tab_ids {
            let result = match self.chat.pending_compactions.get_mut(&tab_id) {
                Some(pending) => match pending.rx.try_recv() {
                    Ok(result) => Some(result),
                    Err(tokio::sync::oneshot::error::TryRecvError::Empty) => None,
                    Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                        Some(CompactorOutput {
                            summary: None,
                            error: Some("compactor task stopped unexpectedly".into()),
                            telemetry: None,
                            token_usage: 0,
                            method: "failed".into(),
                        })
                    }
                },
                None => None,
            };
            let Some(result) = result else {
                continue;
            };
            let Some(pending) = self.chat.pending_compactions.remove(&tab_id) else {
                continue;
            };
            self.finish_chat_compaction(tab_id, pending, result);
        }
    }

    fn finish_chat_compaction(
        &mut self,
        tab_id: ChatTabId,
        pending: PendingCompaction,
        result: CompactorOutput,
    ) {
        let cumulative_usage = pending.base_usage.saturating_add(result.token_usage);
        let telemetry = result.telemetry.clone().or(pending.base_telemetry.clone());
        if let Some(chat) = self
            .chat
            .workspace
            .as_mut()
            .and_then(|workspace| workspace.tab_mut(tab_id))
            .map(|tab| &mut tab.chat)
        {
            chat.token_usage = cumulative_usage;
            if let Some(report) = result.telemetry.clone() {
                chat.last_telemetry = Some(report);
            }
        }

        let Some(summary) = result.summary else {
            let metadata_error = self
                .session
                .store
                .update_token_usage(pending.session_id, cumulative_usage)
                .err()
                .or_else(|| {
                    self.session
                        .store
                        .update_telemetry(pending.session_id, telemetry)
                        .err()
                });
            if let Some(chat) = self
                .chat
                .workspace
                .as_mut()
                .and_then(|workspace| workspace.tab_mut(tab_id))
                .map(|tab| &mut tab.chat)
            {
                chat.notify_warn(result.error.unwrap_or_else(|| "Compaction failed.".into()));
                if let Some(error) = metadata_error {
                    chat.notify_error(format!("Session write failed: {error}"));
                }
                if let Some(mut turn) = pending.queued_turn {
                    chat.fit_prepared_turn(&mut turn);
                    chat.send_prepared(turn);
                }
            }
            return;
        };

        let mut replacement = vec![ChatMessage::compacted(summary.clone())];
        replacement.extend(pending.kept.clone());
        let after_tokens = crate::compaction::estimate_messages_tokens(&replacement);
        let record = CompactionRecord {
            timestamp: chrono::Utc::now(),
            removed_messages: pending.removed.len(),
            before_tokens: pending.before_tokens,
            after_tokens,
            method: result.method,
        };
        let persisted = self
            .session
            .store
            .persist_compaction(crate::session::CompactionWrite {
                session_id: pending.session_id,
                raw_message_count: pending.raw_message_count,
                removed: &pending.removed,
                replacement: &replacement,
                agent: &pending.agent,
                model: &pending.model,
                cumulative_token_usage: cumulative_usage,
                telemetry: telemetry.clone(),
                record,
            });
        let chat = self
            .chat
            .workspace
            .as_mut()
            .and_then(|workspace| workspace.tab_mut(tab_id))
            .map(|tab| &mut tab.chat);
        match (persisted, chat) {
            (Ok(()), Some(chat)) => {
                chat.last_telemetry = telemetry;
                chat.apply_persisted_compaction(summary, pending.kept);
                if let Some(mut turn) = pending.queued_turn {
                    chat.fit_prepared_turn(&mut turn);
                    chat.send_prepared(turn);
                }
            }
            (Ok(()), None) => {}
            (Err(error), Some(chat)) => {
                let _ = self
                    .session
                    .store
                    .update_token_usage(pending.session_id, cumulative_usage);
                let _ = self
                    .session
                    .store
                    .update_telemetry(pending.session_id, telemetry);
                chat.notify_warn(format!("Compaction persistence failed: {error}"));
                if let Some(mut turn) = pending.queued_turn {
                    chat.fit_prepared_turn(&mut turn);
                    chat.send_prepared(turn);
                }
            }
            (Err(_), None) => {
                let _ = self
                    .session
                    .store
                    .update_token_usage(pending.session_id, cumulative_usage);
                let _ = self
                    .session
                    .store
                    .update_telemetry(pending.session_id, telemetry);
            }
        }
    }

    pub(super) fn focused_session_id(&self) -> Option<Uuid> {
        self.chat
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.focused_tab())
            .and_then(|tab| tab.session_id)
    }

    pub(super) fn set_current_session_to_focused(&mut self) {
        self.session.store.current_id = self.focused_session_id();
        self.sync_active_shell_session();
    }

    fn close_focused_session_picker(&mut self) {
        if let Some(chat) = self.chat_model_mut() {
            chat.show_session_picker = false;
            chat.session_picker_split = false;
            chat.session_rename = None;
            chat.pending_session_delete = None;
            chat.session_search.clear();
        }
    }

    pub(super) fn notify_focused_chat(&mut self, message: impl Into<String>) {
        let message = message.into();
        if let Some(chat) = self.chat_model_mut() {
            chat.notify_warn(message);
        }
    }

    fn rebind_tab_shell_to_session(&mut self, tab_id: ChatTabId, session_id: Uuid) {
        let old_shell_id = self
            .chat
            .workspace
            .as_mut()
            .and_then(|workspace| workspace.tab_mut(tab_id))
            .and_then(|tab| tab.shell_session_id.replace(session_id));
        if let Some(old_shell_id) = old_shell_id {
            if old_shell_id != session_id
                && let Some(shell) = self.shell.sessions.remove(&old_shell_id)
            {
                self.shell.sessions.entry(session_id).or_insert(shell);
            }
            if self.shell.active_session == Some(old_shell_id) {
                self.shell.active_session = Some(session_id);
            }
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

/// Whether attaching to the observed daemon conversation adds anything the
/// tab doesn't already show.
///
/// - Running sessions always attach: live output is worth following.
/// - Completed sessions attach only with more messages than the tab holds;
///   a replay without new content only rebuilds the transcript (visible
///   flash) and re-reports a recorded completion — and unlike a failure it
///   always carries an answer worth catching up on, so the staged prompt
///   never counts as held here.
/// - Failed sessions attach only when their request goes beyond what the tab
///   holds (sent messages plus the staged retry prompt, which never reached
///   `messages`): every TUI turn runs on the daemon, so replaying an
///   already-held failure stacks a daemon-wrapped duplicate marker for a
///   single provider call.
fn should_attach_live_observation(
    status: ChatSessionStatus,
    initial: &[ChatMessage],
    messages: &[ChatMessage],
    staged_retry: Option<&[ChatMessage]>,
) -> bool {
    match status {
        ChatSessionStatus::Running => true,
        ChatSessionStatus::Completed => initial.len() > messages.len(),
        ChatSessionStatus::Failed => !failed_request_already_held(messages, staged_retry, initial),
    }
}

/// Whether the whole failed request is already visible locally: a prefix of
/// the sent messages plus any staged (not yet tail-matching) retry prompt.
fn failed_request_already_held(
    messages: &[ChatMessage],
    staged_retry: Option<&[ChatMessage]>,
    request: &[ChatMessage],
) -> bool {
    let staged: &[ChatMessage] = match staged_retry {
        Some(staged)
            if !staged.is_empty()
                && !crate::model::chat::message_tail_matches(messages, staged) =>
        {
            staged
        }
        _ => &[],
    };
    if request.len() > messages.len() + staged.len() {
        return false;
    }
    request.iter().enumerate().all(|(index, expected)| {
        let held = if index < messages.len() {
            &messages[index]
        } else {
            &staged[index - messages.len()]
        };
        expected.role == held.role && expected.content == held.content
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use kxai_protocol::ChatSessionStatus;

    #[tokio::test]
    async fn monitor_skips_tabs_with_pending_compaction() {
        use async_trait::async_trait;
        use kxai_core::chat::{ChatBackend, ChatConfig, ChatResponse};
        use kxai_core::tool::ToolDef;
        use kxai_protocol::DaemonEndpoint;
        use std::sync::Arc;

        struct NoopBackend;
        #[async_trait]
        impl ChatBackend for NoopBackend {
            async fn chat(
                &self,
                _messages: &[kxai_core::tool::ChatMessage],
                _system_prompt: Option<&str>,
                _tools: &[ToolDef],
            ) -> Result<ChatResponse, kxai_core::chat::ChatFailure> {
                Ok(ChatResponse {
                    content: String::new(),
                    reasoning: String::new(),
                    reasoning_signature: None,
                    provider_state: None,
                    tool_calls: Vec::new(),
                    token_usage: 0,
                    telemetry: None,
                })
            }
        }

        let root =
            std::env::temp_dir().join(format!("kxai-monitor-compact-{}", uuid::Uuid::now_v7()));
        let mut app = super::super::App::new_disconnected();
        app.session.store = SessionStore::new(&root);
        app.set_chat_model(ChatModel::new(
            Arc::new(NoopBackend),
            Vec::new(),
            ChatConfig::default(),
        ));
        let tab_id = app.chat.workspace.as_ref().unwrap().focused_tab_id();
        let session_id = uuid::Uuid::now_v7();
        app.chat
            .workspace
            .as_mut()
            .unwrap()
            .tab_mut(tab_id)
            .unwrap()
            .session_id = Some(session_id);
        // Dead port: queueing only spawns the resolver, which is enough to
        // observe whether the monitor attempted an attach.
        app.connection
            .chat_daemon_endpoint
            .replace(Some(DaemonEndpoint::loopback(1)));

        // Control: idle tab with no compaction queues an observation.
        app.monitor_focused_live_chat();
        assert_eq!(app.chat.pending_live_observations.len(), 1);
        app.chat.pending_live_observations.clear();
        app.chat.live_observation_checks.clear();

        // With a compaction rewriting the transcript, no attach is queued.
        let (_compactor_tx, compactor_rx) = tokio::sync::oneshot::channel();
        app.chat.pending_compactions.insert(
            tab_id,
            PendingCompaction {
                session_id,
                raw_message_count: 0,
                removed: Vec::new(),
                kept: Vec::new(),
                agent: "Ask".into(),
                model: "test".into(),
                queued_turn: None,
                before_tokens: 0,
                base_usage: 0,
                base_telemetry: None,
                rx: compactor_rx,
                _task: crate::supervisor::OwnedTask::new(tokio::spawn(async {})),
            },
        );
        app.monitor_focused_live_chat();
        assert!(
            app.chat.pending_live_observations.is_empty(),
            "observation must wait for the compaction to land"
        );

        // Once the compaction lands, observation resumes.
        app.chat.pending_compactions.remove(&tab_id);
        app.monitor_focused_live_chat();
        assert_eq!(app.chat.pending_live_observations.len(), 1);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn attach_gate_skips_replays_without_new_content() {
        use kxai_core::tool::ChatMessage;

        let user = |content: &str| ChatMessage::user(content);
        // Live elsewhere: always attach, even with nothing new.
        assert!(should_attach_live_observation(
            ChatSessionStatus::Running,
            &[],
            &[user("a")],
            None,
        ));
        // Completed with newer messages: attach to catch up; without: skip.
        assert!(should_attach_live_observation(
            ChatSessionStatus::Completed,
            &[user("a"), user("b")],
            &[user("a")],
            None,
        ));
        assert!(!should_attach_live_observation(
            ChatSessionStatus::Completed,
            &[user("a")],
            &[user("a")],
            None,
        ));
        assert!(!should_attach_live_observation(
            ChatSessionStatus::Completed,
            &[],
            &[user("a")],
            None,
        ));
        // Failed replay of the staged prompt (never reached `messages`):
        // skip; with genuinely new content: attach.
        assert!(!should_attach_live_observation(
            ChatSessionStatus::Failed,
            &[user("a")],
            &[],
            Some(&[user("a")][..]),
        ));
        assert!(should_attach_live_observation(
            ChatSessionStatus::Failed,
            &[user("a"), user("b")],
            &[user("a")],
            None,
        ));
    }

    #[test]
    fn failed_replay_of_held_request_skips_but_new_failures_attach() {
        use kxai_core::tool::ChatMessage;

        let hello = || ChatMessage::user("hello");
        let bye = || ChatMessage::user("bye");
        // The reported bug: outputless local failure, prompt only in the
        // staged retry, daemon replaying the same failed request.
        assert!(failed_request_already_held(
            &[],
            Some(&[hello()][..]),
            &[hello()]
        ));
        // Merged prompt (interrupt) with the sidecar tail still staged:
        // the tail-match keeps the prompt counted exactly once.
        assert!(failed_request_already_held(
            &[hello()],
            Some(&[hello()][..]),
            &[hello()]
        ));
        // Daemon behind the tab: nothing new to report.
        assert!(failed_request_already_held(
            &[hello(), bye()],
            None,
            &[hello()]
        ));
        // Genuinely new failed content: the tab must catch up.
        assert!(!failed_request_already_held(
            &[hello()],
            None,
            &[hello(), bye()]
        ));
        // Same count, different prompt: a different failure, must attach.
        assert!(!failed_request_already_held(
            &[],
            Some(&[hello()][..]),
            &[bye()]
        ));
        // No staged retry and nothing held: nothing to compare against.
        assert!(!failed_request_already_held(&[], None, &[hello()]));
    }
}
