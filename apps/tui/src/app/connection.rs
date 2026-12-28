use koteli_protocol::TaskSummary;
use std::future::Future;

use koteli_client::ClientError;

use crate::daemon::DaemonHandle;
use crate::model::graph::GraphData;
use crate::model::{Mode, tasks::TaskListModel};

use super::App;
use super::config::provider_status_message;

pub(super) type ConnectionResult = Result<(DaemonHandle, Vec<TaskSummary>), ClientError>;
type BoxedConnection = std::pin::Pin<Box<dyn Future<Output = ConnectionResult> + Send>>;

impl App {
    fn apply_daemon_connection(&mut self, mut daemon: DaemonHandle, tasks: Vec<TaskSummary>) {
        let return_to_chat = self.mode == Mode::Chat;
        let active_profile = self
            .chat_model()
            .map(|chat| chat.current_agent.profile_name());
        let status_message =
            provider_status_message(&daemon, active_profile).unwrap_or_else(|| "Connected".into());
        self.connection
            .chat_daemon_endpoint
            .replace(daemon.endpoint().cloned());
        let graph_snapshot = daemon.take_graph_snapshot();
        self.connection.daemon = daemon;
        self.task.list = TaskListModel {
            tasks,
            ..TaskListModel::new()
        };
        // The daemon's graph, or else the replayed history, fills the graph;
        // the task list roots each session's agents at its chat, before the
        // first refresh.
        if let Some(snapshot) = graph_snapshot {
            self.task.list.graph = GraphData::from_snapshot(&snapshot);
        }
        self.task.list.graph.set_tasks(&self.task.list.tasks);
        self.rebind_session_store_to_daemon();
        self.adopt_default_agent();
        self.refresh_chat_runtime();
        self.connection.connected = true;
        self.connection.refused = None;
        self.connection.status_message = status_message;
        // WHY: the farewell sends the user back to the turn it left running
        // (T-508).
        self.tell_of_running_turns();
        self.mode = if return_to_chat {
            Mode::Chat
        } else {
            Mode::TaskList
        };
    }

    /// Start blank tabs on the daemon's `default_agent` (I-049 G2): a tab
    /// with no messages has made no choice yet. A profile this build has no
    /// agent for leaves the tab as it is.
    fn adopt_default_agent(&mut self) {
        let Some(agent) = self
            .connection
            .daemon
            .default_agent()
            .and_then(crate::model::chat::AgentType::from_profile)
        else {
            return;
        };
        let Some(workspace) = self.chat.workspace.as_mut() else {
            return;
        };
        for tab in workspace.tabs_mut() {
            if tab.chat.messages.is_empty() && !tab.chat.agent_busy {
                tab.chat.current_agent = agent;
            }
        }
    }

    pub fn retry_connect_default(&mut self) {
        let connect = self.default_connection();
        self.start_user_connection(connect);
    }

    /// Name the remote daemon the default connection goes to; empty or
    /// `None` discovers a local daemon.
    pub fn use_remote(&mut self, name: Option<String>) {
        self.connection.remote = name.filter(|name| !name.is_empty());
        if !self.connection.connected {
            self.connection.status_message = format!(
                "{} — {}",
                koteli_protocol::NOT_CONNECTED,
                koteli_protocol::daemon_advice(self.connection.remote.as_deref())
            );
        }
    }

    /// The remote `--daemon` named, or discovery from the working directory.
    fn default_connection(&self) -> BoxedConnection {
        match self.connection.remote.clone() {
            Some(name) => Box::pin(DaemonHandle::connect_remote(name)),
            None => Box::pin(DaemonHandle::connect()),
        }
    }

    pub fn retry_connect_with_port(&mut self, port: u16) {
        self.start_user_connection(DaemonHandle::connect_to(port));
    }

    pub fn retry_connect_with_path(&mut self, path: &str) {
        let path = path.to_owned();
        self.start_user_connection(async move { DaemonHandle::connect_path(&path).await });
    }

    fn start_user_connection(
        &mut self,
        connect: impl Future<Output = ConnectionResult> + Send + 'static,
    ) {
        self.start_connection(connect);
        self.connection.status_message = "Connecting…".into();
    }

