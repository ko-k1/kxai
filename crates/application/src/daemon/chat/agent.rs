//! Daemon-owned conversational agent turns.
//!
//! WHY: a client used to own the tool loop, so closing it abandoned the turn
//! mid-way — after a write, before the commit. Running the loop here makes the
//! daemon the single owner of tool execution, and reuses the session replay so
//! a reconnecting client sees every step it missed.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use koteli_core::chat::{
    CHAT_STREAM_CHANNEL_CAPACITY, ChatConfig, ConfirmationAction, ConversationalAgent,
};
use koteli_core::tool::ChatRole;
use koteli_infrastructure::model::SamplingChatBackend;
use koteli_protocol::{
    ChatAgentConfirmParams, ChatAgentConfirmResult, ChatAgentEvent, ChatAgentStartParams,
    ChatCompletionResult,
};
use tokio::sync::{Mutex, mpsc, oneshot};

use super::session::ChatSession;
use crate::protocol_conversion::{
    chat_agent_event_from_core, chat_failure_from_core, confirmation_action_to_core,
};

/// Confirmation replies parked while a client decides, keyed by session and
/// confirmation id.
///
/// WHY: the core agent waits on a `oneshot::Sender` that cannot be serialized.
/// It stays here; the client answers by id. Dropping an entry denies the call,
/// which is the safe default when a turn ends with a question outstanding.
pub(super) type PendingConfirmations =
    Arc<Mutex<HashMap<(String, String), oneshot::Sender<ConfirmationAction>>>>;

/// How long a parked confirmation waits before it is denied.
///
/// WHY: the core agent blocks on the reply channel. Without an expiry, a
/// client that asks for a destructive tool and then vanishes pins the turn's
/// task and its open workspace transaction forever. Denying on expiry ends
/// the turn the same way an explicit refusal would.
pub(super) const CONFIRMATION_TIMEOUT: Duration = Duration::from_secs(300);

/// Everything one agent turn needs, resolved before the task is spawned so a
/// configuration error fails the RPC instead of the session.
pub(super) struct PreparedAgentTurn {
    pub(super) agent: ConversationalAgent,
    pub(super) messages: Vec<koteli_core::tool::ChatMessage>,
}

impl PreparedAgentTurn {
    /// Build the agent and its workspace tools for `params`.
    pub(super) fn new(
        backend: Arc<dyn koteli_core::model::SamplingBackend>,
        tools: koteli_core::tool::AgentToolRuntime,
        config: ChatConfig,
        messages: Vec<koteli_core::tool::ChatMessage>,
    ) -> Self {
        Self {
            agent: ConversationalAgent::with_runtime(
                Arc::new(SamplingChatBackend(backend)),
                tools,
                config,
            ),
            messages,
        }
    }
}

/// Run one prepared turn to completion, publishing every step to `session`.
///
/// Returns nothing: the outcome is recorded on the session, so a client that
/// attaches after the turn ends still observes it.
pub(super) async fn run_turn(
    prepared: PreparedAgentTurn,
    session: Arc<ChatSession>,
    pending: PendingConfirmations,
    confirmation_timeout: Duration,
) {
    let PreparedAgentTurn {
        mut agent,
        messages,
    } = prepared;
    let (event_tx, mut event_rx) = mpsc::channel(CHAT_STREAM_CHANNEL_CAPACITY);

    let forward = {
        let session = session.clone();
        let pending = pending.clone();
        async move {
            while let Some(event) = event_rx.recv().await {
                let (wire, response) = chat_agent_event_from_core(event);
                // Park the reply channel *before* publishing, so a client that
                // answers the instant it sees the request finds it waiting.
                if let (ChatAgentEvent::ConfirmRequest { id, .. }, Some(response)) =
                    (&wire, response)
                {
                    let key = (session.id.clone(), id.clone());
                    pending.lock().await.insert(key.clone(), response);
                    expire_confirmation(pending.clone(), key, confirmation_timeout);
                }
                session.publish_event(wire).await;
            }
        }
    };

    let (outcome, ()) = tokio::join!(agent.process_prepared_turn(messages, event_tx), forward);

    // Drop any question the turn left unanswered: its sender is dead weight,
    // and keeping it would leak one entry per abandoned confirmation.
    pending
        .lock()
        .await
        .retain(|(session_id, _), _| session_id != &session.id);

    let terminal = match outcome {
        Ok(()) => Ok(final_result(&agent)),
        Err(failure) => Err(chat_failure_from_core(failure)),
    };
    session.finish(terminal).await;
}

