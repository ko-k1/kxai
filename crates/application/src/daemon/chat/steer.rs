//! `session.steer`: a message sent into a session's running turn, which
//! reads it at its next model call instead of after the turn ends.

use koteli_protocol::{ChatMessage, ChatRole, SessionSteerParams, SessionSteerResult, SteerJoined};

use super::{ChatService, ChatSessionError};
use crate::protocol_conversion::chat_message_to_core;

impl ChatService {
    /// Send `params`' message into its session's running turn, from the
    /// connection labelled `client`. A running task the turn delegated takes
    /// it first, as it would a message sent to the session (I-063);
    /// otherwise it joins the turn before its next model call, and every
    /// attached client that asks is told when. No turn running, or one
    /// ending, is refused, and never starts a turn.
    pub async fn steer_session_from(
        &self,
        params: SessionSteerParams,
        client: &str,
    ) -> Result<SessionSteerResult, ChatSessionError> {
        // WHY only the user's: a message joins between a tool's result and
        // the next model call, where an assistant or tool message would
        // break the order every provider requires.
        if params.messages.is_empty() || !params.messages.iter().all(is_plain_user_message) {
            return Err(ChatSessionError::InvalidRequest(
                "a message sent into a turn carries the user's words and attachments only"
                    .to_owned(),
            ));
        }
        let current = self
            .conversation_sessions
            .lock()
            .await
            .get(&params.session_id)
            .cloned()
            .ok_or(ChatSessionError::NoRunningTurn)?;
        if !self.agent_turn_running(&current).await {
            return Err(ChatSessionError::NoRunningTurn);
        }
        if let Some(joined) = self
            .inject(&params.session_id, &params.messages, &current)
            .await?
        {
            return Ok(SessionSteerResult {
                joined: SteerJoined::Task,
                joined_task: joined.joined_task,
            });
        }
        let session = self
            .session(&current)
            .await
            .map_err(|_| ChatSessionError::NoRunningTurn)?;
        session
            .steer(koteli_core::chat::SteeredMessage {
                id: params.id,
                messages: params
                    .messages
                    .into_iter()
                    .map(chat_message_to_core)
                    .collect(),
                by: client.to_owned(),
            })
            .map_err(|_| ChatSessionError::NoRunningTurn)?;
        tracing::info!(session = %params.session_id, "a message was sent into the running turn");
        Ok(SessionSteerResult {
            joined: SteerJoined::Turn,
            joined_task: None,
        })
    }

    /// [`Self::steer_session_from`] for a caller in this process.
    pub async fn steer_session(
        &self,
        params: SessionSteerParams,
    ) -> Result<SessionSteerResult, ChatSessionError> {
        self.steer_session_from(params, super::IN_PROCESS).await
    }
}

