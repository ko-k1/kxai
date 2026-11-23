//! `conversation.*`: the conversations the daemon keeps (ADR-0015).

use koteli_protocol::{
    ChatAgentStartParams, ChatFailedTurn, ChatSessionStartResult, ConversationCreateParams,
    ConversationDeletedResult, ConversationGetParams, ConversationGetResult,
    ConversationListResult, ConversationOutcome, ConversationRenameParams, ConversationSendParams,
    ConversationSummary, UnattendedMode,
};
use tracing::warn;

use super::conversations::{ConversationError, TurnRecorder, TurnStart, valid_id};
use super::{ChatService, ChatSessionError, TurnSource};

/// Run a store operation on the blocking pool: it reads and writes files.
async fn blocking<T: Send + 'static>(
    operation: impl FnOnce() -> Result<T, ConversationError> + Send + 'static,
) -> Result<T, ConversationError> {
    tokio::task::spawn_blocking(operation)
        .await
        .map_err(|error| ConversationError::Task(error.to_string()))?
}

impl ChatService {
    /// Store a new, empty conversation.
    pub async fn create_conversation(
        &self,
        params: ConversationCreateParams,
    ) -> Result<ConversationSummary, ConversationError> {
        let store = self.conversations.clone();
        blocking(move || {
            let record = store.create(params.title, params.unattended)?;
            let (record, size) = store.load(&record.conversation_id)?;
            Ok(record.summary(size))
        })
        .await
    }

    /// Every stored conversation, most recently updated first.
    pub async fn list_conversations(&self) -> Result<ConversationListResult, ConversationError> {
        let store = self.conversations.clone();
        let mut listed = blocking(move || store.list()).await?;
        // WHY from the live session, not the record: a waiting prompt does
        // not survive the daemon, so it is never stored.
        for summary in &mut listed.conversations {
            summary.awaiting = self.awaiting_prompt(&summary.conversation_id).await;
        }
        Ok(listed)
    }

    /// The prompt `conversation_id`'s running turn waits on, if any.
    async fn awaiting_prompt(&self, conversation_id: &str) -> Option<String> {
        let session_id = self
            .conversation_sessions
            .lock()
            .await
            .get(conversation_id)
            .cloned()?;
        let session = self.sessions.lock().await.get(&session_id)?.session.clone();
        if session.status() != koteli_protocol::ChatSessionStatus::Running {
            return None;
        }
        session.awaiting()
    }

    /// One page of a stored conversation.
    pub async fn get_conversation(
        &self,
        params: ConversationGetParams,
    ) -> Result<ConversationGetResult, ConversationError> {
        let store = self.conversations.clone();
        blocking(move || store.page(&params.conversation_id, params.offset, params.limit)).await
    }

    pub async fn rename_conversation(
        &self,
        params: ConversationRenameParams,
    ) -> Result<ConversationSummary, ConversationError> {
        let store = self.conversations.clone();
        blocking(move || {
            store.rename(&params.conversation_id, params.title)?;
            let (record, size) = store.load(&params.conversation_id)?;
            Ok(record.summary(size))
        })
        .await
    }

    /// Delete a stored conversation; refused while one of its turns runs.
    pub async fn delete_conversation(
        &self,
        conversation_id: String,
    ) -> Result<ConversationDeletedResult, ConversationError> {
        // WHY under the binding lock: a turn starting at the same moment
        // would otherwise record into a conversation just deleted.
        let bindings = self.conversation_sessions.lock().await;
        if let Some(current) = bindings.get(&conversation_id)
            && self.agent_turn_running(current).await
        {
            return Err(ConversationError::TurnInProgress {
                id: conversation_id,
            });
        }
        let store = self.conversations.clone();
        let deleted = blocking(move || store.delete(&conversation_id)).await?;
        drop(bindings);
        Ok(ConversationDeletedResult { deleted })
    }