/// Deny one confirmation if no client answers it in time.
///
/// Removing the entry drops its sender, which the core agent reads as a
/// refusal. A confirmation answered first leaves nothing to remove.
fn expire_confirmation(pending: PendingConfirmations, key: (String, String), after: Duration) {
    tokio::spawn(async move {
        tokio::time::sleep(after).await;
        pending.lock().await.remove(&key);
    });
}

/// Summarize a finished turn as the same result a bare completion returns.
///
/// WHY: attachments share one terminal value, and a client that joins late
/// reads the turn's answer from it rather than replaying every token.
fn final_result(agent: &ConversationalAgent) -> ChatCompletionResult {
    let last = agent
        .conversation
        .messages
        .iter()
        .rev()
        .find(|message| message.role == ChatRole::Assistant);
    ChatCompletionResult {
        content: last
            .map(|message| message.content.clone())
            .unwrap_or_default(),
        reasoning: last
            .map(|message| message.reasoning.clone())
            .unwrap_or_default(),
        reasoning_signature: None,
        provider_state: None,
        tool_calls: Vec::new(),
        token_usage: agent.token_usage,
        telemetry: None,
    }
}

/// Deliver one client's answer to a parked confirmation.
pub(super) async fn confirm(
    pending: &PendingConfirmations,
    params: ChatAgentConfirmParams,
) -> ChatAgentConfirmResult {
    let sender = pending
        .lock()
        .await
        .remove(&(params.session_id, params.confirmation_id));
    let delivered = match sender {
        // `send` fails when the turn stopped waiting, which is the same
        // observable outcome as never having been asked.
        Some(sender) => sender
            .send(confirmation_action_to_core(params.action))
            .is_ok(),
        None => false,
    };
    ChatAgentConfirmResult { delivered }
}

