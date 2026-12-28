//! Preparing and dispatching a chat turn, including @-mention candidates.

use super::*;
use crate::model::chat::{AutoCompaction, UndoPlan};
use koteli_protocol::wording::undo;

impl App {
    /// The folder `@` names files from: the one the turn's tools work in.
    ///
    /// WHY not the project's root for all: the model reads a file by the name
    /// it was attached with, and a turn started below that root knew no file
    /// by its name from the root (I-104 S1). On a remote daemon the turn works
    /// at its project's root, which the root of the project here stands for.
    pub(in crate::app) fn mention_folder(&self) -> std::path::PathBuf {
        let turn_root = self.connection.daemon.turn_root(&self.session.current_dir);
        self.mention_project_root().join(turn_root)
    }

    /// The project whose ignore rules decide what is offered: the one the
    /// daemon serves, as for the turn's tools; until it is known, on a remote
    /// daemon, and outside its project, the nearest configured one.
    pub(in crate::app) fn mention_project_root(&self) -> std::path::PathBuf {
        let folder = Path::new(&self.session.current_dir);
        match self.connection.daemon.local_project_root() {
            Some(root) if folder.starts_with(root) => root.to_path_buf(),
            _ => resolve_project_root(folder),
        }
    }

    fn mention_context(&self) -> ProjectContext {
        ProjectContext::new(&self.mention_project_root(), &self.mention_folder())
    }

    pub fn refresh_chat_mention_candidates(&mut self) {
        let candidates = self.mention_context().mention_candidates();
        if let Some(chat) = self.chat_model_mut()
            && chat.mention_picker_active()
        {
            chat.set_mention_candidates(candidates);
        }
    }

    pub fn prepare_chat_turn(&self, input: String, mentions: &[InputMention]) -> PreparedChatTurn {
        self.mention_context().prepare_turn(input, mentions)
    }

    pub fn send_prepared_chat_turn(&mut self, turn: PreparedChatTurn) {
        let Some(tab_id) = self
            .chat
            .workspace
            .as_ref()
            .map(ChatWorkspace::focused_tab_id)
        else {
            return;
        };
        // The shown tab can always start a compaction, so it never waits.
        let _ = self.send_prepared_chat_turn_in(tab_id, turn, false);
    }

    /// Send the oldest queued message of every tab whose turn has ended:
    /// one per turn, prepared as Enter prepares it, and through the same
    /// path. Returns whether any was sent.
    ///
    /// WHY a tab waits while compacting or disconnected: the compaction
    /// sends its own held turn first, and a send would fail and lose the
    /// message.
    pub fn send_queued_messages(&mut self) -> bool {
        if !self.connection.connected {
            return false;
        }
        let Some(workspace) = self.chat.workspace.as_ref() else {
            return false;
        };
        let shown = workspace.focused_tab_id();
        // WHY skipped until shown: preparing reads every mentioned file, too
        // much to redo each frame only to wait again.
        let ready: Vec<ChatTabId> = workspace
            .tabs()
            .iter()
            .filter(|tab| {
                let chat = &tab.chat;
                !chat.agent_busy
                    && !chat.has_queued_turn()
                    && !chat.queued_messages().is_empty()
                    && !self.chat.pending_compactions.contains_key(&tab.id)
                    && (tab.id == shown || !self.chat.queue_waits_for_view.contains(&tab.id))
            })
            .map(|tab| tab.id)
            .collect();
        let mut sent = false;
        for tab_id in ready {
            let Some(message) = self
                .tab_chat_mut(tab_id)
                .and_then(ChatModel::take_next_queued)
            else {
                continue;
            };
            let turn = self.prepare_chat_turn(message.input.trim().to_string(), &message.mentions);
            match self.send_prepared_chat_turn_in(tab_id, turn, true) {
                Ok(()) => {
                    self.chat.queue_waits_for_view.remove(&tab_id);
                    sent = true;
                }
                Err(_) => {
                    self.chat.queue_waits_for_view.insert(tab_id);
                    if let Some(chat) = self.tab_chat_mut(tab_id) {
                        chat.requeue_next(message);
                    }
                }
            }
        }
        sent
    }