    fn start_connection(
        &mut self,
        connect: impl Future<Output = ConnectionResult> + Send + 'static,
    ) {
        self.connection.task = None;
        let (tx, rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let _ = tx.send(connect.await);
        });
        self.connection.result_rx = Some(rx);
        self.connection.task = Some(crate::supervisor::OwnedTask::new(task));
    }

    pub fn is_connecting(&self) -> bool {
        self.connection.result_rx.is_some()
    }

    pub fn is_starting(&self) -> bool {
        self.connection.initial && self.is_connecting()
    }

    pub fn is_user_connecting(&self) -> bool {
        self.is_connecting() && self.connection.status_message == "Connecting…"
    }

    pub fn poll_connection(&mut self) {
        let Some(rx) = self.connection.result_rx.as_mut() else {
            return;
        };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(tokio::sync::oneshot::error::TryRecvError::Empty) => return,
            Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                self.connection.result_rx = None;
                self.connection.task = None;
                self.connection.initial = false;
                self.connection.refused = None;
                self.connection.status_message =
                    "Daemon connection task stopped unexpectedly".into();
                return;
            }
        };
        self.connection.result_rx = None;
        self.connection.task = None;
        self.connection.initial = false;
        match result {
            Ok((daemon, tasks)) => self.apply_daemon_connection(daemon, tasks),
            Err(error) => {
                let message = error.connect_failure(self.connection.remote.as_deref());
                // WHY kept apart: a client its daemon refused needs a token,
                // not a started daemon or a retry, and the views say so
                // (I-101 M3).
                self.connection.refused =
                    matches!(error, ClientError::Refused { .. }).then(|| message.clone());
                self.connection.status_message = message;
            }
        }
    }

    pub fn auto_reconnect(&mut self) {
        if !self.connection.connected
            && !self.is_connecting()
            && self.connection.daemon.reconnect_due()
        {
            let connect = self.default_connection();
            self.start_connection(connect);
        }
    }

    pub fn handle_daemon_disconnect(&mut self) {
        self.connection.connected = false;
        self.connection.chat_daemon_endpoint.clear();
        self.connection.daemon = DaemonHandle::disconnected();
        self.session.current_dir = self.session.terminal_dir.clone();
        // WHY: busy turns are left running. Each follows its daemon turn on a
        // connection of its own, which re-attaches if it can and reports the
        // turn lost if it cannot. Failing them here — on the word of this
        // control connection alone — would offer a retry for a turn the
        // daemon may still finish, running the prompt twice.
        self.rebind_session_store_to_daemon();
    }
}

#[cfg(test)]
mod tests {
    use std::future;
    use std::time::Duration;

    use super::*;
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn connecting_gives_the_open_chat_the_daemons_context_limits() {
        // WHY: chat is the start page, so its tab is built before the first
        // connection completes and knows no context window; without one,
        // automatic compaction never runs.
        let mut app = App::new_disconnected();
        let agent = app.chat_model().unwrap().current_agent;
        assert_eq!(app.chat_model().unwrap().context_window, None);

        app.apply_daemon_connection(
            DaemonHandle::with_test_limits(agent.profile_name(), Some(4096), false, 60),
            Vec::new(),
        );

        let chat = app.chat_model().unwrap();
        assert_eq!(chat.context_window, Some(4096));
        // No override on this tab, so these are the daemon's defaults.
        assert!(!chat.effective_auto_compact());
        assert_eq!(chat.effective_auto_compact_threshold(), 60);
    }

    /// I-088 S2: on a daemon with no model set up the open chat names no
    /// model, where it said `daemon`; a daemon that names one shows it.
    #[tokio::test]
    async fn a_daemon_with_no_model_gives_the_chat_no_model_name() {
        let status = |provider: Option<&str>, model: Option<&str>| {
            serde_json::from_value(serde_json::json!({
                "running_tasks": 0,
                "queued_tasks": 0,
                "total_events": 0,
                "uptime_secs": 0,
                "llm_provider": provider,
                "llm_model": model,
                "provider_status": {
                    "provider": provider.unwrap_or_default(),
                    "state": "invalid_config",
                    "last_error_message": "No model is set up: log in first.",
                    "updated_at": "2026-12-07T00:00:00Z"
                }
            }))
            .unwrap()
        };
        let mut app = App::new_disconnected();

        app.apply_daemon_connection(
            DaemonHandle::with_test_status(status(None, None)),
            Vec::new(),
        );
        assert_eq!(app.chat_model().unwrap().model_display(), "");

        app.apply_daemon_connection(
            DaemonHandle::with_test_status(status(Some("lm-studio"), Some("qwen"))),
            Vec::new(),
        );
        assert_eq!(app.chat_model().unwrap().model_display(), "qwen");
    }

