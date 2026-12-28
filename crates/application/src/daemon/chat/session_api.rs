//! `conversation.*`: the conversations the daemon keeps (ADR-0015).

use std::collections::BTreeMap;
use std::sync::Arc;

use koteli_protocol::{
    ChatAgentStartParams, ChatFailedTurn, ChatSessionStartResult, SessionCompactParams,
    SessionCompactResult, SessionCreateParams, SessionDeletedResult, SessionForkParams,
    SessionListResult, SessionMessagesParams, SessionMessagesResult, SessionOutcome,
    SessionPermissionsParams, SessionRenameParams, SessionSendParams, SessionSummary,
    UnattendedMode,
};
use tracing::warn;

use super::session_store::{SessionError, SessionRecord, TurnRecorder, TurnStart, valid_id};
use super::{COMPACTOR_PROFILE, ChatService, ChatSessionError, TurnSource, unfinished};

/// What the stored conversation gives the turn that starts on it.
pub(super) struct Recording {
    /// Stores the turn's progress and end; `None` for a turn that runs
    /// unrecorded.
    pub recorder: Option<TurnRecorder>,
    pub unattended: Option<UnattendedMode>,
    /// The session's turns run destructive tools unasked.
    pub destructive_allowed: bool,
    /// The file versions its earlier turns saw.
    pub seen_files: BTreeMap<String, String>,
}

impl Recording {
    /// For a turn that runs unrecorded, in the mode it asked for.
    fn none(unattended: Option<UnattendedMode>) -> Self {
        Self {
            recorder: None,
            unattended,
            destructive_allowed: false,
            seen_files: BTreeMap::new(),
        }
    }
}

/// Run a store operation on the blocking pool: it reads and writes files.
pub(super) async fn blocking<T: Send + 'static>(
    operation: impl FnOnce() -> Result<T, SessionError> + Send + 'static,
) -> Result<T, SessionError> {
    tokio::task::spawn_blocking(operation)
        .await
        .map_err(|error| SessionError::Task(error.to_string()))?
}

impl ChatService {
    /// Store a new, empty conversation.
    pub async fn create_conversation(
        &self,
        params: SessionCreateParams,
    ) -> Result<SessionSummary, SessionError> {
        let store = self.conversations.clone();
        blocking(move || {
            let record = store.create(params.title, params.unattended)?;
            let (record, size) = store.load(&record.session_id)?;
            Ok(record.summary(size))
        })
        .await
    }

    /// Copy a stored session into a new one (`session.fork`, ADR-0022
    /// Decision 3), which the client then sends its first turn to.
    ///
    /// WHY not refused while the source's turn runs: the copy takes the
    /// conversation before that turn, and the turn goes on untouched.
    pub async fn fork_conversation(
        &self,
        params: SessionForkParams,
    ) -> Result<SessionSummary, SessionError> {
        let store = self.conversations.clone();
        blocking(move || {
            let record = store.fork(&params.session_id, params.title)?;
            let (record, size) = store.load(&record.session_id)?;
            Ok(record.summary(size))
        })
        .await
    }