    /// Whether the shown tab is compacting, which holds its next turn.
    pub fn focused_chat_is_compacting(&self) -> bool {
        self.chat.workspace.as_ref().is_some_and(|workspace| {
            self.chat
                .pending_compactions
                .contains_key(&workspace.focused_tab_id())
        })
    }

    fn tab_chat(&self, tab_id: ChatTabId) -> Option<&ChatModel> {
        self.chat
            .workspace
            .as_ref()?
            .tab(tab_id)
            .map(|tab| &tab.chat)
    }

    fn tab_chat_mut(&mut self, tab_id: ChatTabId) -> Option<&mut ChatModel> {
        self.chat
            .workspace
            .as_mut()?
            .tab_mut(tab_id)
            .map(|tab| &mut tab.chat)
    }

    /// Send `turn` as `tab_id`'s next turn, or give it back when it must
    /// wait: an automatic compaction due first starts only in the shown
    /// tab. `keep_draft` leaves the composer as it is, for a queued message
    /// sent while a new one is being typed.
    fn send_prepared_chat_turn_in(
        &mut self,
        tab_id: ChatTabId,
        mut turn: PreparedChatTurn,
        keep_draft: bool,
    ) -> Result<(), PreparedChatTurn> {
        let shown = self
            .chat
            .workspace
            .as_ref()
            .is_some_and(|workspace| workspace.focused_tab_id() == tab_id);
        if let Some(pending) = self.chat.pending_compactions.get_mut(&tab_id) {
            let held = pending.queued_turn.is_none().then(|| {
                let prompt = turn.visible_prompt.clone();
                pending.queued_turn = Some(turn);
                prompt
            });
            if let Some(chat) = self.tab_chat_mut(tab_id) {
                if let Some(prompt) = held {
                    chat.hold_while_compacting(prompt);
                }
                chat.notify_info("Queued until compaction finishes.");
            }
            return Ok(());
        }

        let plan = self
            .tab_chat(tab_id)
            .map_or(AutoCompaction::NotDue, |chat| {
                chat.auto_compaction_for(&turn.messages)
            });
        match plan {
            AutoCompaction::Compact { .. } => {
                if !shown {
                    return Err(turn);
                }
                if self.start_chat_compaction(Some(turn.clone()), true) {
                    return Ok(());
                }
            }
            AutoCompaction::Unhelpful {
                fixed_tokens,
                window,
            } => {
                if let Some(chat) = self.tab_chat_mut(tab_id) {
                    chat.warn_unhelpful_auto_compaction(fixed_tokens, window);
                }
            }
            AutoCompaction::NotDue | AutoCompaction::NothingToCut => {}
        }
        // WHY before sending: the session's first turn is the one with no
        // message yet (ADR-0023 decision 5).
        let first_turn = self
            .tab_chat(tab_id)
            .is_some_and(|chat| chat.messages.is_empty());
        let sent = if let Some(chat) = self.tab_chat_mut(tab_id) {
            chat.fit_prepared_turn(&mut turn);
            if keep_draft {
                chat.send_prepared_keeping_draft(turn)
            } else {
                chat.send_prepared(turn)
            }
        } else {
            false
        };
        if sent {
            self.sync_chat_session();
            if first_turn {
                self.request_first_turn_mcp();
            }
        }
        Ok(())
    }