    /// Run a turn on a stored conversation with only its new messages; the
    /// daemon supplies the history (ADR-0015 Decision 2).
    pub async fn send_to_conversation(
        &self,
        params: ConversationSendParams,
    ) -> Result<ChatSessionStartResult, ChatSessionError> {
        let store = self.conversations.clone();
        let id = params.conversation_id.clone();
        let (record, _) = blocking(move || store.load(&id)).await?;
        let retry = if params.retry {
            match &record.failed_turn {
                Some(turn) if record.retry_available() => Some(turn.clone()),
                _ => {
                    return Err(ConversationError::NoRetry {
                        id: params.conversation_id,
                    }
                    .into());
                }
            }
        } else if params.messages.is_empty() {
            return Err(ChatSessionError::Provider(
                koteli_protocol::ChatFailure::invalid(
                    "a send needs messages, or `retry` to replay the stored turn".to_owned(),
                ),
            ));
        } else {
            None
        };
        let start = ChatAgentStartParams {
            conversation_id: params.conversation_id,
            root: params.root,
            history: record.messages,
            messages: params.messages,
            retry,
            previous_manifest: record.previous_manifest,
            // WHY the stored choices as the fallback: a client continuing a
            // conversation it did not start should get the same model.
            profile: params.profile.or(record.profile),
            model_profile: params.model_profile.or(record.model_profile),
            reasoning_effort: params.reasoning_effort.or(record.reasoning_effort),
            system_prompt: params.system_prompt,
            allow_destructive: params.allow_destructive,
            interactive_input: params.interactive_input,
        };
        self.start_turn(
            start,
            TurnSource::Stored {
                revision: record.revision,
                unattended: params.unattended,
            },
        )
        .await
    }

    /// Record that a turn starts, and return what stores its end.
    ///
    /// An import whose conversation cannot be stored (an id that cannot
    /// name a file, a record a newer daemon wrote) still runs, unrecorded,
    /// as it did before the daemon kept conversations; a send cannot.
    pub(super) async fn begin_recording(
        &self,
        params: &ChatAgentStartParams,
        source: TurnSource,
    ) -> Result<(Option<TurnRecorder>, Option<UnattendedMode>), ChatSessionError> {
        let history_len = u64::try_from(params.history.len()).unwrap_or(u64::MAX);
        // WHY the turn as its own replay: a cancel or a daemon stop leaves
        // the conversation before the turn, and this is how to rerun it.
        let pending = params.retry.clone().unwrap_or_else(|| ChatFailedTurn {
            prepared: params.messages.clone(),
            turn_start: history_len,
            checkpoint_len: history_len,
            retry_allowed: true,
        });
        let (import, expected_revision, unattended) = match source {
            TurnSource::Import => (Some(params.history.clone()), None, None),
            TurnSource::Stored {
                revision,
                unattended,
            } => (None, Some(revision), unattended),
        };
        let importing = import.is_some();
        if importing && !valid_id(&params.conversation_id) {
            warn!(
                conversation = %params.conversation_id,
                "the conversation id cannot name a stored record; the turn runs unrecorded"
            );
            return Ok((None, None));
        }
        let start = TurnStart {
            conversation_id: params.conversation_id.clone(),
            import,
            expected_revision,
            pending,
            profile: params.profile.clone(),
            model_profile: params.model_profile.clone(),
            reasoning_effort: params.reasoning_effort,
            unattended,
        };
        let store = self.conversations.clone();
        match blocking(move || store.begin_turn(start)).await {
            // WHY the stored mode: a conversation keeps the one it chose,
            // whichever client starts its next turn.
            Ok(record) => Ok((
                Some(TurnRecorder {
                    store: self.conversations.clone(),
                    conversation_id: params.conversation_id.clone(),
                }),
                record.unattended,
            )),
            Err(error) if importing => {
                warn!(
                    conversation = %params.conversation_id,
                    %error,
                    "could not store the imported conversation; the turn runs unrecorded"
                );
                Ok((None, None))
            }
            Err(error) => Err(error.into()),
        }
    }

