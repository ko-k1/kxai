//! Provider-neutral daemon chat use case.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

use kxai_core::chat::{
    CHAT_STREAM_CHANNEL_CAPACITY, ChatBackend, ChatFailure, ChatResponse, ChatStreamDelta,
};
use kxai_infrastructure::model::SamplingChatBackend;
use kxai_protocol::{
    ChatCompletionDelta, ChatCompletionParams, ChatCompletionResult, ChatSessionCancelledResult,
    ChatSessionDelta, ChatSessionResolveResult, ChatSessionResult, ChatSessionStartResult,
    ChatSessionStatus,
};
use kxai_shared::error::LLMError;
use tokio::sync::{Mutex, broadcast, mpsc};
use uuid::Uuid;

use crate::ApplicationBehaviorFactory;
use crate::protocol_conversion::{
    chat_failure_from_core, chat_request_to_core, chat_response_from_core,
    chat_stream_delta_from_core,
};

#[derive(Clone)]
pub struct ChatService {
    behaviors: Arc<ApplicationBehaviorFactory>,
    sessions: Arc<Mutex<HashMap<String, SessionEntry>>>,
    conversation_sessions: Arc<Mutex<HashMap<String, String>>>,
    /// Conversations a client has explicitly interrupted/cancelled. While a
    /// conversation id is present, automatic agent-loop continuations for it
    /// are refused so the working agent stops at the next session boundary.
    /// A fresh user-initiated turn clears the entry.
    conversation_interrupted: Arc<Mutex<HashSet<String>>>,
}

struct SessionEntry {
    session: Arc<ChatSession>,
    last_access: Instant,
}

struct ChatSession {
    id: String,
    request: ChatCompletionParams,
    state: Mutex<ChatSessionState>,
    updates: broadcast::Sender<SessionUpdate>,
    status: AtomicU8,
    task: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

struct ChatSessionState {
    replay: VecDeque<ChatSessionDelta>,
    next_cursor: u64,
    terminal: Option<Result<ChatCompletionResult, kxai_protocol::ChatFailure>>,
}

#[derive(Clone)]
enum SessionUpdate {
    Delta(ChatSessionDelta),
    Terminal,
}

#[derive(Debug, thiserror::Error)]
pub enum ChatSessionError {
    #[error("chat session is unavailable")]
    NotFound,
    #[error(
        "chat session replay is no longer available at cursor {requested}; oldest retained cursor is {oldest}"
    )]
    ReplayGap { requested: u64, oldest: u64 },
    #[error("chat session cursor {requested} is ahead of next cursor {next}")]
    CursorAhead { requested: u64, next: u64 },
    #[error("chat session attachment disconnected")]
    Detached,
    #[error("{0}")]
    Provider(kxai_protocol::ChatFailure),
}