    /// `/undo`: take back the focused tab's last turn. The daemon restores
    /// its files first; only then does the turn leave history, so a refused
    /// undo changes nothing.
    pub fn undo_chat_turn(&mut self) {
        let Some(tab_id) = self
            .chat
            .workspace
            .as_ref()
            .map(ChatWorkspace::focused_tab_id)
        else {
            return;
        };
        if self.chat.pending_undos.contains_key(&tab_id)
            || self.chat.pending_compactions.contains_key(&tab_id)
        {
            if let Some(chat) = self.chat_model_mut() {
                chat.notify_warn("Wait for the running undo or compaction to finish.");
            }
            return;
        }
        if let Some(chat) = self.chat_model_mut()
            && !chat.agent_busy
        {
            // WHY: a reopened tab holds an unfinished turn's prompt only as
            // its retry, and `/undo` would take the turn before it.
            chat.merge_failed_prompt();
        }
        self.sync_chat_session();
        let plan = match self.chat_model().map(ChatModel::undo_plan) {
            Some(Ok(plan)) => plan,
            Some(Err(reason)) => {
                if let Some(chat) = self.chat_model_mut() {
                    chat.notify_warn(reason);
                }
                return;
            }
            None => return,
        };
        let conversation_id = self
            .chat_model()
            .and_then(|chat| chat.conversation_id().map(str::to_owned));
        let endpoint = self.connection.chat_daemon_endpoint.current();
        let remote = self.connection.remote.clone();
        let (Some(conversation_id), Some(endpoint)) = (conversation_id, endpoint) else {
            if plan.session_ids.is_empty() {
                self.finish_chat_undo(tab_id, plan.prompt_index, Ok(None));
                return;
            }
            if let Some(chat) = self.chat_model_mut() {
                chat.notify_warn(format!(
                    "{}; nothing was undone.",
                    koteli_protocol::NOT_CONNECTED
                ));
            }
            return;
        };
        let (tx, rx) = tokio::sync::oneshot::channel();
        let prompt_index = plan.prompt_index;
        let task = tokio::spawn(async move {
            let _ = tx.send(undo_in_daemon(endpoint, remote, conversation_id, plan).await);
        });
        self.chat.pending_undos.insert(
            tab_id,
            PendingUndo {
                prompt_index,
                rx,
                _task: OwnedTask::new(task),
            },
        );
        if let Some(chat) = self.chat_model_mut() {
            chat.notify_info("Undoing the last turn…");
        }
    }

    pub fn poll_chat_undos(&mut self) {
        let tab_ids: Vec<_> = self.chat.pending_undos.keys().copied().collect();
        for tab_id in tab_ids {
            let reply = match self.chat.pending_undos.get_mut(&tab_id) {
                Some(pending) => match pending.rx.try_recv() {
                    Ok(reply) => reply,
                    Err(tokio::sync::oneshot::error::TryRecvError::Empty) => continue,
                    Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                        Err("the undo stopped unexpectedly; nothing was undone".into())
                    }
                },
                None => continue,
            };
            if let Some(pending) = self.chat.pending_undos.remove(&tab_id) {
                self.finish_chat_undo(tab_id, pending.prompt_index, reply);
            }
        }
    }

    fn finish_chat_undo(&mut self, tab_id: ChatTabId, prompt_index: usize, reply: UndoReply) {
        let Some(tab) = self
            .chat
            .workspace
            .as_mut()
            .and_then(|workspace| workspace.tab_mut(tab_id))
        else {
            return;
        };
        let undone = match reply {
            Ok(undone) => undone,
            Err(reason) => {
                tab.chat.notify_warn(reason);
                return;
            }
        };
        let session_id = tab.session_id;
        let chat = &tab.chat;
        let messages = chat.messages.clone();
        let agent = chat.current_agent.name().to_string();
        let model = chat.model_name.clone();
        let usage = chat.token_usage;
        let telemetry = chat.last_telemetry.clone();
        let persisted = match session_id {
            Some(session_id) => self.session.store.persist_undo(
                session_id,
                &messages,
                prompt_index,
                &agent,
                &model,
                usage,
                telemetry,
            ),
            None => Ok(()),
        };
        let Some(chat) = self
            .chat
            .workspace
            .as_mut()
            .and_then(|workspace| workspace.tab_mut(tab_id))
            .map(|tab| &mut tab.chat)
        else {
            return;
        };
        chat.apply_undo(prompt_index);
        for notice in undo_notices(undone.as_ref()) {
            match notice {
                UndoNotice::Info(text) => chat.notify_info(text),
                UndoNotice::Warn(text) => chat.notify_warn(text),
            }
        }
        if let Err(error) = persisted {
            chat.notify_error(format!("Saving the session failed: {error}"));
        }
    }
}

/// One line `/undo` shows once it is done.
#[derive(Debug, PartialEq, Eq)]
enum UndoNotice {
    Info(String),
    Warn(String),
}