    /// A blank tab starts on the daemon's `default_agent`; a tab with a
    /// conversation keeps its agent, and a profile with no TUI agent changes
    /// nothing (I-049 G2).
    #[tokio::test]
    async fn connecting_starts_blank_tabs_on_the_daemons_default_agent() {
        use crate::model::chat::AgentType;
        let mut app = App::new_disconnected();
        assert_ne!(app.chat_model().unwrap().current_agent, AgentType::Build);

        app.apply_daemon_connection(DaemonHandle::with_test_default_agent("build"), Vec::new());
        assert_eq!(app.chat_model().unwrap().current_agent, AgentType::Build);

        let chat = app.chat_model_mut().unwrap();
        chat.current_agent = AgentType::Plan;
        chat.messages
            .push(koteli_core::tool::ChatMessage::user("already talking"));
        app.apply_daemon_connection(DaemonHandle::with_test_default_agent("build"), Vec::new());
        assert_eq!(
            app.chat_model().unwrap().current_agent,
            AgentType::Plan,
            "kept"
        );

        app.chat_model_mut().unwrap().messages.clear();
        app.apply_daemon_connection(DaemonHandle::with_test_default_agent("custom"), Vec::new());
        assert_eq!(
            app.chat_model().unwrap().current_agent,
            AgentType::Plan,
            "no such agent"
        );
    }

    /// A new TUI starts with no agent chosen: a blank tab is on Auto before
    /// and after connecting to a daemon whose `default_agent` is unset.
    #[tokio::test]
    async fn a_blank_tab_starts_in_auto_mode() {
        use crate::model::chat::AgentType;
        let mut app = App::new_disconnected();
        assert_eq!(app.chat_model().unwrap().current_agent, AgentType::Auto);

        app.chat_model_mut().unwrap().current_agent = AgentType::Plan;
        app.apply_daemon_connection(
            DaemonHandle::with_test_default_agent(koteli_protocol::AUTO_AGENT),
            Vec::new(),
        );
        assert_eq!(app.chat_model().unwrap().current_agent, AgentType::Auto);
    }