    /// Store an interrupted turn as `cancelled`, keeping its replay.
    pub(super) async fn settle_cancelled(&self, conversation_id: &str) {
        if !valid_id(conversation_id) {
            return;
        }
        let store = self.conversations.clone();
        let id = conversation_id.to_owned();
        if let Err(error) =
            blocking(move || store.settle_running(&id, ConversationOutcome::Cancelled)).await
        {
            warn!(conversation = %conversation_id, %error, "could not store the cancelled turn");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use koteli_protocol::{ChatAgentEvent, ChatMessage, ChatRole, ChatSessionDelta};
    use tokio::sync::mpsc;

    use super::super::{SessionEntry, agent_turn_request, session::ChatSession};
    use super::*;

    /// A daemon over `project` whose state lives in `home`, as a restarted
    /// daemon finds it again.
    async fn daemon(project: &Path, home: &Path) -> crate::daemon::DaemonRuntime {
        let mut config = crate::daemon::resolve_daemon_config(
            crate::daemon::DaemonConfigOverrides::default(),
            crate::daemon::DaemonFileConfig::default(),
            project.to_path_buf(),
        )
        .unwrap();
        config.execution_home = Some(home.to_path_buf());
        crate::daemon::bootstrap_daemon_runtime(&config)
            .await
            .unwrap()
    }

    fn send(conversation_id: &str, root: &Path, text: &str) -> ConversationSendParams {
        ConversationSendParams {
            conversation_id: conversation_id.into(),
            root: root.to_string_lossy().into_owned(),
            messages: vec![ChatMessage::user(text)],
            ..ConversationSendParams::default()
        }
    }

    /// Wait for a turn to end; return what it streamed.
    async fn finished(chat: &ChatService, session_id: &str) -> Vec<ChatAgentEvent> {
        let (output, mut deltas) = mpsc::channel::<ChatSessionDelta>(1024);
        let attached = tokio::time::timeout(
            Duration::from_secs(10),
            chat.attach_session(session_id, 0, output),
        )
        .await
        .expect("the turn ends");
        assert!(attached.is_ok(), "{attached:?}");
        let mut events = Vec::new();
        while let Ok(delta) = deltas.try_recv() {
            if let Some(event) = delta.event {
                events.push(*event);
            }
        }
        events
    }

    fn roles(messages: &[ChatMessage]) -> Vec<ChatRole> {
        messages.iter().map(|message| message.role).collect()
    }

    #[tokio::test]
    async fn a_send_carries_only_the_new_message_and_the_daemon_keeps_the_rest() {
        let project = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let runtime = daemon(project.path(), home.path()).await;
        let application = runtime.application();
        let chat = application.chat();
        let created = chat
            .create_conversation(ConversationCreateParams::default())
            .await
            .unwrap();
        let id = created.conversation_id.clone();

        let first = chat
            .send_to_conversation(send(&id, project.path(), "first question"))
            .await
            .unwrap();
        let streamed = finished(chat, &first.session_id).await;
        // The transcript still reaches clients that keep their own copy.
        assert!(
            streamed
                .iter()
                .any(|event| matches!(event, ChatAgentEvent::Transcript { .. }))
        );
        let second = chat
            .send_to_conversation(send(&id, project.path(), "second question"))
            .await
            .unwrap();
        finished(chat, &second.session_id).await;

        let stored = chat
            .get_conversation(ConversationGetParams {
                conversation_id: id.clone(),
                offset: 0,
                limit: None,
            })
            .await
            .unwrap();
        let users: Vec<_> = stored
            .messages
            .iter()
            .filter(|message| message.role == ChatRole::User)
            .map(|message| message.content.as_str())
            .collect();
        assert_eq!(users, ["first question", "second question"]);
        assert_eq!(roles(&stored.messages).last(), Some(&ChatRole::Assistant));
        assert_eq!(
            stored.summary.last_outcome,
            Some(ConversationOutcome::Completed)
        );
        assert_eq!(stored.summary.title.as_deref(), Some("first question"));

        runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn a_conversation_survives_a_daemon_restart() {
        let project = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let first = daemon(project.path(), home.path()).await;
        let application = first.application();
        let chat = application.chat();
        let created = chat
            .create_conversation(ConversationCreateParams::default())
            .await
            .unwrap();
        let turn = chat
            .send_to_conversation(send(&created.conversation_id, project.path(), "remember"))
            .await
            .unwrap();
        finished(chat, &turn.session_id).await;
        first.shutdown().await.unwrap();

        let second = daemon(project.path(), home.path()).await;
        let application = second.application();
        let chat = application.chat();
        let listed = chat.list_conversations().await.unwrap();

        assert_eq!(listed.conversations.len(), 1, "{listed:?}");
        let summary = &listed.conversations[0];
        assert_eq!(summary.conversation_id, created.conversation_id);
        assert_eq!(summary.message_count, 2);
        // The restarted daemon continues it without any history sent.
        let next = chat
            .send_to_conversation(send(&created.conversation_id, project.path(), "again"))
            .await
            .unwrap();
        finished(chat, &next.session_id).await;
        let stored = chat
            .get_conversation(ConversationGetParams {
                conversation_id: created.conversation_id.clone(),
                offset: 0,
                limit: None,
            })
            .await
            .unwrap();
        assert_eq!(stored.messages.len(), 4);
        assert_eq!(stored.messages[0].content, "remember");

        second.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn a_transcript_carrying_start_imports_the_conversation() {
        let project = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let runtime = daemon(project.path(), home.path()).await;
        let application = runtime.application();
        let chat = application.chat();
        let mut params = super::super::tests::start_params(project.path());
        params.conversation_id = "held-by-an-old-client".into();
        params.history = vec![
            ChatMessage::user("from the client's disk"),
            ChatMessage::assistant("an earlier answer"),
        ];

        let turn = chat.start_agent_turn(params).await.unwrap();
        finished(chat, &turn.session_id).await;

        let stored = chat
            .get_conversation(ConversationGetParams {
                conversation_id: "held-by-an-old-client".into(),
                offset: 0,
                limit: None,
            })
            .await
            .unwrap();
        assert_eq!(stored.messages[0].content, "from the client's disk");
        assert_eq!(stored.messages[2].content, "hello");
        assert_eq!(stored.messages.len(), 4);

        // An id that cannot name a file still runs, unrecorded, as before.
        let mut unnamed = super::super::tests::start_params(project.path());
        unnamed.conversation_id = "../outside".into();
        let turn = chat.start_agent_turn(unnamed).await.unwrap();
        finished(chat, &turn.session_id).await;
        assert_eq!(
            chat.list_conversations().await.unwrap().conversations.len(),
            1
        );

        runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn sends_the_store_cannot_serve_are_refused_by_name() {
        let project = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let runtime = daemon(project.path(), home.path()).await;
        let application = runtime.application();
        let chat = application.chat();
        let created = chat
            .create_conversation(ConversationCreateParams::default())
            .await
            .unwrap();

        let unknown = chat
            .send_to_conversation(send("never-created", project.path(), "hi"))
            .await;
        let mut retry = send(&created.conversation_id, project.path(), "");
        retry.messages.clear();
        retry.retry = true;
        let no_retry = chat.send_to_conversation(retry.clone()).await;
        retry.retry = false;
        let empty = chat.send_to_conversation(retry).await;

        assert!(
            matches!(
                unknown,
                Err(ChatSessionError::Conversation(ConversationError::NotFound(
                    _
                )))
            ),
            "{unknown:?}"
        );
        assert!(
            matches!(
                no_retry,
                Err(ChatSessionError::Conversation(
                    ConversationError::NoRetry { .. }
                ))
            ),
            "{no_retry:?}"
        );
        assert!(
            matches!(empty, Err(ChatSessionError::Provider(_))),
            "{empty:?}"
        );

        runtime.shutdown().await.unwrap();
    }

    /// A running turn's waiting prompt is listed; the stored mode is the
    /// one the next turn runs in.
    #[tokio::test]
    async fn the_list_names_the_prompt_a_running_turn_waits_on() {
        let project = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let runtime = daemon(project.path(), home.path()).await;
        let application = runtime.application();
        let chat = application.chat();
        let created = chat
            .create_conversation(ConversationCreateParams {
                title: None,
                unattended: Some(UnattendedMode::Automate),
            })
            .await
            .unwrap();
        let id = created.conversation_id.clone();
        let mut params = super::super::tests::start_params(project.path());
        params.conversation_id = id.clone();
        params.messages = vec![ChatMessage::user("long job")];
        let (_, chosen) = chat
            .begin_recording(
                &params,
                TurnSource::Stored {
                    revision: created_revision(chat, &id).await,
                    unattended: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(chosen, Some(UnattendedMode::Automate), "kept from create");
        let running = Arc::new(ChatSession::new(
            "running-turn".into(),
            agent_turn_request(&params),
        ));
        chat.sessions.lock().await.insert(
            running.id.clone(),
            SessionEntry {
                session: running.clone(),
                last_access: Instant::now(),
            },
        );
        chat.conversation_sessions
            .lock()
            .await
            .insert(id.clone(), running.id.clone());

        let idle = chat.list_conversations().await.unwrap();
        running.announce_awaiting(Some("write_file".into())).await;
        let waiting = chat.list_conversations().await.unwrap();
        running.announce_awaiting(None).await;
        let answered = chat.list_conversations().await.unwrap();

        let awaiting = |listed: &ConversationListResult| {
            listed
                .conversations
                .iter()
                .find(|summary| summary.conversation_id == id)
                .unwrap()
                .awaiting
                .clone()
        };
        assert_eq!(awaiting(&idle), None);
        assert_eq!(awaiting(&waiting).as_deref(), Some("write_file"));
        assert_eq!(awaiting(&answered), None);
        runtime.shutdown().await.unwrap();
    }

    /// An interrupt leaves the conversation before the turn and the turn
    /// as its replay; deleting is refused until the turn is gone.
    #[tokio::test]
    async fn an_interrupted_turn_is_stored_cancelled_with_its_retry() {
        let project = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let runtime = daemon(project.path(), home.path()).await;
        let application = runtime.application();
        let chat = application.chat();
        let created = chat
            .create_conversation(ConversationCreateParams::default())
            .await
            .unwrap();
        let id = created.conversation_id.clone();
        // A turn bound and recorded as running, as `start_turn` leaves one.
        let mut params = super::super::tests::start_params(project.path());
        params.conversation_id = id.clone();
        params.messages = vec![ChatMessage::user("long job")];
        let recorder = chat
            .begin_recording(
                &params,
                TurnSource::Stored {
                    revision: created_revision(chat, &id).await,
                    unattended: None,
                },
            )
            .await
            .unwrap();
        assert!(recorder.0.is_some());
        let running = Arc::new(ChatSession::new(
            "running-turn".into(),
            agent_turn_request(&params),
        ));
        running
            .store_task(tokio::spawn(std::future::pending::<()>()))
            .await;
        chat.sessions.lock().await.insert(
            running.id.clone(),
            SessionEntry {
                session: running.clone(),
                last_access: Instant::now(),
            },
        );
        chat.conversation_sessions
            .lock()
            .await
            .insert(id.clone(), running.id.clone());

        let refused = chat.delete_conversation(id.clone()).await;
        let cancelled = chat.cancel_session(&id).await.unwrap();

        assert!(
            matches!(refused, Err(ConversationError::TurnInProgress { .. })),
            "{refused:?}"
        );
        assert!(cancelled.cancelled);
        let stored = chat
            .get_conversation(ConversationGetParams {
                conversation_id: id.clone(),
                offset: 0,
                limit: None,
            })
            .await
            .unwrap();
        assert_eq!(
            stored.summary.last_outcome,
            Some(ConversationOutcome::Cancelled)
        );
        assert!(stored.summary.retry_available);
        assert!(stored.messages.is_empty());
        assert_eq!(
            stored.failed_turn.unwrap().prepared,
            vec![ChatMessage::user("long job")]
        );
        assert_eq!(
            chat.delete_conversation(id).await.unwrap(),
            ConversationDeletedResult { deleted: true }
        );

        runtime.shutdown().await.unwrap();
    }

    async fn created_revision(chat: &ChatService, id: &str) -> u64 {
        let store = chat.conversations.clone();
        let id = id.to_owned();
        blocking(move || store.load(&id)).await.unwrap().0.revision
    }
}