/// What `/undo` tells the user once the daemon answered, or `None` when
/// this TUI did not run the turn.
fn undo_notices(undone: Option<&koteli_protocol::ChatAgentUndoResult>) -> Vec<UndoNotice> {
    let Some(result) = undone else {
        return vec![UndoNotice::Warn(
            "Took back the last turn's messages; its file changes, if any, stay: \
             this TUI did not run it in this session."
                .into(),
        )];
    };
    // WHY the shared words (I-101 M1): `koteli-cli chat` shows the same
    // result in them.
    let mut notices = vec![UndoNotice::Info(undo::taken_back(&result.reverted))];
    if result.delegated_kept {
        notices.push(UndoNotice::Warn(undo::DELEGATED_KEPT.into()));
    }
    // WHY named (ADR-0025 Decision 3, I-098 S7): a change no snapshot held
    // must not pass for undone.
    notices.extend(
        result
            .not_taken_back
            .iter()
            .map(|note| UndoNotice::Warn(undo::not_taken_back(note))),
    );
    notices
}

/// Ask the daemon to take back the runs of `plan`, newest first, stopping at
/// the first refusal; `None` when it does not know them. `remote` names the
/// daemon when it is a stored remote.
async fn undo_in_daemon(
    endpoint: koteli_protocol::DaemonEndpoint,
    remote: Option<String>,
    conversation_id: String,
    plan: UndoPlan,
) -> UndoReply {
    let mut client = koteli_client::DaemonClient::connect_endpoint(endpoint)
        .await
        .map_err(|error| undo::refused(&error.connect_failure(remote.as_deref()), &[]))?;
    let session_ids = if plan.session_ids.is_empty() {
        runs_in_daemon(&mut client, &conversation_id, &plan)
            .await
            .map_err(|error| undo::refused(&error.to_string(), &[]))?
    } else {
        plan.session_ids
    };
    if session_ids.is_empty() {
        return Ok(None);
    }
    let mut total = koteli_protocol::ChatAgentUndoResult::default();
    for session_id in session_ids {
        match client
            .chat_agent_undo(conversation_id.clone(), session_id)
            .await
        {
            Ok(result) => {
                total.reverted.extend(result.reverted);
                total.delegated_kept |= result.delegated_kept;
                for note in result.not_taken_back {
                    if !total.not_taken_back.contains(&note) {
                        total.not_taken_back.push(note);
                    }
                }
            }
            Err(koteli_client::ClientError::Daemon {
                code: Some(koteli_protocol::ProtocolErrorCode::MethodNotFound),
                ..
            }) => return Err(undo::UNSUPPORTED.into()),
            Err(koteli_client::ClientError::Daemon {
                code: Some(koteli_protocol::ProtocolErrorCode::Conflict),
                message,
            }) => return Err(undo::refused(&message, &total.reverted)),
            Err(error) => return Err(undo::refused(&error.to_string(), &total.reverted)),
        }
    }
    total.reverted.sort();
    total.reverted.dedup();
    Ok(Some(total))
}