    #[tokio::test]
    async fn connecting_gives_the_graph_each_tasks_session() {
        // WHY: replayed history arrives before any refresh, and without the
        // sessions its agents would have no chat root to hang from.
        let mut app = App::new_disconnected();
        let session = uuid::Uuid::now_v7().to_string();
        let task = TaskSummary {
            id: format!("task-{}", koteli_shared::id::TaskId::new()),
            description: "tidy both files".into(),
            kind: "implement".into(),
            state: "Running".into(),
            created_at: "2026-10-27T01:00:00Z".into(),
            session: Some(session.clone()),
            parent_id: None,
            ..Default::default()
        };

        app.apply_daemon_connection(DaemonHandle::disconnected(), vec![task]);

        let sessions = &app.task.list.graph.sessions;
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].session, session);
    }

    #[tokio::test]
    async fn connecting_keeps_a_tabs_own_auto_compaction_choice() {
        let mut app = App::new_disconnected();
        let agent = app.chat_model().unwrap().current_agent;
        app.chat_model_mut().unwrap().auto_compact_override =
            Some(crate::session::AutoCompactOverride {
                enabled: true,
                threshold: 51,
            });

        app.apply_daemon_connection(
            DaemonHandle::with_test_limits(agent.profile_name(), Some(4096), false, 90),
            Vec::new(),
        );

        let chat = app.chat_model().unwrap();
        assert!(chat.effective_auto_compact());
        assert_eq!(chat.effective_auto_compact_threshold(), 51);
    }

    /// Poll `app` until its connection attempt has settled.
    async fn settle(app: &mut App) {
        tokio::time::timeout(Duration::from_secs(1), async {
            while app.is_connecting() {
                app.poll_connection();
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    }

    /// I-101 M3: a daemon that answered and refused this client is kept as
    /// refusing it, in the sentence every client shows; any other outcome
    /// clears it.
    #[tokio::test]
    async fn a_refusal_is_kept_until_another_outcome() {
        let refused = || ClientError::Refused {
            authority: "127.0.0.1:42137".into(),
            reason: "invalid daemon token".into(),
        };
        let sentence = koteli_protocol::wording::daemon_refused(
            None,
            "127.0.0.1:42137",
            "invalid daemon token",
        );
        let mut app = App::new_disconnected();

        app.start_user_connection(future::ready(Err::<(DaemonHandle, Vec<TaskSummary>), _>(
            refused(),
        )));
        settle(&mut app).await;
        assert_eq!(app.connection.refused.as_deref(), Some(sentence.as_str()));

        app.start_user_connection(future::ready(Err::<(DaemonHandle, Vec<TaskSummary>), _>(
            ClientError::ConnectionClosed,
        )));
        settle(&mut app).await;
        assert_eq!(app.connection.refused, None);

        app.start_user_connection(future::ready(Err::<(DaemonHandle, Vec<TaskSummary>), _>(
            refused(),
        )));
        settle(&mut app).await;
        let agent = app.chat_model().unwrap().current_agent;
        app.apply_daemon_connection(
            DaemonHandle::with_test_limits(agent.profile_name(), Some(4096), false, 90),
            Vec::new(),
        );
        assert_eq!(app.connection.refused, None);
    }

    #[tokio::test]
    async fn connection_attempt_does_not_block_app_startup() {
        let mut app = App::new_disconnected();

        app.start_user_connection(future::pending::<ConnectionResult>());

        assert!(!app.connection.connected);
        assert!(app.is_connecting());
        assert!(app.is_starting());
        assert_eq!(app.connection.status_message, "Connecting…");
    }

    #[tokio::test]
    async fn dropping_app_cancels_pending_connection_attempt() {
        let mut app = App::new_disconnected();
        app.start_user_connection(future::pending::<ConnectionResult>());
        let abort_handle = app
            .connection
            .task
            .as_ref()
            .expect("connection task")
            .abort_handle();

        drop(app);
        tokio::task::yield_now().await;

        assert!(abort_handle.is_finished());
    }

    #[tokio::test]
    async fn closed_daemon_port_does_not_leave_startup_pending() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let mut app = App::new_disconnected();
        app.retry_connect_with_port(port);

        tokio::time::timeout(Duration::from_secs(1), async {
            while app.is_connecting() {
                app.poll_connection();
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();

        assert!(!app.connection.connected);
        assert!(!app.is_starting());
        assert!(
            app.connection
                .status_message
                .starts_with("daemon not reachable:")
        );
    }

    #[tokio::test]
    async fn a_daemon_disconnect_leaves_a_running_turn_to_its_own_stream() {
        struct Hangs;

        #[async_trait::async_trait]
        impl koteli_core::chat::ChatBackend for Hangs {
            async fn chat(
                &self,
                _messages: &[koteli_core::tool::ChatMessage],
                _system_prompt: Option<&str>,
                _tools: &[koteli_core::tool::ToolDef],
            ) -> Result<koteli_core::chat::ChatResponse, koteli_core::chat::ChatFailure>
            {
                future::pending().await
            }
        }

        let mut app = App::new_disconnected();
        app.connection.connected = true;
        app.set_chat_model(crate::model::chat::ChatModel::new(
            std::sync::Arc::new(Hangs),
            Vec::new(),
            koteli_core::chat::ChatConfig::default(),
        ));
        let chat = app.chat_model_mut().unwrap();
        chat.send("still running".into());
        chat.poll_events();
        assert!(app.chat_model().unwrap().agent_busy);

        app.handle_daemon_disconnect();

        // The turn's own stream decides: it re-attaches or reports the loss.
        assert!(app.chat_model().unwrap().agent_busy);
    }

    #[tokio::test]
    async fn daemon_disconnect_restores_terminal_dir_and_defers_reconnect() {
        let mut app = App::new_disconnected();
        app.connection.connected = true;
        app.connection.initial = false;

        app.handle_daemon_disconnect();

        assert!(!app.connection.connected);
        assert!(!app.is_connecting());
        assert!(!app.is_user_connecting());
        assert!(!app.is_starting());
        assert!(app.connection.chat_daemon_endpoint.current().is_none());
        assert_eq!(app.session.current_dir, app.session.terminal_dir);
    }
}