/// Resolve the effective agent configuration for one turn.
///
/// A named profile's prompt loses to an explicit override, because a client
/// that states a prompt is describing this turn, not the profile.
pub(super) fn turn_config(
    params: &ChatAgentStartParams,
    profile_prompt: Option<String>,
    context_window: Option<u64>,
) -> ChatConfig {
    let default = ChatConfig::default();
    ChatConfig {
        allow_destructive: params.allow_destructive,
        context_window,
        system_prompt: params
            .system_prompt
            .clone()
            .or(profile_prompt)
            .unwrap_or(default.system_prompt),
        ..default
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use async_trait::async_trait;
    use koteli_core::chat::{ChatBackend, ChatFailure};
    use koteli_core::model::ChatResponse;
    use koteli_core::tool::{ChatMessage, ToolCall, ToolDef};
    use koteli_protocol::{ChatCompletionParams, ChatConfirmationAction, LlmRequestContext};
    use koteli_shared::task::ToolPermissions;

    use super::*;
    use crate::chat_tools::{ChatWorkspaceStore, per_agent_runtime_with_shell};

    /// Asks for one `write_file`, then answers in text once it has a result.
    struct WritesThenAnswers {
        calls: AtomicUsize,
    }

    #[async_trait]
    impl ChatBackend for WritesThenAnswers {
        async fn chat(
            &self,
            _messages: &[ChatMessage],
            _system_prompt: Option<&str>,
            _tools: &[ToolDef],
        ) -> Result<ChatResponse, ChatFailure> {
            let first = self.calls.fetch_add(1, Ordering::SeqCst) == 0;
            Ok(ChatResponse {
                content: if first {
                    String::new()
                } else {
                    "wrote it".into()
                },
                tool_calls: if first {
                    vec![ToolCall {
                        id: "call-1".into(),
                        name: "write_file".into(),
                        args: serde_json::json!({
                            "path": "notes.txt",
                            "content": "from the daemon"
                        }),
                    }]
                } else {
                    Vec::new()
                },
                reasoning: String::new(),
                reasoning_signature: None,
                provider_state: None,
                token_usage: 0,
                telemetry: None,
            })
        }
    }

    fn turn(root: &tempfile::TempDir, allow_destructive: bool) -> PreparedAgentTurn {
        let tools = per_agent_runtime_with_shell(
            &root.path().to_string_lossy(),
            ToolPermissions {
                read: true,
                write: true,
                bash: false,
                web: false,
            },
            koteli_infrastructure::process::AgentShellMode::Disabled,
            None,
            ChatWorkspaceStore::WorkingTreeOnly,
            None,
        )
        .unwrap();
        PreparedAgentTurn {
            agent: ConversationalAgent::with_runtime(
                Arc::new(WritesThenAnswers {
                    calls: AtomicUsize::new(0),
                }),
                tools,
                ChatConfig {
                    allow_destructive,
                    ..ChatConfig::default()
                },
            ),
            messages: vec![ChatMessage::user("write notes")],
        }
    }

    fn session() -> Arc<ChatSession> {
        Arc::new(ChatSession::new(
            "session-1".into(),
            ChatCompletionParams {
                profile_name: None,
                messages: Vec::new(),
                system_prompt: None,
                tools: Vec::new(),
                request_context: LlmRequestContext::default(),
            },
        ))
    }

    /// Every agent event published to a finished session, in cursor order.
    async fn published(session: &Arc<ChatSession>) -> Vec<ChatAgentEvent> {
        let (tx, mut rx) = mpsc::channel(256);
        let attach = {
            let session = session.clone();
            tokio::spawn(async move { session.attach(0, tx).await })
        };
        let mut events = Vec::new();
        while let Some(delta) = rx.recv().await {
            if let Some(event) = delta.event {
                events.push(*event);
            }
        }
        let _ = attach.await;
        events
    }

    fn names(events: &[ChatAgentEvent]) -> Vec<String> {
        events
            .iter()
            .map(|event| {
                serde_json::to_value(event).unwrap()["event"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect()
    }

    #[tokio::test]
    async fn a_daemon_turn_executes_a_tool_against_the_workspace() {
        let root = tempfile::tempdir().unwrap();
        let session = session();
        let pending: PendingConfirmations = Arc::new(Mutex::new(HashMap::new()));

        run_turn(
            turn(&root, true),
            session.clone(),
            pending.clone(),
            CONFIRMATION_TIMEOUT,
        )
        .await;

        assert_eq!(
            std::fs::read_to_string(root.path().join("notes.txt")).unwrap(),
            "from the daemon",
            "the daemon, not the client, must have written the file"
        );
        let steps = names(&published(&session).await);
        assert!(steps.contains(&"tool_call_made".to_string()), "{steps:?}");
        assert!(steps.contains(&"tool_success".to_string()), "{steps:?}");
        assert!(pending.lock().await.is_empty());
    }

    #[tokio::test]
    async fn an_unanswered_confirmation_expires_and_denies_the_tool() {
        let root = tempfile::tempdir().unwrap();
        let session = session();
        let pending: PendingConfirmations = Arc::new(Mutex::new(HashMap::new()));

        // Nobody answers, so the parked sender expires and the call is denied.
        run_turn(
            turn(&root, false),
            session.clone(),
            pending.clone(),
            Duration::from_millis(50),
        )
        .await;

        let steps = names(&published(&session).await);
        assert!(steps.contains(&"confirm_request".to_string()), "{steps:?}");
        assert!(
            !root.path().join("notes.txt").exists(),
            "an unanswered confirmation must not write"
        );
        assert!(pending.lock().await.is_empty());
    }

    #[tokio::test]
    async fn a_confirmation_answered_by_id_reaches_the_parked_sender() {
        let root = tempfile::tempdir().unwrap();
        let session = session();
        let pending: PendingConfirmations = Arc::new(Mutex::new(HashMap::new()));
        let prepared = turn(&root, false);
        let running = tokio::spawn({
            let session = session.clone();
            let pending = pending.clone();
            async move { run_turn(prepared, session, pending, CONFIRMATION_TIMEOUT).await }
        });

        let confirmation_id = loop {
            tokio::task::yield_now().await;
            let parked = pending.lock().await.keys().next().cloned();
            if let Some((_, id)) = parked {
                break id;
            }
        };
        let answer = confirm(
            &pending,
            ChatAgentConfirmParams {
                session_id: session.id.clone(),
                confirmation_id,
                action: ChatConfirmationAction::AllowOnce,
            },
        )
        .await;
        running.await.unwrap();

        assert!(answer.delivered);
        let steps = names(&published(&session).await);
        assert!(steps.contains(&"tool_success".to_string()), "{steps:?}");
    }
}