/// The runs that answered the request of `plan`, as the daemon stores them:
/// a tab opened again did not see them start. None when the daemon keeps no
/// such conversation, or another one than the tab shows.
async fn runs_in_daemon(
    client: &mut koteli_client::DaemonClient,
    conversation_id: &str,
    plan: &UndoPlan,
) -> Result<Vec<String>, koteli_client::ClientError> {
    let offset = plan.previous.as_ref().map_or(0, |(at, _)| *at);
    let page = client
        .session_messages(koteli_protocol::SessionMessagesParams {
            session_id: conversation_id.to_owned(),
            offset: u64::try_from(offset).unwrap_or(u64::MAX),
            limit: Some(1),
        })
        .await;
    let page = match page {
        Ok(page) => page,
        Err(koteli_client::ClientError::Daemon {
            code:
                Some(
                    koteli_protocol::ProtocolErrorCode::NotFound
                    | koteli_protocol::ProtocolErrorCode::MethodNotFound,
                ),
            ..
        }) => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let same = plan.previous.as_ref().is_none_or(|(_, request)| {
        page.messages
            .first()
            .is_some_and(|kept| kept.content == *request)
    });
    Ok(if same {
        plan.runs_among(&page.turns, page.summary.message_count)
    } else {
        Vec::new()
    })
}

#[cfg(test)]
mod undo_notice_tests {
    use super::{UndoNotice, undo_in_daemon, undo_notices};
    use crate::model::chat::UndoPlan;

    /// I-098 S7: `/undo` warns of each change it could not take back,
    /// after its restored files; I-101 M1: in the words `koteli-cli chat`
    /// uses for the same result.
    #[test]
    fn an_undo_warns_of_what_it_could_not_take_back() {
        let result = koteli_protocol::ChatAgentUndoResult {
            reverted: vec!["src/lib.rs".into()],
            not_taken_back: vec!["what its commands changed, as git is not on the PATH".into()],
            ..Default::default()
        };
        assert_eq!(
            undo_notices(Some(&result)),
            [
                UndoNotice::Info("Took back the last turn and restored src/lib.rs.".into()),
                UndoNotice::Warn(
                    "Not taken back: what its commands changed, as git is not on the PATH.".into()
                ),
            ]
        );
        let delegated = koteli_protocol::ChatAgentUndoResult {
            delegated_kept: true,
            ..Default::default()
        };
        assert_eq!(
            undo_notices(Some(&delegated)),
            [
                UndoNotice::Info("Took back the last turn; it changed no files.".into()),
                UndoNotice::Warn("The coding task it delegated keeps its merged change.".into()),
            ]
        );
    }

    /// I-101 M1: an undo that cannot reach its daemon says so as every
    /// client words an unreachable daemon, and that nothing was undone.
    #[tokio::test]
    async fn an_undo_that_cannot_reach_its_daemon_says_so_in_the_shared_words() {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let endpoint = koteli_protocol::DaemonEndpoint::new("127.0.0.1", port);
        let plan = UndoPlan {
            prompt_index: 0,
            session_ids: vec!["s1".into()],
            previous: None,
            messages: 1,
        };
        let message = undo_in_daemon(endpoint, None, "c1".into(), plan)
            .await
            .unwrap_err();
        assert!(
            message.starts_with("Undo refused (daemon not reachable: "),
            "{message}"
        );
        assert!(message.ends_with("; nothing was undone."), "{message}");
    }

    /// T-501: a refusal is the daemon's answer, not an error of it.
    #[tokio::test]
    async fn a_refused_undo_gives_the_daemons_reason_alone() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(one_daemon(listener, Default::default()));
        let plan = UndoPlan {
            prompt_index: 0,
            session_ids: vec!["edited since".into()],
            previous: None,
            messages: 1,
        };
        let endpoint = koteli_protocol::DaemonEndpoint::loopback(port);
        let refused = undo_in_daemon(endpoint, None, "c1".into(), plan).await;
        assert_eq!(
            refused.unwrap_err(),
            "Undo refused (a.txt was changed after the turn); nothing was undone."
        );
        server.abort();
    }

    /// T-495: a tab opened again asks the daemon which runs answered the
    /// request, and takes back those; with another conversation than its own
    /// there it takes back nothing.
    #[tokio::test]
    async fn a_reopened_tab_undoes_the_run_the_daemon_names() {
        for (previous, undone) in [("first", vec!["r2".to_owned()]), ("other", Vec::new())] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let server = tokio::spawn(one_daemon(listener, asked.clone()));
            let plan = UndoPlan {
                prompt_index: 2,
                session_ids: Vec::new(),
                previous: Some((0, previous.into())),
                messages: 3,
            };

            let endpoint = koteli_protocol::DaemonEndpoint::loopback(port);
            let reply = undo_in_daemon(endpoint, None, "c1".into(), plan)
                .await
                .unwrap();

            assert_eq!(reply.is_some(), !undone.is_empty(), "{previous}");
            assert_eq!(*asked.lock().unwrap(), undone, "{previous}");
            server.abort();
        }
    }

    /// A daemon keeping "first" answered by `r1`, then a turn `r2` a stop
    /// left with nothing kept; it notes the runs it is asked to undo.
    async fn one_daemon(
        listener: tokio::net::TcpListener,
        asked: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    ) {
        use koteli_protocol::{RpcMethod, frame as transport};
        while let Ok((mut stream, _)) = listener.accept().await {
            while let Ok(Some(frame)) = transport::recv_frame(&mut stream).await {
                let request: koteli_protocol::RequestEnvelope =
                    serde_json::from_value(frame).unwrap();
                let answer = if request.method == RpcMethod::DaemonStatus.as_str() {
                    serde_json::json!({
                        "running_tasks": 0, "queued_tasks": 0, "total_events": 0, "uptime_secs": 0
                    })
                } else if request.method == RpcMethod::ChatAgentUndo.as_str() {
                    let run = request.params["session_id"].as_str().unwrap();
                    if run == "edited since" {
                        let answer = koteli_protocol::ResponseEnvelope::coded_err(
                            request.id,
                            koteli_protocol::ProtocolErrorCode::Conflict,
                            "a.txt was changed after the turn",
                        );
                        transport::send_frame(&mut stream, &answer).await.unwrap();
                        continue;
                    }
                    asked.lock().unwrap().push(run.to_owned());
                    serde_json::json!({"reverted": ["a.txt"]})
                } else {
                    assert_eq!(request.method, RpcMethod::ConversationGet.as_str());
                    serde_json::json!({
                        "summary": {
                            "conversation_id": "c1", "session_id": "c1", "created_at": "",
                            "updated_at": "", "message_count": 2, "retry_available": true,
                        },
                        "messages": [koteli_protocol::ChatMessage::user("first")],
                        "offset": 0,
                        "turns": [{"run_id": "r1", "start": 0}, {"run_id": "r2", "start": 2}],
                    })
                };
                let answer = koteli_protocol::ResponseEnvelope::ok(request.id, answer);
                transport::send_frame(&mut stream, &answer).await.unwrap();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use koteli_core::chat::{ChatBackend, ChatFailure, ChatResponse};
    use koteli_core::tool::ToolDef;

    use super::*;
    use crate::daemon::DaemonHandle;
    use crate::model::chat::MentionKind;
    use crate::model::sidebar::{SidebarAction, SidebarTab};

    struct NoopBackend;

    #[async_trait::async_trait]
    impl ChatBackend for NoopBackend {
        async fn chat(
            &self,
            _messages: &[ChatMessage],
            _system_prompt: Option<&str>,
            _tools: &[ToolDef],
        ) -> Result<ChatResponse, ChatFailure> {
            std::future::pending().await
        }
    }

    /// A project with its own configuration, whose ignore file hides
    /// `sub/private.txt`.
    fn project() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        for (path, contents) in [
            (".koteli/koteli.toml", ""),
            (".agentignore", "sub/private.txt\n"),
            ("top.txt", "top words"),
            ("sub/notes.txt", "the notes say hello"),
            ("sub/private.txt", "hidden words"),
            ("sub/deep/far.txt", "far words"),
        ] {
            let full = root.path().join(path);
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            std::fs::write(full, contents).unwrap();
        }
        root
    }

    fn app_started_in(folder: &Path) -> App {
        let mut app = App::new_disconnected();
        app.session.terminal_dir = folder.to_string_lossy().into_owned();
        app.session.current_dir = app.session.terminal_dir.clone();
        app.set_chat_model(ChatModel::new(
            std::sync::Arc::new(NoopBackend),
            Vec::new(),
            koteli_core::chat::ChatConfig::default(),
        ));
        app
    }

    /// What the `@` picker offers.
    fn offered(app: &mut App) -> Vec<String> {
        let chat = app.chat_model_mut().unwrap();
        chat.clear_input();
        assert!(chat.insert_at_cursor('@'));
        app.refresh_chat_mention_candidates();
        let chat = app.chat_model().unwrap();
        (0..chat.mention_candidate_count())
            .map(|index| chat.mention_candidate_at(index).unwrap().target.clone())
            .collect()
    }

    /// The name and the text a message sends for `target`.
    fn attached(app: &App, kind: MentionKind, target: &str) -> (String, String) {
        let mention = InputMention {
            range: 0..1,
            kind,
            target: target.into(),
            generated_separator: false,
        };
        let turn = app.prepare_chat_turn("read it".into(), &[mention]);
        let message = &turn.messages[1];
        (message.source.clone().unwrap(), message.content.clone())
    }

    /// I-104 S1: the model reads a file by the name it was attached with, so
    /// that name is the one the turn's own tools know it by.
    #[test]
    fn a_file_is_attached_by_the_name_the_turn_reads_it_by() {
        let project = project();
        let sub = project.path().join("sub");
        // (started in, what is offered, the file, its folder)
        for (folder, all, file, tree) in [
            (
                project.path(),
                vec![
                    "sub/",
                    "sub/deep/",
                    "sub/deep/far.txt",
                    "sub/notes.txt",
                    "top.txt",
                ],
                "sub/notes.txt",
                "sub/",
            ),
            (
                sub.as_path(),
                vec!["deep/", "deep/far.txt", "notes.txt"],
                "notes.txt",
                "deep/",
            ),
        ] {
            let mut app = app_started_in(folder);
            let mut names = offered(&mut app);
            names.retain(|name| !name.starts_with('.'));
            names.sort();
            assert_eq!(names, all, "{folder:?}");

            let (source, content) = attached(&app, MentionKind::File, file);
            assert_eq!(source, format!("repository_file:{file}"));
            assert!(content.contains("the notes say hello"), "{content}");
            assert!(
                folder.join(file).is_file(),
                "{file} names the file from {folder:?}, where the turn works"
            );

            let (source, content) = attached(&app, MentionKind::Folder, tree);
            assert_eq!(source, format!("repository_directory:{tree}"));
            assert!(content.contains("far.txt"), "{content}");
        }
    }

    /// The project's own ignore file still decides, wherever below its root
    /// the TUI was started.
    #[test]
    fn a_file_the_project_hides_is_not_attached_from_below_its_root() {
        let project = project();
        let mut app = app_started_in(&project.path().join("sub"));

        assert!(
            !offered(&mut app)
                .iter()
                .any(|name| name.contains("private"))
        );
        for target in ["private.txt", "../sub/private.txt", "../top.txt"] {
            let (_, content) = attached(&app, MentionKind::File, target);
            assert!(content.contains("unavailable file"), "{target}: {content}");
        }
    }

    /// I-104 S2: in a project with no configuration of its own, the rules
    /// are those of the project the daemon serves, as for the turn's tools.
    #[test]
    fn a_file_the_daemons_project_hides_is_not_attached() {
        let project = project();
        std::fs::remove_dir_all(project.path().join(".koteli")).unwrap();
        let mut app = app_started_in(&project.path().join("sub"));
        app.connection.daemon = DaemonHandle::disconnected_from(project.path());

        assert_eq!(offered(&mut app), ["deep/", "deep/far.txt", "notes.txt"]);
        let (_, content) = attached(&app, MentionKind::File, "private.txt");
        assert!(content.contains("unavailable file"), "{content}");

        // A daemon of another project says nothing of this folder.
        let other = tempfile::tempdir().unwrap();
        app.connection.daemon = DaemonHandle::disconnected_from(other.path());
        assert!(offered(&mut app).contains(&"private.txt".to_string()));
    }

    /// The sidebar lists what `@` offers.
    #[test]
    fn the_sidebar_hides_what_the_project_hides() {
        let project = project();
        let mut app = app_started_in(&project.path().join("sub"));
        app.run_sidebar_action(SidebarAction::Load(SidebarTab::Files));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while app.sidebar.model.is_loading() {
            app.poll_sidebar();
            assert!(std::time::Instant::now() < deadline, "sidebar never loaded");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let listed = format!("{:?}", app.sidebar.model.files);
        assert!(listed.contains("notes.txt"), "{listed}");
        assert!(!listed.contains("private.txt"), "{listed}");
    }

    /// A remote daemon runs the turn at its project's root, so the names
    /// start from the root of the project here.
    #[test]
    fn a_remote_daemons_turn_gets_names_from_the_projects_root() {
        let project = project();
        let mut app = app_started_in(&project.path().join("sub"));
        app.connection.daemon = DaemonHandle::disconnected_remote();

        assert!(offered(&mut app).contains(&"sub/notes.txt".to_string()));
        let (source, content) = attached(&app, MentionKind::File, "sub/notes.txt");
        assert_eq!(source, "repository_file:sub/notes.txt");
        assert!(content.contains("the notes say hello"), "{content}");
    }

    #[test]
    fn the_sidebar_attaches_a_file_by_the_same_name() {
        let project = project();
        for (remote, name) in [(false, "notes.txt"), (true, "sub/notes.txt")] {
            let mut app = app_started_in(&project.path().join("sub"));
            if remote {
                app.connection.daemon = DaemonHandle::disconnected_remote();
            }
            app.run_sidebar_action(SidebarAction::Mention {
                target: "notes.txt".into(),
                is_directory: false,
            });
            let picked = app.chat_model().unwrap().completed_mentions();
            assert_eq!(picked.len(), 1);
            assert_eq!(picked[0].target, name, "remote: {remote}");
        }
    }
}