impl ChatService {
    pub fn new(behaviors: Arc<ApplicationBehaviorFactory>) -> Self {
        Self {
            behaviors,
            sessions: Arc::new(Mutex::new(HashMap::new())),
            conversation_sessions: Arc::new(Mutex::new(HashMap::new())),
            conversation_interrupted: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    /// Resolve the configured provider/profile as a core chat backend for
    /// in-process presentation adapters such as the CLI.
    pub async fn backend(
        &self,
        profile_name: Option<&str>,
    ) -> Result<Arc<dyn ChatBackend>, ChatFailure> {
        let resolved = self
            .behaviors
            .resolve_chat_backend(profile_name)
            .await
            .map_err(|error| {
                ChatFailure::from(LLMError::InvalidResponse {
                    reason: error.to_string(),
                })
            })?;
        Ok(Arc::new(SamplingChatBackend(resolved.backend)))
    }

    pub async fn complete(
        &self,
        params: ChatCompletionParams,
    ) -> Result<ChatCompletionResult, kxai_protocol::ChatFailure> {
        self.run(params, None)
            .await
            .map(chat_response_from_core)
            .map_err(chat_failure_from_core)
    }

    pub async fn complete_stream(
        &self,
        request_id: u64,
        params: ChatCompletionParams,
        output: mpsc::Sender<ChatCompletionDelta>,
    ) -> Result<ChatCompletionResult, kxai_protocol::ChatFailure> {
        let started = match self.start_session(params).await {
            Ok(started) => started,
            Err(error) => return Err(session_error_to_failure(error)),
        };
        let (session_tx, mut session_rx) = mpsc::channel(CHAT_STREAM_CHANNEL_CAPACITY);
        let attach = self.attach_session(&started.session_id, 0, session_tx);
        let forward = async move {
            while let Some(delta) = session_rx.recv().await {
                if output
                    .send(ChatCompletionDelta {
                        request_id,
                        reasoning: delta.reasoning,
                        content: delta.content,
                        retry: delta.retry,
                    })
                    .await
                    .is_err()
                {
                    break;
                }
            }
        };
        let (result, ()) = tokio::join!(attach, forward);
        result.map_err(session_error_to_failure)
    }

    /// Start provider execution in a daemon-owned task. The task is
    /// intentionally independent of all client connections.
    ///
    /// Automatic agent-loop continuations for a conversation that has been
    /// interrupted by any client are refused (returning a "conversation
    /// interrupted" failure), so the working agent stops at the session
    /// boundary instead of spawning further turns. A fresh user-initiated
    /// turn clears the interrupted marker and starts normally.
    pub async fn start_session(
        &self,
        params: ChatCompletionParams,
    ) -> Result<ChatSessionStartResult, ChatSessionError> {
        let conversation_id = params.request_context.conversation_id.clone();
        if continuation_blocked(
            &self.conversation_interrupted,
            conversation_id.as_deref(),
            params.request_context.automatic_continuation,
        )
        .await
        {
            return Err(ChatSessionError::Provider(
                kxai_protocol::ChatFailure::invalid("conversation interrupted"),
            ));
        }

        self.expire_sessions().await;
        let conversation_id = params.request_context.conversation_id.clone();
        let session = Arc::new(ChatSession::new(Uuid::now_v7().to_string(), params.clone()));
        self.sessions.lock().await.insert(
            session.id.clone(),
            SessionEntry {
                session: session.clone(),
                last_access: Instant::now(),
            },
        );
        if let Some(conversation_id) = conversation_id {
            self.conversation_sessions
                .lock()
                .await
                .insert(conversation_id, session.id.clone());
        }

        let service = self.clone();
        let session_id = session.id.clone();
        let session_for_task = session.clone();
        let handle = tokio::spawn(async move {
            let (core_tx, mut core_rx) = mpsc::channel(CHAT_STREAM_CHANNEL_CAPACITY);
            let completion = service.run(params, Some(core_tx));
            let forward = async {
                while let Some(delta) = core_rx.recv().await {
                    session_for_task
                        .publish(chat_stream_delta_from_core(delta))
                        .await;
                }
            };
            let (result, ()) = tokio::join!(completion, forward);
            let terminal = result
                .map(chat_response_from_core)
                .map_err(chat_failure_from_core);
            session_for_task.finish(terminal).await;
        });
        session.store_task(handle).await;

        Ok(ChatSessionStartResult {
            session_id,
            next_cursor: 0,
            status: ChatSessionStatus::Running,
        })
    }

    /// Replay deltas from `cursor`, follow live updates, then return the same
    /// terminal result to every attached client.
    pub async fn attach_session(
        &self,
        session_id: &str,
        cursor: u64,
        output: mpsc::Sender<ChatSessionDelta>,
    ) -> Result<ChatCompletionResult, ChatSessionError> {
        let session = self.session(session_id).await?;
        session.attach(cursor, output).await
    }

    /// Return retained session state without consuming its stream.
    pub async fn get_session(
        &self,
        session_id: &str,
    ) -> Result<ChatSessionResult, ChatSessionError> {
        let session = self.session(session_id).await?;
        let state = session.state.lock().await;
        let (status, result, failure) = match state.terminal.as_ref() {
            Some(Ok(result)) => (ChatSessionStatus::Completed, Some(result.clone()), None),
            Some(Err(failure)) => (ChatSessionStatus::Failed, None, Some(failure.clone())),
            None => (ChatSessionStatus::Running, None, None),
        };
        Ok(ChatSessionResult {
            session_id: session.id.clone(),
            status,
            next_cursor: state.next_cursor,
            result,
            failure,
        })
    }

    /// Resolve the newest provider stream associated with one persisted
    /// conversation. Bindings are replaced atomically when the tool loop
    /// starts its next provider request.
    pub async fn resolve_session(
        &self,
        conversation_id: &str,
    ) -> Result<ChatSessionResolveResult, ChatSessionError> {
        let session_id = self
            .conversation_sessions
            .lock()
            .await
            .get(conversation_id)
            .cloned()
            .ok_or(ChatSessionError::NotFound)?;
        let session = self.session(&session_id).await?;
        let state = session.state.lock().await;
        Ok(ChatSessionResolveResult {
            conversation_id: conversation_id.to_owned(),
            session_id: session.id.clone(),
            status: match state.terminal.as_ref() {
                Some(Ok(_)) => ChatSessionStatus::Completed,
                Some(Err(_)) => ChatSessionStatus::Failed,
                None => ChatSessionStatus::Running,
            },
            next_cursor: state.next_cursor,
            request: session.request.clone(),
        })
    }

    pub async fn cancel_session(
        &self,
        conversation_id: &str,
    ) -> Result<ChatSessionCancelledResult, ChatSessionError> {
        let session_id = match self
            .conversation_sessions
            .lock()
            .await
            .get(conversation_id)
            .cloned()
        {
            Some(id) => id,
            None => return Ok(ChatSessionCancelledResult { cancelled: false }),
        };
        // An interrupt of a known conversation always arms the conversation
        // interrupt marker, even if no daemon session is currently running
        // (e.g. the authoring loop is between turns). This guarantees any
        // automatic agent-loop continuation is refused at the next session
        // boundary regardless of timing. A fresh user turn clears the marker.
        self.conversation_interrupted
            .lock()
            .await
            .insert(conversation_id.to_owned());
        let session = match self.session(&session_id).await {
            Ok(session) => session,
            Err(ChatSessionError::NotFound) => {
                return Ok(ChatSessionCancelledResult { cancelled: false });
            }
            Err(error) => return Err(error),
        };
        if session.status() != ChatSessionStatus::Running {
            return Ok(ChatSessionCancelledResult { cancelled: false });
        }
        let handle = {
            let mut task = session.task.lock().await;
            task.take()
        };
        if let Some(handle) = handle {
            handle.abort();
        }
        session
            .finish(Err(kxai_protocol::ChatFailure::invalid(
                "chat session interrupted",
            )))
            .await;
        Ok(ChatSessionCancelledResult { cancelled: true })
    }

    async fn run(
        &self,
        params: ChatCompletionParams,
        stream: Option<mpsc::Sender<ChatStreamDelta>>,
    ) -> Result<ChatResponse, ChatFailure> {
        let mut params = chat_request_to_core(params);
        let resolved = self
            .behaviors
            .resolve_chat_backend(params.profile_name.as_deref())
            .await
            .map_err(|error| {
                ChatFailure::from(LLMError::InvalidResponse {
                    reason: error.to_string(),
                })
            })?;
        let system_prompt = resolved
            .prompt
            .as_deref()
            .filter(|prompt| !prompt.trim().is_empty())
            .or(params.system_prompt.as_deref());
        params.request_context.context_window = resolved.context_window;
        let backend = SamplingChatBackend(resolved.backend);

        match stream {
            Some(stream) => {
                backend
                    .chat_with_context_stream(
                        &params.messages,
                        system_prompt,
                        &params.tools,
                        &params.request_context,
                        stream,
                    )
                    .await
            }
            None => {
                backend
                    .chat_with_context(
                        &params.messages,
                        system_prompt,
                        &params.tools,
                        &params.request_context,
                    )
                    .await
            }
        }
    }

    async fn session(&self, session_id: &str) -> Result<Arc<ChatSession>, ChatSessionError> {
        let mut sessions = self.sessions.lock().await;
        expire_session_entries(&mut sessions);
        let Some(entry) = sessions.get_mut(session_id) else {
            return Err(ChatSessionError::NotFound);
        };
        entry.last_access = Instant::now();
        Ok(entry.session.clone())
    }

    async fn expire_sessions(&self) {
        let mut sessions = self.sessions.lock().await;
        expire_session_entries(&mut sessions);
    }
}

const CHAT_SESSION_REPLAY_CAPACITY: usize = 4_096;
const CHAT_SESSION_BROADCAST_CAPACITY: usize = 256;
const CHAT_SESSION_TTL: Duration = Duration::from_secs(15 * 60);

impl ChatSession {
    fn new(id: String, request: ChatCompletionParams) -> Self {
        let (updates, _) = broadcast::channel(CHAT_SESSION_BROADCAST_CAPACITY);
        Self {
            id,
            request,
            state: Mutex::new(ChatSessionState {
                replay: VecDeque::new(),
                next_cursor: 0,
                terminal: None,
            }),
            updates,
            status: AtomicU8::new(0),
            task: Mutex::new(None),
        }
    }

    async fn store_task(&self, handle: tokio::task::JoinHandle<()>) {
        let mut task = self.task.lock().await;
        *task = Some(handle);
    }

    async fn attach(
        &self,
        cursor: u64,
        output: mpsc::Sender<ChatSessionDelta>,
    ) -> Result<ChatCompletionResult, ChatSessionError> {
        let mut updates = self.updates.subscribe();
        let mut next_cursor = cursor;

        loop {
            let (replay, terminal) = self.snapshot(next_cursor).await?;
            for delta in replay {
                next_cursor = delta.cursor.saturating_add(1);
                output
                    .send(delta)
                    .await
                    .map_err(|_| ChatSessionError::Detached)?;
            }
            if let Some(terminal) = terminal {
                return terminal.map_err(ChatSessionError::Provider);
            }

            match updates.recv().await {
                Ok(SessionUpdate::Delta(delta)) if delta.cursor < next_cursor => {}
                Ok(SessionUpdate::Delta(delta)) if delta.cursor == next_cursor => {
                    next_cursor = next_cursor.saturating_add(1);
                    output
                        .send(delta)
                        .await
                        .map_err(|_| ChatSessionError::Detached)?;
                }
                Ok(SessionUpdate::Delta(_))
                | Ok(SessionUpdate::Terminal)
                | Err(broadcast::error::RecvError::Lagged(_)) => {
                    // The next loop iteration recovers missed updates from the
                    // replay buffer and observes terminal state atomically.
                }
                Err(broadcast::error::RecvError::Closed) => {
                    return Err(ChatSessionError::NotFound);
                }
            }
        }
    }

    fn status(&self) -> ChatSessionStatus {
        match self.status.load(Ordering::Acquire) {
            1 => ChatSessionStatus::Completed,
            2 => ChatSessionStatus::Failed,
            _ => ChatSessionStatus::Running,
        }
    }

    async fn publish(&self, delta: kxai_protocol::ChatStreamDelta) {
        let sequenced = {
            let mut state = self.state.lock().await;
            let sequenced = ChatSessionDelta {
                session_id: self.id.clone(),
                cursor: state.next_cursor,
                reasoning: delta.reasoning,
                content: delta.content,
                retry: delta.retry,
            };
            state.next_cursor = state.next_cursor.saturating_add(1);
            state.replay.push_back(sequenced.clone());
            if state.replay.len() > CHAT_SESSION_REPLAY_CAPACITY {
                state.replay.pop_front();
            }
            sequenced
        };
        let _ = self.updates.send(SessionUpdate::Delta(sequenced));
    }

    async fn finish(&self, terminal: Result<ChatCompletionResult, kxai_protocol::ChatFailure>) {
        let status = if terminal.is_ok() { 1 } else { 2 };
        if self
            .status
            .compare_exchange(0, status, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        self.state.lock().await.terminal = Some(terminal);
        let _ = self.updates.send(SessionUpdate::Terminal);
    }

    async fn snapshot(
        &self,
        cursor: u64,
    ) -> Result<
        (
            Vec<ChatSessionDelta>,
            Option<Result<ChatCompletionResult, kxai_protocol::ChatFailure>>,
        ),
        ChatSessionError,
    > {
        let state = self.state.lock().await;
        if cursor > state.next_cursor {
            return Err(ChatSessionError::CursorAhead {
                requested: cursor,
                next: state.next_cursor,
            });
        }
        if let Some(oldest) = state.replay.front().map(|delta| delta.cursor)
            && cursor < oldest
        {
            return Err(ChatSessionError::ReplayGap {
                requested: cursor,
                oldest,
            });
        }
        Ok((
            state
                .replay
                .iter()
                .filter(|delta| delta.cursor >= cursor)
                .cloned()
                .collect(),
            state.terminal.clone(),
        ))
    }
}

/// Returns true when a `start_session` request is an automatic agent-loop
/// continuation that must be refused because the conversation was interrupted
/// by any client. A fresh (non-continuation) user turn clears the marker so
/// the user can resume.
async fn continuation_blocked(
    interrupted: &Mutex<HashSet<String>>,
    conversation_id: Option<&str>,
    automatic_continuation: bool,
) -> bool {
    if automatic_continuation {
        match conversation_id {
            Some(id) => interrupted.lock().await.contains(id),
            None => false,
        }
    } else if let Some(id) = conversation_id {
        interrupted.lock().await.remove(id);
        false
    } else {
        false
    }
}

fn expire_session_entries(sessions: &mut HashMap<String, SessionEntry>) {
    let now = Instant::now();
    sessions.retain(|_, entry| {
        entry.session.status() == ChatSessionStatus::Running
            || now.duration_since(entry.last_access) < CHAT_SESSION_TTL
    });
}

fn session_error_to_failure(error: ChatSessionError) -> kxai_protocol::ChatFailure {
    match error {
        ChatSessionError::Provider(failure) => failure,
        error => kxai_protocol::ChatFailure::invalid(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> ChatCompletionParams {
        ChatCompletionParams {
            profile_name: None,
            messages: Vec::new(),
            system_prompt: None,
            tools: Vec::new(),
            request_context: Default::default(),
        }
    }

    fn completion(content: &str) -> ChatCompletionResult {
        ChatCompletionResult {
            content: content.into(),
            reasoning: String::new(),
            reasoning_signature: None,
            provider_state: None,
            tool_calls: Vec::new(),
            token_usage: 1,
            telemetry: None,
        }
    }

    #[tokio::test]
    async fn multiple_attachments_receive_identical_ordered_deltas() {
        let session = Arc::new(ChatSession::new("shared".into(), request()));
        let (first_tx, mut first_rx) = mpsc::channel(8);
        let (second_tx, mut second_rx) = mpsc::channel(8);
        let first = tokio::spawn({
            let session = session.clone();
            async move { session.attach(0, first_tx).await }
        });
        let second = tokio::spawn({
            let session = session.clone();
            async move { session.attach(0, second_tx).await }
        });
        tokio::task::yield_now().await;

        session
            .publish(kxai_protocol::ChatStreamDelta::reasoning("thought"))
            .await;
        session
            .publish(kxai_protocol::ChatStreamDelta::content("answer"))
            .await;
        session.finish(Ok(completion("answer"))).await;

        let first_deltas = vec![
            first_rx.recv().await.unwrap(),
            first_rx.recv().await.unwrap(),
        ];
        let second_deltas = vec![
            second_rx.recv().await.unwrap(),
            second_rx.recv().await.unwrap(),
        ];
        assert_eq!(first_deltas, second_deltas);
        assert_eq!(
            first_deltas
                .iter()
                .map(|delta| delta.cursor)
                .collect::<Vec<_>>(),
            vec![0, 1]
        );
        assert_eq!(first.await.unwrap().unwrap().content, "answer");
        assert_eq!(second.await.unwrap().unwrap().content, "answer");
    }

    #[tokio::test]
    async fn late_attachment_replays_from_cursor_without_duplicates() {
        let session = Arc::new(ChatSession::new("late".into(), request()));
        session
            .publish(kxai_protocol::ChatStreamDelta::content("zero"))
            .await;
        session
            .publish(kxai_protocol::ChatStreamDelta::content("one"))
            .await;
        session.finish(Ok(completion("done"))).await;

        let (output, mut deltas) = mpsc::channel(8);
        let result = session.attach(1, output).await.unwrap();
        let delta = deltas.recv().await.unwrap();
        assert_eq!(delta.cursor, 1);
        assert_eq!(delta.content, "one");
        assert!(deltas.recv().await.is_none());
        assert_eq!(result.content, "done");
    }

    #[tokio::test]
    async fn detached_client_does_not_terminate_session() {
        let session = Arc::new(ChatSession::new("survives".into(), request()));
        let (closed_output, closed_receiver) = mpsc::channel(1);
        drop(closed_receiver);
        let detached = tokio::spawn({
            let session = session.clone();
            async move { session.attach(0, closed_output).await }
        });
        tokio::task::yield_now().await;

        session
            .publish(kxai_protocol::ChatStreamDelta::content("before reconnect"))
            .await;
        assert!(matches!(
            detached.await.unwrap(),
            Err(ChatSessionError::Detached)
        ));
        assert_eq!(session.status(), ChatSessionStatus::Running);

        session
            .publish(kxai_protocol::ChatStreamDelta::content("after reconnect"))
            .await;
        session.finish(Ok(completion("complete"))).await;
        let (output, mut deltas) = mpsc::channel(8);
        let result = session.attach(0, output).await.unwrap();
        assert_eq!(deltas.recv().await.unwrap().content, "before reconnect");
        assert_eq!(deltas.recv().await.unwrap().content, "after reconnect");
        assert_eq!(result.content, "complete");
    }

    #[tokio::test]
    async fn slow_attachment_does_not_block_delta_production() {
        let session = Arc::new(ChatSession::new("slow".into(), request()));
        let (output, receiver) = mpsc::channel(1);
        let attachment = tokio::spawn({
            let session = session.clone();
            async move { session.attach(0, output).await }
        });
        tokio::task::yield_now().await;

        tokio::time::timeout(Duration::from_secs(1), async {
            for index in 0..300 {
                session
                    .publish(kxai_protocol::ChatStreamDelta::content(index.to_string()))
                    .await;
            }
        })
        .await
        .expect("slow attachment must not backpressure provider production");

        drop(receiver);
        assert!(matches!(
            attachment.await.unwrap(),
            Err(ChatSessionError::Detached)
        ));
    }

    #[tokio::test]
    async fn replay_gap_is_reported_explicitly() {
        let session = ChatSession::new("bounded".into(), request());
        for index in 0..=CHAT_SESSION_REPLAY_CAPACITY {
            session
                .publish(kxai_protocol::ChatStreamDelta::content(index.to_string()))
                .await;
        }
        let (output, _receiver) = mpsc::channel(1);

        assert!(matches!(
            session.attach(0, output).await,
            Err(ChatSessionError::ReplayGap {
                requested: 0,
                oldest: 1
            })
        ));
    }

    #[tokio::test]
    async fn finish_is_idempotent_when_called_sequentially() {
        let session = Arc::new(ChatSession::new("idempotent".into(), request()));
        let (output, mut deltas) = mpsc::channel(8);
        let attachment = tokio::spawn({
            let session = session.clone();
            async move { session.attach(0, output).await }
        });
        tokio::task::yield_now().await;

        session.finish(Ok(completion("first"))).await;
        session.finish(Ok(completion("second"))).await;

        let result = attachment.await.unwrap().unwrap();
        assert_eq!(result.content, "first");
    }

    #[tokio::test]
    async fn stored_task_abort_publishes_failure_once() {
        let session = Arc::new(ChatSession::new("cancel".into(), request()));
        let handle = tokio::spawn(async {
            tokio::time::sleep(Duration::from_secs(1000)).await;
        });
        session.store_task(handle).await;

        let (output, mut deltas) = mpsc::channel(8);
        let attachment = tokio::spawn({
            let session = session.clone();
            async move { session.attach(0, output).await }
        });
        tokio::task::yield_now().await;

        let handle = {
            let mut task = session.task.lock().await;
            task.take()
        };
        if let Some(handle) = handle {
            handle.abort();
        }
        session
            .finish(Err(kxai_protocol::ChatFailure::invalid(
                "chat session interrupted",
            )))
            .await;

        let result = attachment.await.unwrap();
        assert!(result.is_err());
        assert_eq!(session.status(), ChatSessionStatus::Failed);
    }

    #[tokio::test]
    async fn continuation_blocked_refuses_interrupted_conversation() {
        let interrupted: Arc<Mutex<HashSet<String>>> =
            Arc::new(Mutex::new(HashSet::from(["conv-1".into()])));
        let blocked = continuation_blocked(&interrupted, Some("conv-1"), true).await;
        assert!(blocked);
    }

    #[tokio::test]
    async fn continuation_not_blocked_for_untouched_conversation() {
        let interrupted: Arc<Mutex<HashSet<String>>> =
            Arc::new(Mutex::new(HashSet::from(["conv-1".into()])));
        let blocked = continuation_blocked(&interrupted, Some("conv-2"), true).await;
        assert!(!blocked);
    }

    #[tokio::test]
    async fn fresh_user_turn_clears_interrupted_marker() {
        let interrupted: Arc<Mutex<HashSet<String>>> =
            Arc::new(Mutex::new(HashSet::from(["conv-1".into()])));
        let blocked = continuation_blocked(&interrupted, Some("conv-1"), false).await;
        assert!(!blocked);
        let remaining = interrupted.lock().await.clone();
        assert!(!remaining.contains("conv-1"));
    }

    #[tokio::test]
    async fn continuation_without_conversation_id_is_never_blocked() {
        let interrupted: Arc<Mutex<HashSet<String>>> = Arc::new(Mutex::new(HashSet::new()));
        let blocked = continuation_blocked(&interrupted, None, true).await;
        assert!(!blocked);
    }
}
