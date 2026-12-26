use std::path::Path;

use koteli_core::tool::ChatMessage;
use koteli_protocol::ChatSessionStatus;
use ratatui::layout::Rect;
use uuid::Uuid;

use crate::daemon::DaemonChatBackend;
use crate::model::{
    Mode,
    chat::{
        AgentType, ChatModel, ChatRegion, ChatTabId, ChatWorkspace, InputMention, PreparedChatTurn,
        RegionSeparator, SpatialDirection,
    },
};
use crate::session::SessionStore;
use crate::session::{AutoCompactOverride, CompactionRecord, normalize_session_title};
use crate::supervisor::OwnedTask;

use super::App;
use super::chat_runtime::{ChatRuntime, build_chat_runtime};
use super::config::{
    agent_model_name, load_agent_tool_defs, resolve_project_root, resolve_session_koteli_dir,
};
use super::project_context::ProjectContext;

mod compaction;
mod daemon_list;
mod live;
mod login;
mod models;
mod session;
mod steer;
mod stored;
mod sync;
mod tabs;
mod turn;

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
    telemetry: Option<koteli_shared::context::LlmCallTelemetry>,
    model_choice: crate::model::chat::ModelChoice,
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
    base_telemetry: Option<koteli_shared::context::LlmCallTelemetry>,
    rx: tokio::sync::oneshot::Receiver<CompactorOutput>,
    _task: OwnedTask,
}

/// What the daemon took back for `/undo`; `None` when this process did not
/// run the turn, so no daemon call was made.
type UndoReply = Result<Option<koteli_protocol::ChatAgentUndoResult>, String>;

pub(super) struct PendingUndo {
    prompt_index: usize,
    rx: tokio::sync::oneshot::Receiver<UndoReply>,
    _task: OwnedTask,
}

pub(crate) use daemon_list::MCP_USAGE;
pub(super) use daemon_list::{
    PendingDaemonEdit, PendingDaemonList, PendingDaemonOpen, PendingFork, PendingMcp,
    PendingMemory, PendingPermissions, PendingPlugins, PendingSide, PendingSkills,
};
#[cfg(test)]
pub(crate) use daemon_list::{mcp_notices, memory_notices, skills_notices};
pub(super) use login::PendingLogin;
pub(super) use models::PendingModelList;
pub(super) use stored::PendingStoredRead;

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
    telemetry: Option<koteli_shared::context::LlmCallTelemetry>,
    token_usage: u64,
    method: String,
    /// The daemon compacted its stored copy, replacing this many messages
    /// from the start; `None` when the TUI summarized locally.
    daemon_split: Option<usize>,
}

impl App {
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

    pub(super) fn notify_focused_chat(&mut self, message: impl Into<String>) {
        let message = message.into();
        if let Some(chat) = self.chat_model_mut() {
            chat.notify_warn(message);
        }
    }
}

#[cfg(test)]
mod queue_tests;
#[cfg(test)]
mod restore_probe;

#[cfg(test)]
mod tests {
    use super::live::{failed_request_already_held, should_attach_live_observation};
    use super::*;
    use koteli_protocol::ChatSessionStatus;

    #[tokio::test]
    async fn monitor_skips_tabs_with_pending_compaction() {
        use async_trait::async_trait;
        use koteli_core::chat::{ChatBackend, ChatConfig, ChatResponse};
        use koteli_core::tool::ToolDef;
        use koteli_protocol::DaemonEndpoint;
        use std::sync::Arc;

        struct NoopBackend;
        #[async_trait]
        impl ChatBackend for NoopBackend {
            async fn chat(
                &self,
                _messages: &[koteli_core::tool::ChatMessage],
                _system_prompt: Option<&str>,
                _tools: &[ToolDef],
            ) -> Result<ChatResponse, koteli_core::chat::ChatFailure> {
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
            std::env::temp_dir().join(format!("koteli-monitor-compact-{}", uuid::Uuid::now_v7()));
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
        use koteli_core::tool::ChatMessage;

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
        use koteli_core::tool::ChatMessage;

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

    fn sync_job_for_title(
        title: Option<&str>,
        retry: Option<Vec<koteli_core::tool::ChatMessage>>,
    ) -> ChatSyncJob {
        ChatSyncJob {
            tab_id: 1,
            session_id: None,
            has_token_update: false,
            has_telemetry_update: false,
            agent: "Ask".into(),
            model: "test-model".into(),
            title: title.map(str::to_string),
            token_usage: 0,
            pending: Vec::new(),
            pending_footers: Vec::new(),
            pending_retry: retry,
            pending_retry_allowed: true,
            has_retry_update: false,
            telemetry: None,
            model_choice: Default::default(),
        }
    }

    #[test]
    fn session_title_prefers_queued_prompt_then_staged_retry() {
        use koteli_core::tool::ChatMessage;

        let job = sync_job_for_title(Some("queued prompt"), None);
        assert_eq!(session_title_for_job(&job), "queued prompt");

        let job = sync_job_for_title(
            Some(" \n\t "),
            Some(vec![ChatMessage::user("staged retry prompt")]),
        );
        assert_eq!(session_title_for_job(&job), "staged retry prompt");

        let job = sync_job_for_title(None, Some(vec![ChatMessage::user("first retry")]));
        assert_eq!(session_title_for_job(&job), "first retry");
    }

    #[test]
    fn session_title_falls_back_to_untitled_without_direct_request() {
        use koteli_core::tool::ChatMessage;

        let job = sync_job_for_title(Some(" \n\t "), None);
        assert!(session_title_for_job(&job).is_empty());

        let job = sync_job_for_title(
            None,
            Some(vec![ChatMessage::untrusted_user(
                "file contents",
                "repository_file:README.md",
            )]),
        );
        assert!(
            session_title_for_job(&job).is_empty(),
            "attachment-only retries must not title the session"
        );
    }

    #[test]
    fn interrupt_focused_chat_is_noop_without_busy_turn() {
        let mut app = super::super::App::new_disconnected();
        // Fresh start page: idle tab, nothing to interrupt.
        assert!(!app.interrupt_focused_chat());
        // No workspace at all: still a clean no-op.
        app.chat.workspace = None;
        assert!(!app.interrupt_focused_chat());
    }
}