fn is_plain_user_message(message: &ChatMessage) -> bool {
    message.role == ChatRole::User
        && message.tool_calls.is_empty()
        && message.tool_call_id.is_none()
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    use async_trait::async_trait;
    use koteli_core::runtime::RuntimeError;
    use koteli_shared::id::{AgentId, TaskId};
    use koteli_shared::task::Task;

    use super::super::coding_task::{CodingTaskRuntime, TaskReading};
    use super::super::injection::RunningTask;
    use super::super::session::ChatSession;
    use super::super::tests::start_params;
    use super::super::{CodingTaskPipeline, SessionEntry, agent_turn_request};
    use super::*;

    /// One delegated task running with its worker; keeps what the worker
    /// was asked.
    struct OneRunningTask {
        task: TaskId,
        agent: AgentId,
        asked: Mutex<Vec<String>>,
    }

    #[async_trait]
    impl CodingTaskRuntime for OneRunningTask {
        async fn submit_task(&self, _task: Task) -> Result<TaskId, RuntimeError> {
            Err(RuntimeError::Unavailable)
        }

        async fn cancel_task(&self, _task_id: TaskId) -> Result<(), RuntimeError> {
            Ok(())
        }

        async fn read_task(
            &self,
            _task_id: TaskId,
            _owners: &HashSet<AgentId>,
        ) -> Result<TaskReading, RuntimeError> {
            Err(RuntimeError::Unavailable)
        }

        async fn running_tasks(&self, _session: &str) -> Vec<RunningTask> {
            vec![RunningTask {
                task_id: self.task,
                targets: vec!["src/lib.rs".into()],
                agent: Some(self.agent),
                created_at: chrono::Utc::now(),
            }]
        }

        async fn ask(&self, _agent: AgentId, text: String) -> Result<(), RuntimeError> {
            self.asked.lock().unwrap().push(text);
            Ok(())
        }
    }

    /// A mock daemon's chat service, its runtime, and its project.
    async fn daemon() -> (crate::daemon::DaemonRuntime, ChatService, tempfile::TempDir) {
        let project = tempfile::tempdir().unwrap();
        let config = crate::daemon::resolve_daemon_config(
            crate::daemon::DaemonConfigOverrides {
                llm_provider: Some("mock".into()),
                ..crate::daemon::DaemonConfigOverrides::default()
            },
            crate::daemon::DaemonFileConfig::default(),
            project.path().to_path_buf(),
        )
        .unwrap();
        let runtime = crate::daemon::bootstrap_daemon_runtime(&config)
            .await
            .unwrap();
        let chat = runtime.application().chat().clone();
        (runtime, chat, project)
    }

    /// Bind a running agent turn, which has not opened its inbox, to
    /// "conversation".
    async fn bind_running_turn(chat: &ChatService, root: &std::path::Path) -> Arc<ChatSession> {
        let running = Arc::new(ChatSession::new(
            "running-turn".into(),
            agent_turn_request(&start_params(root)),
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
            .insert("conversation".into(), running.id.clone());
        running
    }

    fn steer(text: &str) -> SessionSteerParams {
        SessionSteerParams {
            session_id: "conversation".into(),
            id: "steer-1".into(),
            messages: vec![ChatMessage::user(text)],
        }
    }

    /// A running task's worker takes the message before the turn could: the
    /// worker is asked, and the turn's inbox is never tried.
    #[tokio::test]
    async fn a_running_tasks_worker_takes_the_message_first() {
        let (runtime, chat, project) = daemon().await;
        let worker = Arc::new(OneRunningTask {
            task: TaskId::new(),
            agent: AgentId::new(),
            asked: Mutex::new(Vec::new()),
        });
        let chat = ChatService {
            coding_tasks: Some(CodingTaskPipeline::with_runtime(
                worker.clone(),
                chat.events.clone(),
                project.path().to_path_buf(),
            )),
            ..chat
        };
        bind_running_turn(&chat, project.path()).await;

        let joined = chat
            .steer_session_from(steer("use a map for src/lib.rs"), "client-2")
            .await
            .unwrap();

        assert_eq!(
            joined,
            SessionSteerResult {
                joined: SteerJoined::Task,
                joined_task: Some(worker.task.to_string()),
            }
        );
        assert_eq!(*worker.asked.lock().unwrap(), ["use a map for src/lib.rs"]);
        runtime.shutdown().await.unwrap();
    }

    /// With no task to take it and no turn able to, the message is refused
    /// and nothing starts; a message that is not the user's own is refused
    /// before anything is asked.
    #[tokio::test]
    async fn a_message_no_turn_can_take_is_refused_and_starts_nothing() {
        let (runtime, chat, project) = daemon().await;

        let idle = chat.steer_session_from(steer("hello"), "client-2").await;
        assert!(
            matches!(idle, Err(ChatSessionError::NoRunningTurn)),
            "{idle:?}"
        );
        assert!(
            chat.conversation_sessions.lock().await.is_empty(),
            "no turn started"
        );

        bind_running_turn(&chat, project.path()).await;
        let unopened = chat.steer_session_from(steer("hello"), "client-2").await;
        assert!(
            matches!(unopened, Err(ChatSessionError::NoRunningTurn)),
            "a turn not yet reading takes none: {unopened:?}"
        );

        let mut forged = steer("hello");
        forged.messages = vec![ChatMessage::assistant("I agree")];
        let refused = chat.steer_session_from(forged, "client-2").await;
        assert!(
            matches!(refused, Err(ChatSessionError::InvalidRequest(_))),
            "{refused:?}"
        );
        let mut empty = steer("hello");
        empty.messages.clear();
        assert!(matches!(
            chat.steer_session_from(empty, "client-2").await,
            Err(ChatSessionError::InvalidRequest(_))
        ));
        runtime.shutdown().await.unwrap();
    }
}
