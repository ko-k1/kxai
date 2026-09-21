//! Provider-neutral daemon chat use case.

mod agent;
mod session;

pub use session::ChatSessionError;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use koteli_core::chat::{
    CHAT_STREAM_CHANNEL_CAPACITY, ChatBackend, ChatFailure, ChatResponse, ChatStreamDelta,
};
use koteli_infrastructure::model::SamplingChatBackend;
use koteli_protocol::{
    ChatAgentConfirmParams, ChatAgentConfirmResult, ChatAgentStartParams, ChatCompletionDelta,
    ChatCompletionParams, ChatCompletionResult, ChatSessionCancelledResult, ChatSessionDelta,
    ChatSessionResolveResult, ChatSessionResult, ChatSessionStartResult, ChatSessionStatus,
};
use koteli_shared::error::LLMError;
use koteli_shared::task::ToolPermissions;
use tokio::sync::{Mutex, mpsc};
use uuid::Uuid;

use session::ChatSession;

use crate::ApplicationBehaviorFactory;
use crate::protocol_conversion::{
    chat_failure_from_core, chat_message_to_core, chat_request_to_core, chat_response_from_core,
    chat_stream_delta_from_core,
};

/// Describe an agent turn as the completion request it stands in for.
///
/// WHY: `chat_session.resolve` reports the pending request so a reconnecting
/// client can show what is running. An agent turn has no single provider
/// request, so it reports the turn's inputs instead.
fn agent_turn_request(params: &ChatAgentStartParams) -> ChatCompletionParams {
    ChatCompletionParams {
        profile_name: params.profile.clone(),
        messages: params.messages.clone(),
        system_prompt: params.system_prompt.clone(),
        tools: Vec::new(),
        request_context: koteli_protocol::LlmRequestContext {
            purpose: "chat_agent".into(),
            conversation_id: Some(params.conversation_id.clone()),
            ..koteli_protocol::LlmRequestContext::default()
        },
    }
}

/// Decide what one agent turn may touch.
///
/// A named profile's grant wins outright. Without one there is nothing to
/// inherit, so the turn falls back to the interactive chat tool set. Shell
/// stays off there: it is the one capability a per-call confirmation cannot
/// bound, so it has to be granted by name. Writes are still gated per call
/// unless the caller asked for `allow_destructive`.
fn turn_permissions(profile_grant: Option<ToolPermissions>) -> ToolPermissions {
    profile_grant.unwrap_or(ToolPermissions {
        read: true,
        write: true,
        bash: false,
        web: true,
    })
}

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
    /// Confirmation replies held by running daemon agent turns.
    pending_confirmations: agent::PendingConfirmations,
}

struct SessionEntry {
    session: Arc<ChatSession>,
    last_access: Instant,
}