    /// Every stored conversation, most recently updated first.
    pub async fn list_conversations(&self) -> Result<SessionListResult, SessionError> {
        let store = self.conversations.clone();
        let mut listed = blocking(move || store.list()).await?;
        // WHY from the live session, not the record: a waiting prompt does
        // not survive the daemon, so it is never stored.
        for summary in &mut listed.sessions {
            summary.awaiting = self.awaiting_prompt(&summary.session_id).await;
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
        params: SessionMessagesParams,
    ) -> Result<SessionMessagesResult, SessionError> {
        let store = self.conversations.clone();
        blocking(move || store.page(&params.session_id, params.offset, params.limit)).await
    }

    pub async fn rename_conversation(
        &self,
        params: SessionRenameParams,
    ) -> Result<SessionSummary, SessionError> {
        let store = self.conversations.clone();
        blocking(move || {
            store.rename(&params.session_id, params.title)?;
            let (record, size) = store.load(&params.session_id)?;
            Ok(record.summary(size))
        })
        .await
    }

    /// Set or revoke the session's standing permissions; the next turn
    /// starts with them.
    ///
    /// WHY not refused while a turn runs: that turn keeps what it started
    /// with (its loop holds its own allow), and a revoke must still reach
    /// every turn after it.
    pub async fn set_conversation_permissions(
        &self,
        params: SessionPermissionsParams,
    ) -> Result<SessionSummary, SessionError> {
        let store = self.conversations.clone();
        blocking(move || {
            store.set_destructive_allowed(&params.session_id, params.destructive_allowed)?;
            let (record, size) = store.load(&params.session_id)?;
            Ok(record.summary(size))
        })
        .await
    }

    /// Delete a stored conversation; refused while one of its turns runs.
    pub async fn delete_conversation(
        &self,
        conversation_id: String,
    ) -> Result<SessionDeletedResult, SessionError> {
        // WHY under the binding lock: a turn starting at the same moment
        // would otherwise record into a conversation just deleted.
        let bindings = self.conversation_sessions.lock().await;
        if let Some(current) = bindings.get(&conversation_id)
            && self.agent_turn_running(current).await
        {
            return Err(SessionError::TurnInProgress {
                id: conversation_id,
            });
        }
        let store = self.conversations.clone();
        let deleted = blocking(move || store.delete(&conversation_id)).await?;
        drop(bindings);
        Ok(SessionDeletedResult { deleted })
    }

    /// The model that summarizes `record`: the `compactor` profile's, else
    /// the session's own.
    ///
    /// WHY its own: the profile is commented out in the `agents.toml` koteli
    /// writes, so by default no model was asked, and a compaction kept the
    /// first 160 characters of each message (T-506).
    async fn compactor(
        &self,
        record: &SessionRecord,
    ) -> Result<Arc<dyn koteli_core::chat::ChatBackend>, koteli_core::chat::ChatFailure> {
        if self.behaviors.profiles().contains_key(COMPACTOR_PROFILE) {
            return self.backend(Some(COMPACTOR_PROFILE)).await;
        }
        self.session_backend(record)
            .await
            .map_err(|error| koteli_core::chat::ChatFailure::invalid(error.to_string()))
    }

    /// Summarize a stored conversation's older turns into one message, cut
    /// between whole turns as the caller's target asks.
    ///
    /// A failed or useless model summary falls back to one built from the
    /// messages; when neither shrinks the conversation, nothing is written
    /// and `reason` says why.
    pub async fn compact_conversation(
        &self,
        params: SessionCompactParams,
    ) -> Result<SessionCompactResult, SessionError> {
        use crate::compaction::{
            accepts_summary, estimate_messages_tokens, llm_extract::extract_session_summary,
            local_structured_summary, summary_output_limit, whole_turn_split,
        };
        use crate::protocol_conversion::{chat_message_from_core, chat_message_to_core};

        let id = params.session_id.clone();
        {
            let bindings = self.conversation_sessions.lock().await;
            if let Some(current) = bindings.get(&id)
                && self.agent_turn_running(current).await
            {
                return Err(SessionError::TurnInProgress { id });
            }
        }
        let store = self.conversations.clone();
        let read_id = id.clone();
        let (record, size) = blocking(move || store.load(&read_id)).await?;
        if params.expected_message_count.is_some_and(|expected| {
            expected != u64::try_from(record.messages.len()).unwrap_or(u64::MAX)
        }) {
            return Err(SessionError::Changed { id });
        }
        let nothing = |summary: SessionSummary, reason: &str| SessionCompactResult {
            summary,
            removed_messages: 0,
            summary_text: None,
            method: None,
            reason: Some(reason.to_owned()),
            token_usage: 0,
            telemetry: None,
        };
        let messages: Vec<_> = record
            .messages
            .iter()
            .cloned()
            .map(chat_message_to_core)
            .collect();
        let Some(split) = whole_turn_split(&messages, params.target_tokens) else {
            return Ok(nothing(
                record.summary(size),
                "nothing to compact at this target",
            ));
        };
        let removed = &messages[..split];
        let removed_tokens = estimate_messages_tokens(removed);
        // WHY left out: an ephemeral exchange named nothing of the project,
        // and the summary is what every later turn reads (I-074 S3).
        let summarized =
            super::scopes::without_ephemeral(removed, |message| message.scope.as_deref());
        let summarized = summarized.as_slice();
        let max_output_tokens = summary_output_limit(params.context_window);
        let response = match self.compactor(&record).await {
            Ok(backend) => {
                extract_session_summary(summarized, &*backend, params.context_window).await
            }
            Err(failure) => Err(failure),
        };
        let (candidate, telemetry, token_usage, mut method) = match response {
            Ok(response) => (
                response.content,
                response.telemetry,
                response.token_usage,
                "llm",
            ),
            Err(failure) => {
                warn!(conversation = %id, %failure, "the compactor failed; summarizing locally");
                (String::new(), None, 0, "local_fallback")
            }
        };
        let summary = if accepts_summary(&candidate, removed_tokens) {
            candidate
        } else {
            method = "local_fallback";
            let fallback = local_structured_summary(summarized, max_output_tokens);
            if !accepts_summary(&fallback, removed_tokens) {
                let mut result = nothing(
                    record.summary(size),
                    "compaction did not shrink the removed context",
                );
                result.token_usage = token_usage;
                result.telemetry = telemetry;
                return Ok(result);
            }
            fallback
        };
        let store = self.conversations.clone();
        let message =
            chat_message_from_core(koteli_core::tool::ChatMessage::compacted(summary.clone()));
        let revision = record.revision;
        let written_id = id.clone();
        let summary_after = blocking(move || {
            store.compact(&written_id, revision, split, message)?;
            let (record, size) = store.load(&written_id)?;
            Ok(record.summary(size))
        })
        .await?;
        Ok(SessionCompactResult {
            summary: summary_after,
            removed_messages: u64::try_from(split).unwrap_or(u64::MAX),
            summary_text: Some(summary),
            method: Some(method.to_owned()),
            reason: None,
            token_usage,
            telemetry,
        })
    }

    /// Run a turn on a stored conversation with only its new messages; the
    /// daemon supplies the history (ADR-0015 Decision 2).
    pub async fn send_to_conversation(
        &self,
        params: SessionSendParams,
    ) -> Result<ChatSessionStartResult, ChatSessionError> {
        self.send_to_conversation_from(params, super::IN_PROCESS)
            .await
    }

    /// [`Self::send_to_conversation`] for the connection labelled `client`.
    pub async fn send_to_conversation_from(
        &self,
        params: SessionSendParams,
        client: &str,
    ) -> Result<ChatSessionStartResult, ChatSessionError> {
        let explicit_model = params.model.is_some();
        let store = self.conversations.clone();
        let id = params.session_id.clone();
        let (record, _) = blocking(move || store.load(&id)).await?;
        let retry = if params.retry {
            match &record.failed_turn {
                Some(turn) if record.retry_available() => Some(turn.clone()),
                _ => {
                    return Err(SessionError::NoRetry {
                        id: params.session_id,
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
        let mut history = record.messages.clone();
        let carried =
            retry.is_none() && unfinished::restore(&mut history, &record, &params.messages);
        // WHY one choice: naming a model replaces a stored model profile and
        // the other way round, so a conversation never keeps two answers to
        // "who answers".
        let (model, model_profile) = match (params.model, params.model_profile) {
            (Some(model), profile) => (Some(model), profile),
            (None, Some(profile)) => (None, Some(profile)),
            (None, None) => (record.model, record.model_profile),
        };
        self.remember_model(if explicit_model {
            model.as_deref()
        } else {
            None
        });
        let start = ChatAgentStartParams {
            skill: params.skill,
            conversation_id: params.session_id,
            root: params.root,
            history,
            messages: params.messages,
            retry,
            previous_manifest: record.previous_manifest,
            // WHY the stored choices as the fallback: a client continuing a
            // conversation it did not start should get the same model.
            profile: params.profile.or(record.profile),
            model_profile,
            model,
            reasoning_effort: params.reasoning_effort.or(record.reasoning_effort),
            system_prompt: params.system_prompt,
            allow_destructive: params.allow_destructive,
            interactive_input: params.interactive_input,
            unattended: None,
        };
        self.start_turn(
            start,
            TurnSource::Stored {
                revision: record.revision,
                unattended: params.unattended,
                carried,
            },
            client,
        )
        .await
    }

    /// Record that a turn starts, and return what the stored conversation
    /// gives it, with what stores its end.
    ///
    /// An import whose conversation cannot be stored (an id that cannot
    /// name a file, a record a newer daemon wrote) still runs, unrecorded,
    /// as it did before the daemon kept conversations; a send cannot.
    pub(super) async fn begin_recording(
        &self,
        params: &ChatAgentStartParams,
        turn_id: &str,
        source: TurnSource,
    ) -> Result<Recording, ChatSessionError> {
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
            TurnSource::Import => (Some(params.history.clone()), None, params.unattended),
            // WHY stored as the turn begins: this turn may be stopped too,
            // and what it was to go on with must outlive it.
            TurnSource::Stored {
                revision,
                unattended,
                carried,
            } => (
                carried.then(|| params.history.clone()),
                Some(revision),
                unattended,
            ),
        };
        let importing = expected_revision.is_none();
        if importing && !valid_id(&params.conversation_id) {
            warn!(
                conversation = %params.conversation_id,
                "the conversation id cannot name a stored record; the turn runs unrecorded"
            );
            // WHY the asked mode still: unrecorded, the turn has no stored
            // choice, but the client asked for this one.
            return Ok(Recording::none(unattended));
        }
        let start = TurnStart {
            conversation_id: params.conversation_id.clone(),
            import,
            expected_revision,
            pending,
            profile: params.profile.clone(),
            model_profile: params.model_profile.clone(),
            model: params.model.clone(),
            reasoning_effort: params.reasoning_effort,
            unattended,
            turn_id: Some(turn_id.to_owned()),
        };
        let store = self.conversations.clone();
        match blocking(move || store.begin_turn(start)).await {
            Ok(record) => Ok(Recording {
                recorder: Some(TurnRecorder {
                    store: self.conversations.clone(),
                    session_id: params.conversation_id.clone(),
                }),
                // WHY the stored mode: a conversation keeps the one it chose,
                // whichever client starts its next turn.
                unattended: record.unattended,
                // WHY the stored allow: an "allow for this session" the
                // human gave in an earlier turn holds for this one.
                destructive_allowed: record.destructive_allowed,
                seen_files: record.seen_files,
            }),
            Err(error) if importing => {
                warn!(
                    conversation = %params.conversation_id,
                    %error,
                    "could not store the imported conversation; the turn runs unrecorded"
                );
                Ok(Recording::none(unattended))
            }
            Err(error) => Err(error.into()),
        }
    }

    /// The stored conversation `conversation_id`, if there is one to read.
    ///
    /// WHY a damaged or newer record reads as none: an import runs without
    /// one, as before; beginning its turn logs why it is not stored.
    pub(super) async fn stored_record(&self, conversation_id: &str) -> Option<SessionRecord> {
        if !valid_id(conversation_id) {
            return None;
        }
        let store = self.conversations.clone();
        let id = conversation_id.to_owned();
        let (record, _) = blocking(move || store.load(&id)).await.ok()?;
        Some(record)
    }

    /// Store an interrupted turn as `cancelled`, keeping its replay.
    pub(super) async fn settle_cancelled(&self, conversation_id: &str) {
        if !valid_id(conversation_id) {
            return;
        }
        let store = self.conversations.clone();
        let id = conversation_id.to_owned();
        if let Err(error) =
            blocking(move || store.settle_running(&id, SessionOutcome::Cancelled)).await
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
            crate::daemon::DaemonConfigOverrides {
                llm_provider: Some("mock".into()),
                ..crate::daemon::DaemonConfigOverrides::default()
            },
            crate::daemon::DaemonFileConfig::default(),
            project.to_path_buf(),
        )
        .unwrap();
        config.execution_home = Some(home.to_path_buf());
        crate::daemon::bootstrap_daemon_runtime(&config)
            .await
            .unwrap()
    }

    fn send(conversation_id: &str, root: &Path, text: &str) -> SessionSendParams {
        SessionSendParams {
            session_id: conversation_id.into(),
            root: root.to_string_lossy().into_owned(),
            messages: vec![ChatMessage::user(text)],
            ..SessionSendParams::default()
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
            .create_conversation(SessionCreateParams::default())
            .await
            .unwrap();
        let id = created.session_id.clone();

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
            .get_conversation(SessionMessagesParams {
                session_id: id.clone(),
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
        assert_eq!(stored.summary.last_outcome, Some(SessionOutcome::Completed));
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
            .create_conversation(SessionCreateParams::default())
            .await
            .unwrap();
        let turn = chat
            .send_to_conversation(send(&created.session_id, project.path(), "remember"))
            .await
            .unwrap();
        finished(chat, &turn.session_id).await;
        first.shutdown().await.unwrap();

        let second = daemon(project.path(), home.path()).await;
        let application = second.application();
        let chat = application.chat();
        let listed = chat.list_conversations().await.unwrap();

        assert_eq!(listed.sessions.len(), 1, "{listed:?}");
        let summary = &listed.sessions[0];
        assert_eq!(summary.session_id, created.session_id);
        assert_eq!(summary.message_count, 2);
        // The restarted daemon continues it without any history sent.
        let next = chat
            .send_to_conversation(send(&created.session_id, project.path(), "again"))
            .await
            .unwrap();
        finished(chat, &next.session_id).await;
        let stored = chat
            .get_conversation(SessionMessagesParams {
                session_id: created.session_id.clone(),
                offset: 0,
                limit: None,
            })
            .await
            .unwrap();
        assert_eq!(stored.messages.len(), 4);
        assert_eq!(stored.messages[0].content, "remember");

        second.shutdown().await.unwrap();
    }

    /// A conversation with one answered turn, then `asked` left unfinished:
    /// stopped, after a tool started when `after_a_tool`.
    async fn left_unfinished(
        chat: &ChatService,
        project: &Path,
        asked: &str,
        after_a_tool: bool,
    ) -> String {
        let created = chat
            .create_conversation(SessionCreateParams::default())
            .await
            .unwrap();
        let id = created.session_id;
        let first = chat
            .send_to_conversation(send(&id, project, "what is this?"))
            .await
            .unwrap();
        finished(chat, &first.session_id).await;
        let mut params = super::super::tests::start_params(project);
        params.conversation_id = id.clone();
        params.history = stored(chat, &id).await;
        params.messages = vec![ChatMessage::user(asked)];
        let source = TurnSource::Stored {
            revision: created_revision(chat, &id).await,
            unattended: None,
            carried: false,
        };
        chat.begin_recording(&params, "stopped-turn", source)
            .await
            .unwrap();
        if after_a_tool {
            chat.conversations.mark_retry_uncertain(&id).unwrap();
        }
        chat.settle_cancelled(&id).await;
        id
    }

    async fn stored(chat: &ChatService, id: &str) -> Vec<ChatMessage> {
        chat.get_conversation(SessionMessagesParams {
            session_id: id.to_owned(),
            offset: 0,
            limit: None,
        })
        .await
        .unwrap()
        .messages
    }

    /// What the user typed, and the notes the daemon added between, marked.
    fn said(messages: &[ChatMessage]) -> Vec<String> {
        messages
            .iter()
            .filter(|message| message.role == ChatRole::User)
            .map(|message| match message.is_direct_user_request() {
                true => message.content.clone(),
                false => format!("note: {}", message.content),
            })
            .collect()
    }

    /// Live on rc.2 (T-494) a request whose turn died before a tool call was
    /// left out of the next request, so "go on" built something else.
    #[tokio::test]
    async fn a_request_stopped_before_anything_was_done_stays_with_a_note() {
        let project = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let runtime = daemon(project.path(), home.path()).await;
        let application = runtime.application();
        let chat = application.chat();
        let id = left_unfinished(chat, project.path(), "add a notes field", false).await;

        let next = chat
            .send_to_conversation(send(&id, project.path(), "go on"))
            .await
            .unwrap();
        finished(chat, &next.session_id).await;

        let note = format!("note: {}", unfinished::NOTE);
        let messages = stored(chat, &id).await;
        assert_eq!(
            said(&messages),
            ["what is this?", "add a notes field", note.as_str(), "go on"]
        );
        // One that finished leaves nothing: the next message goes alone.
        let last = chat
            .send_to_conversation(send(&id, project.path(), "thanks"))
            .await
            .unwrap();
        finished(chat, &last.session_id).await;
        assert_eq!(said(&stored(chat, &id).await).len(), 5);

        runtime.shutdown().await.unwrap();
    }

    /// Live on rc.2 (T-494) the TUI, which puts a stopped request back into
    /// the history it sends, had it carried out after "just tell me ...".
    #[tokio::test]
    async fn a_client_that_put_the_stopped_request_back_gets_only_the_note() {
        let project = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let runtime = daemon(project.path(), home.path()).await;
        let application = runtime.application();
        let chat = application.chat();
        let id = left_unfinished(chat, project.path(), "raise the rate", true).await;
        let mut params = super::super::tests::start_params(project.path());
        params.conversation_id = id.clone();
        params.history = stored(chat, &id).await;
        params.history.push(ChatMessage::user("raise the rate"));
        params.messages = vec![ChatMessage::user("just tell me the total")];

        let next = chat.start_agent_turn(params).await.unwrap();
        finished(chat, &next.session_id).await;

        let note = format!("note: {}", unfinished::NOTE);
        assert_eq!(
            said(&stored(chat, &id).await),
            [
                "what is this?",
                "raise the rate",
                note.as_str(),
                "just tell me the total"
            ]
        );

        runtime.shutdown().await.unwrap();
    }

    /// A "go on" that is stopped too must not lose what it was to go on with.
    #[tokio::test]
    async fn a_second_stop_keeps_the_first_request() {
        let project = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let runtime = daemon(project.path(), home.path()).await;
        let application = runtime.application();
        let chat = application.chat();
        let id = left_unfinished(chat, project.path(), "add a notes field", false).await;
        let store = chat.conversations.clone();
        let (record, _) = store.load(&id).unwrap();
        let mut history = record.messages.clone();
        assert!(unfinished::restore(
            &mut history,
            &record,
            &[ChatMessage::user("go on")]
        ));
        let mut params = super::super::tests::start_params(project.path());
        params.conversation_id = id.clone();
        params.history = history;
        params.messages = vec![ChatMessage::user("go on")];
        let source = TurnSource::Stored {
            revision: record.revision,
            unattended: None,
            carried: true,
        };

        chat.begin_recording(&params, "second-stop", source)
            .await
            .unwrap();
        chat.settle_cancelled(&id).await;

        assert!(said(&stored(chat, &id).await).contains(&"add a notes field".to_owned()));

        runtime.shutdown().await.unwrap();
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
            .get_conversation(SessionMessagesParams {
                session_id: "held-by-an-old-client".into(),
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
        assert_eq!(chat.list_conversations().await.unwrap().sessions.len(), 1);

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
            .create_conversation(SessionCreateParams::default())
            .await
            .unwrap();

        let unknown = chat
            .send_to_conversation(send("never-created", project.path(), "hi"))
            .await;
        let mut retry = send(&created.session_id, project.path(), "");
        retry.messages.clear();
        retry.retry = true;
        let no_retry = chat.send_to_conversation(retry.clone()).await;
        retry.retry = false;
        let empty = chat.send_to_conversation(retry).await;

        assert!(
            matches!(
                unknown,
                Err(ChatSessionError::Conversation(SessionError::NotFound(_)))
            ),
            "{unknown:?}"
        );
        assert!(
            matches!(
                no_retry,
                Err(ChatSessionError::Conversation(SessionError::NoRetry { .. }))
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
            .create_conversation(SessionCreateParams {
                title: None,
                unattended: Some(UnattendedMode::Automate),
            })
            .await
            .unwrap();
        let id = created.session_id.clone();
        let mut params = super::super::tests::start_params(project.path());
        params.conversation_id = id.clone();
        params.messages = vec![ChatMessage::user("long job")];
        let recording = chat
            .begin_recording(
                &params,
                "running-turn",
                TurnSource::Stored {
                    revision: created_revision(chat, &id).await,
                    unattended: None,
                    carried: false,
                },
            )
            .await
            .unwrap();
        assert_eq!(
            recording.unattended,
            Some(UnattendedMode::Automate),
            "kept from create"
        );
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

        let awaiting = |listed: &SessionListResult| {
            listed
                .sessions
                .iter()
                .find(|summary| summary.session_id == id)
                .unwrap()
                .awaiting
                .clone()
        };
        assert_eq!(awaiting(&idle), None);
        assert_eq!(awaiting(&waiting).as_deref(), Some("write_file"));
        assert_eq!(awaiting(&answered), None);
        runtime.shutdown().await.unwrap();
    }

    /// An imported turn sets the mode it names, keeps the stored one when it
    /// names none, and runs in the named one even when it cannot be stored.
    #[tokio::test]
    async fn an_imported_turn_sets_its_unattended_mode() {
        let project = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let runtime = daemon(project.path(), home.path()).await;
        let application = runtime.application();
        let chat = application.chat();
        let id = uuid::Uuid::now_v7().to_string();
        let mut params = super::super::tests::start_params(project.path());
        params.conversation_id = id.clone();
        params.unattended = Some(UnattendedMode::Automate);

        let named = chat
            .begin_recording(&params, "turn-1", TurnSource::Import)
            .await
            .unwrap();
        let (stored, _) = chat.conversations.load(&id).unwrap();

        assert_eq!(named.unattended, Some(UnattendedMode::Automate));
        assert_eq!(stored.unattended, Some(UnattendedMode::Automate));

        let mut unnamed = params.clone();
        unnamed.conversation_id = uuid::Uuid::now_v7().to_string();
        unnamed.unattended = None;
        let default = chat
            .begin_recording(&unnamed, "turn-2", TurnSource::Import)
            .await
            .unwrap();
        assert_eq!(default.unattended, None, "nothing named, nothing stored");

        let mut unstorable = params.clone();
        unstorable.conversation_id = "../not a file".into();
        let unrecorded = chat
            .begin_recording(&unstorable, "turn-3", TurnSource::Import)
            .await
            .unwrap();
        assert!(unrecorded.recorder.is_none());
        assert_eq!(unrecorded.unattended, Some(UnattendedMode::Automate));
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
            .create_conversation(SessionCreateParams::default())
            .await
            .unwrap();
        let id = created.session_id.clone();
        // A turn bound and recorded as running, as `start_turn` leaves one.
        let mut params = super::super::tests::start_params(project.path());
        params.conversation_id = id.clone();
        params.messages = vec![ChatMessage::user("long job")];
        let recording = chat
            .begin_recording(
                &params,
                "running-turn",
                TurnSource::Stored {
                    revision: created_revision(chat, &id).await,
                    unattended: None,
                    carried: false,
                },
            )
            .await
            .unwrap();
        assert!(recording.recorder.is_some());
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
            matches!(refused, Err(SessionError::TurnInProgress { .. })),
            "{refused:?}"
        );
        assert!(cancelled.cancelled);
        let stored = chat
            .get_conversation(SessionMessagesParams {
                session_id: id.clone(),
                offset: 0,
                limit: None,
            })
            .await
            .unwrap();
        assert_eq!(stored.summary.last_outcome, Some(SessionOutcome::Cancelled));
        assert!(stored.summary.retry_available);
        assert!(stored.messages.is_empty());
        assert_eq!(
            stored.failed_turn.unwrap().prepared,
            vec![ChatMessage::user("long job")]
        );
        assert_eq!(
            chat.delete_conversation(id).await.unwrap(),
            SessionDeletedResult { deleted: true }
        );

        runtime.shutdown().await.unwrap();
    }

    /// The daemon compacts its stored copy, cut between whole turns; the
    /// result says what the summary replaced, for the client to do the same.
    #[tokio::test]
    async fn compaction_leaves_ephemeral_exchanges_out_of_the_summary() {
        use super::super::session_store::{TurnEnd, TurnStart};
        let project = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let runtime = daemon(project.path(), home.path()).await;
        let application = runtime.application();
        let chat = application.chat();
        let long = "the parser fails on an empty input line ".repeat(60);
        let mut messages = Vec::new();
        for n in 0..6 {
            let mut question = ChatMessage::user(format!("question {n} WORD{n}: {long}"));
            let mut answer = ChatMessage::assistant(format!("answer {n} WORD{n}: {long}"));
            if n % 2 == 1 {
                question.scope = Some("ephemeral".into());
                answer.scope = Some("ephemeral".into());
            }
            messages.push(question);
            messages.push(answer);
        }
        let store = chat.conversations.clone();
        let seeded = messages.clone();
        blocking(move || {
            store.begin_turn(TurnStart {
                conversation_id: "c1".into(),
                import: Some(Vec::new()),
                expected_revision: None,
                pending: ChatFailedTurn {
                    prepared: Vec::new(),
                    turn_start: 0,
                    checkpoint_len: 0,
                    retry_allowed: true,
                },
                profile: None,
                model_profile: None,
                model: None,
                reasoning_effort: None,
                unattended: None,
                turn_id: None,
            })?;
            store.finish_turn(
                "c1",
                TurnEnd {
                    messages: seeded,
                    failed_turn: None,
                    outcome: SessionOutcome::Completed,
                    previous_manifest: None,
                    seen_files: BTreeMap::new(),
                },
            )
        })
        .await
        .unwrap();

        let compacted = chat
            .compact_conversation(SessionCompactParams {
                session_id: "c1".into(),
                target_tokens: Some(1_000),
                context_window: None,
                expected_message_count: Some(12),
            })
            .await
            .unwrap();

        let summary = compacted.summary_text.clone().unwrap_or_default();
        assert!(compacted.removed_messages >= 4, "{compacted:?}");
        assert!(
            summary.contains("WORD0"),
            "a project exchange is summarized: {summary}"
        );
        assert!(
            !summary.contains("WORD1"),
            "an ephemeral one is not: {summary}"
        );
        runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn compaction_rewrites_the_stored_conversation() {
        use super::super::session_store::{TurnEnd, TurnStart};
        let project = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let runtime = daemon(project.path(), home.path()).await;
        let application = runtime.application();
        let chat = application.chat();
        // Three long turns, so a summary has something to shrink.
        let long = "the parser fails on an empty input line ".repeat(60);
        let mut messages = Vec::new();
        for n in 0..3 {
            messages.push(ChatMessage::user(format!("question {n}: {long}")));
            messages.push(ChatMessage::assistant(format!("answer {n}: {long}")));
        }
        let store = chat.conversations.clone();
        let seeded = messages.clone();
        blocking(move || {
            store.begin_turn(TurnStart {
                conversation_id: "c1".into(),
                import: Some(Vec::new()),
                expected_revision: None,
                pending: ChatFailedTurn {
                    prepared: Vec::new(),
                    turn_start: 0,
                    checkpoint_len: 0,
                    retry_allowed: true,
                },
                profile: None,
                model_profile: None,
                model: None,
                reasoning_effort: None,
                unattended: None,
                turn_id: None,
            })?;
            store.finish_turn(
                "c1",
                TurnEnd {
                    messages: seeded,
                    failed_turn: None,
                    outcome: SessionOutcome::Completed,
                    previous_manifest: None,
                    seen_files: BTreeMap::new(),
                },
            )
        })
        .await
        .unwrap();

        let compacted = chat
            .compact_conversation(SessionCompactParams {
                session_id: "c1".into(),
                target_tokens: None,
                context_window: None,
                expected_message_count: Some(6),
            })
            .await
            .unwrap();

        assert_eq!(compacted.removed_messages, 2, "{compacted:?}");
        // T-506: no `compactor` profile is set up here, so the session's own
        // model is asked; this one repeats the request, which is no summary.
        assert!(compacted.token_usage > 0, "{compacted:?}");
        assert_eq!(compacted.method.as_deref(), Some("local_fallback"));
        let stored = chat
            .get_conversation(SessionMessagesParams {
                session_id: "c1".into(),
                offset: 0,
                limit: None,
            })
            .await
            .unwrap();
        assert_eq!(stored.summary.message_count, 5);
        assert_eq!(compacted.summary.message_count, 5);
        assert_eq!(
            stored.messages[0].source.as_deref(),
            Some("compacted_history")
        );
        assert_eq!(
            Some(&stored.messages[0].content),
            compacted.summary_text.as_ref()
        );
        assert!(stored.messages[1].content.starts_with("question 1"));
        runtime.shutdown().await.unwrap();
    }

    /// Whether the next turn of session `id` would start allowed.
    async fn next_turn_allowed(chat: &ChatService, project: &Path, id: &str, turn: &str) -> bool {
        let mut params = super::super::tests::start_params(project);
        params.conversation_id = id.to_owned();
        params.messages = vec![ChatMessage::user("again")];
        let revision = created_revision(chat, id).await;
        let recording = chat
            .begin_recording(
                &params,
                turn,
                TurnSource::Stored {
                    revision,
                    unattended: None,
                    carried: false,
                },
            )
            .await
            .unwrap();
        // WHY settled: begin_recording marks the record running, and the
        // next probe needs it idle again.
        chat.settle_cancelled(id).await;
        recording.destructive_allowed
    }

    /// I-103 S12c: a turn starts from the file versions its conversation
    /// saw, sent on or imported; one that runs unrecorded starts from none.
    #[tokio::test]
    async fn a_turn_starts_from_the_file_versions_its_conversation_saw() {
        use super::super::session_store::TurnEnd;
        let project = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let runtime = daemon(project.path(), home.path()).await;
        let application = runtime.application();
        let chat = application.chat();
        let created = chat
            .create_conversation(SessionCreateParams::default())
            .await
            .unwrap();
        let seen = BTreeMap::from([("src/a.rs".to_owned(), "one".to_owned())]);
        let end = TurnEnd {
            messages: vec![ChatMessage::user("read it")],
            failed_turn: None,
            outcome: SessionOutcome::Completed,
            previous_manifest: None,
            seen_files: seen.clone(),
        };
        let id = created.session_id;
        chat.conversations.finish_turn(&id, end).unwrap();
        let mut params = super::super::tests::start_params(project.path());
        params.conversation_id = id.clone();

        let stored = TurnSource::Stored {
            revision: created_revision(chat, &id).await,
            unattended: None,
            carried: false,
        };
        let sent = chat.begin_recording(&params, "t1", stored).await.unwrap();
        assert_eq!(sent.seen_files, seen);
        chat.settle_cancelled(&id).await;
        let import = TurnSource::Import;
        let imported = chat.begin_recording(&params, "t2", import).await.unwrap();
        assert_eq!(imported.seen_files, seen);

        params.conversation_id = "../not a file".into();
        let import = TurnSource::Import;
        let unrecorded = chat.begin_recording(&params, "t3", import).await.unwrap();
        assert!(unrecorded.seen_files.is_empty());
        runtime.shutdown().await.unwrap();
    }

    /// An allow kept with a session reaches its next turn and no other
    /// session's; `conversation.permissions` revokes it.
    #[tokio::test]
    async fn a_kept_allow_reaches_the_next_turn_until_revoked() {
        let project = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let runtime = daemon(project.path(), home.path()).await;
        let application = runtime.application();
        let chat = application.chat();
        let create = || SessionCreateParams {
            title: None,
            unattended: None,
        };
        let allowed = chat.create_conversation(create()).await.unwrap().session_id;
        let other = chat.create_conversation(create()).await.unwrap().session_id;
        let store = chat.conversations.clone();
        let id = allowed.clone();
        blocking(move || store.set_destructive_allowed(&id, true))
            .await
            .unwrap();

        assert!(next_turn_allowed(chat, project.path(), &allowed, "turn-1").await);
        assert!(!next_turn_allowed(chat, project.path(), &other, "turn-2").await);
        let listed = chat.list_conversations().await.unwrap();
        let shown = |id: &str| {
            listed
                .sessions
                .iter()
                .find(|summary| summary.session_id == id)
                .unwrap()
                .destructive_allowed
        };
        assert!(shown(&allowed), "the list shows the allow");
        assert!(!shown(&other));

        let revoked = chat
            .set_conversation_permissions(SessionPermissionsParams {
                session_id: allowed.clone(),
                destructive_allowed: false,
            })
            .await
            .unwrap();
        assert!(!revoked.destructive_allowed);
        assert!(
            !next_turn_allowed(chat, project.path(), &allowed, "turn-3").await,
            "the next turn asks again"
        );

        let unknown = chat
            .set_conversation_permissions(SessionPermissionsParams {
                session_id: "never-created".into(),
                destructive_allowed: false,
            })
            .await;
        assert!(matches!(unknown, Err(SessionError::NotFound(_))));
        runtime.shutdown().await.unwrap();
    }

    /// A model server that answers "streamed" to a request for a stream and
    /// "in one piece" to any other.
    fn server_that_tells_how_it_was_asked() -> String {
        use std::io::{BufRead, BufReader, Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let (mut line, mut length) = (String::new(), 0);
                while reader.read_line(&mut line).unwrap_or(0) > 2 {
                    if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap();
                    }
                    line.clear();
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let asked: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
                let (kind, answer) = if asked["stream"] == true {
                    (
                        "text/event-stream",
                        "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"streamed\"},\
                         \"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
                    )
                } else {
                    (
                        "application/json",
                        "{\"data\":[{\"id\":\"m\"}],\"choices\":[{\"index\":0,\"message\":\
                         {\"content\":\"in one piece\"},\"finish_reason\":\"stop\"}]}",
                    )
                };
                let _sent = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\
                     Connection: close\r\n\r\n{answer}",
                    answer.len()
                );
            }
        });
        url
    }

    /// T-520: a slow server that is asked for an answer in one piece sends
    /// nothing until it is done, and was given up on before that.
    #[tokio::test]
    async fn an_answer_nobody_watches_is_asked_for_as_a_stream() {
        let project = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let mut config = crate::daemon::resolve_daemon_config(
            crate::daemon::DaemonConfigOverrides {
                llm_provider: Some("lm-studio".into()),
                llm_model: Some("m".into()),
                llm_base_url: Some(server_that_tells_how_it_was_asked()),
                ..crate::daemon::DaemonConfigOverrides::default()
            },
            crate::daemon::DaemonFileConfig::default(),
            project.path().to_path_buf(),
        )
        .unwrap();
        config.execution_home = Some(home.path().to_path_buf());
        let runtime = crate::daemon::bootstrap_daemon_runtime(&config)
            .await
            .unwrap();
        let application = runtime.application();
        let chat = application.chat();

        // What the TUI asks when it compacts without the daemon's copy.
        let answer = chat
            .complete(
                serde_json::from_value(serde_json::json!({
                    "profile_name": "compactor",
                    "messages": [ChatMessage::user("summarize")],
                }))
                .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(answer.content, "streamed");

        let id = chat
            .create_conversation(SessionCreateParams::default())
            .await
            .unwrap()
            .session_id;
        for question in ["first", "second"] {
            let text = format!("{question} {}", "a long question ".repeat(50));
            let turn = chat
                .send_to_conversation(send(&id, project.path(), &text))
                .await
                .unwrap();
            finished(chat, &turn.session_id).await;
        }
        let compacted = chat
            .compact_conversation(SessionCompactParams {
                session_id: id,
                target_tokens: Some(1),
                context_window: None,
                expected_message_count: None,
            })
            .await
            .unwrap();
        assert_eq!(compacted.removed_messages, 2, "{compacted:?}");
        assert_eq!(compacted.method.as_deref(), Some("llm"));
        assert_eq!(compacted.summary_text.as_deref(), Some("streamed"));
        runtime.shutdown().await.unwrap();
    }

    async fn created_revision(chat: &ChatService, id: &str) -> u64 {
        let store = chat.conversations.clone();
        let id = id.to_owned();
        blocking(move || store.load(&id)).await.unwrap().0.revision
    }
}