impl ChatService {
    pub fn new(behaviors: Arc<ApplicationBehaviorFactory>) -> Self {
        Self {
            behaviors,
            sessions: Arc::new(Mutex::new(HashMap::new())),
            conversation_sessions: Arc::new(Mutex::new(HashMap::new())),
            conversation_interrupted: Arc::new(Mutex::new(HashSet::new())),
            pending_confirmations: Arc::new(Mutex::new(HashMap::new())),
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
    ) -> Result<ChatCompletionResult, koteli_protocol::ChatFailure> {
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
    ) -> Result<ChatCompletionResult, koteli_protocol::ChatFailure> {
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
                koteli_protocol::ChatFailure::invalid("conversation interrupted"),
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

    /// Run a full conversational agent turn inside the daemon.
    ///
    /// The turn owns tool execution against `params.root`: file writes, shell
    /// commands, and their transaction all happen here, not in the client. The
    /// returned session streams every step and survives the caller's exit.
    pub async fn start_agent_turn(
        &self,
        params: ChatAgentStartParams,
    ) -> Result<ChatSessionStartResult, ChatSessionError> {
        let resolved = self
            .behaviors
            .resolve_chat_backend(params.profile.as_deref())
            .await
            .map_err(|error| {
                ChatSessionError::Provider(koteli_protocol::ChatFailure::invalid(error.to_string()))
            })?;
        let permissions = turn_permissions(resolved.permissions);
        let tools = crate::chat_tools::per_agent_runtime(&params.root, permissions, None, None)
            .map_err(|error| {
                ChatSessionError::Provider(koteli_protocol::ChatFailure::invalid(error.to_string()))
            })?;
        let config = agent::turn_config(&params, resolved.prompt, resolved.context_window);
        let messages = params
            .messages
            .iter()
            .cloned()
            .map(chat_message_to_core)
            .collect();
        let prepared = agent::PreparedAgentTurn::new(resolved.backend, tools, config, messages);

        self.expire_sessions().await;
        let session = Arc::new(ChatSession::new(
            Uuid::now_v7().to_string(),
            agent_turn_request(&params),
        ));
        self.sessions.lock().await.insert(
            session.id.clone(),
            SessionEntry {
                session: session.clone(),
                last_access: Instant::now(),
            },
        );
        self.conversation_sessions
            .lock()
            .await
            .insert(params.conversation_id.clone(), session.id.clone());
        self.conversation_interrupted
            .lock()
            .await
            .remove(&params.conversation_id);

        let session_id = session.id.clone();
        let pending = self.pending_confirmations.clone();
        let session_for_task = session.clone();
        let handle = tokio::spawn(async move {
            agent::run_turn(
                prepared,
                session_for_task,
                pending,
                agent::CONFIRMATION_TIMEOUT,
            )
            .await
        });
        session.store_task(handle).await;

        Ok(ChatSessionStartResult {
            session_id,
            next_cursor: 0,
            status: ChatSessionStatus::Running,
        })
    }

    /// Answer one confirmation request parked by a running agent turn.
    pub async fn confirm_agent_tool(
        &self,
        params: ChatAgentConfirmParams,
    ) -> ChatAgentConfirmResult {
        agent::confirm(&self.pending_confirmations, params).await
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
        let snapshot = session.snapshot().await;
        let (result, failure) = match snapshot.terminal {
            Some(Ok(result)) => (Some(result), None),
            Some(Err(failure)) => (None, Some(failure)),
            None => (None, None),
        };
        Ok(ChatSessionResult {
            session_id: session.id.clone(),
            status: snapshot.status,
            next_cursor: snapshot.next_cursor,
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
        let interrupted = self
            .conversation_interrupted
            .lock()
            .await
            .contains(conversation_id);
        let session = self.session(&session_id).await?;
        let snapshot = session.snapshot().await;
        Ok(ChatSessionResolveResult {
            conversation_id: conversation_id.to_owned(),
            session_id: session.id.clone(),
            status: snapshot.status,
            next_cursor: snapshot.next_cursor,
            request: session.request.clone(),
            interrupted,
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
        Ok(ChatSessionCancelledResult {
            cancelled: session.interrupt().await,
        })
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

const CHAT_SESSION_TTL: Duration = Duration::from_secs(15 * 60);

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

fn session_error_to_failure(error: ChatSessionError) -> koteli_protocol::ChatFailure {
    match error {
        ChatSessionError::Provider(failure) => failure,
        error => koteli_protocol::ChatFailure::invalid(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn a_turn_without_a_profile_may_write_but_never_shells_out() {
        let fallback = turn_permissions(None);

        assert!(fallback.read);
        assert!(fallback.write, "interactive chat edits files");
        assert!(fallback.web);
        assert!(
            !fallback.bash,
            "shell is unbounded by confirmation, so it needs a named profile"
        );
    }

    #[test]
    fn a_named_profile_grant_is_used_verbatim() {
        let granted = ToolPermissions {
            read: true,
            write: false,
            bash: true,
            web: false,
        };

        let resolved = turn_permissions(Some(granted));

        assert_eq!(resolved, granted);
    }
}
