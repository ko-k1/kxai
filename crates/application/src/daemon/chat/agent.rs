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
    CHAT_STREAM_CHANNEL_CAPACITY, ChatConfig, ConfirmationAction, ConversationalAgent, FailedTurn,
};
use koteli_core::tool::{ChatMessage, ChatRole};
use koteli_infrastructure::model::SamplingChatBackend;
use koteli_protocol::{
    ChatAgentConfirmParams, ChatAgentConfirmResult, ChatAgentEvent, ChatAgentStartParams,
    ChatCompletionResult,
};
use tokio::sync::{Mutex, mpsc, oneshot};

use super::coding_task::{DelegatedWork, ProgressSink};
use super::session::ChatSession;
use super::usage::ChatUsageTotals;
use crate::protocol_conversion::{
    chat_agent_event_from_core, chat_failure_from_core, chat_message_from_core,
    confirmation_action_to_core, failed_turn_from_core,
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

/// What one agent turn runs.
pub(super) enum AgentTurnInput {
    /// New messages appended to the history.
    Fresh(Vec<ChatMessage>),
    /// A turn that failed earlier, replayed against the same history.
    Retry(FailedTurn),
}

/// The conversation a turn continues.
pub(super) struct TurnHistory {
    pub(super) messages: Vec<ChatMessage>,
    pub(super) conversation_id: String,
    pub(super) previous_manifest: Option<koteli_shared::context::ContextManifest>,
}

/// Everything one agent turn needs, resolved before the task is spawned so a
/// configuration error fails the RPC instead of the session.
pub(super) struct PreparedAgentTurn {
    pub(super) agent: ConversationalAgent,
    pub(super) input: AgentTurnInput,
    /// Set once work this turn delegated may have been committed.
    pub(super) delegated: DelegatedWork,
    /// Where `run_coding_task` streams progress while it waits. Filled with
    /// the turn's event channel in `run_turn`; empty when nothing listens.
    progress: ProgressSink,
    /// Where the turn's provider calls are counted, and under which model.
    usage: ChatUsageTotals,
    model: String,
}

impl PreparedAgentTurn {
    /// Build the agent, seeded with `history`, around its workspace tools.
    pub(super) fn new(
        backend: Arc<dyn koteli_core::model::SamplingBackend>,
        tools: koteli_core::tool::AgentToolRuntime,
        config: ChatConfig,
        history: TurnHistory,
        input: AgentTurnInput,
    ) -> Self {
        Self::with_chat_backend(
            Arc::new(SamplingChatBackend(backend)),
            tools,
            config,
            history,
            input,
        )
    }

    fn with_chat_backend(
        backend: Arc<dyn koteli_core::chat::ChatBackend>,
        tools: koteli_core::tool::AgentToolRuntime,
        config: ChatConfig,
        history: TurnHistory,
        input: AgentTurnInput,
    ) -> Self {
        let mut agent = ConversationalAgent::with_runtime(backend, tools, config);
        // WHY: seeding the history, rather than prepending it to the turn,
        // puts the transaction boundary at this turn: a failure rolls back
        // only what this turn added.
        agent.conversation.messages = history.messages;
        agent.conversation.request_context.conversation_id = Some(history.conversation_id);
        agent.conversation.request_context.previous_manifest = history.previous_manifest;
        Self {
            agent,
            input,
            delegated: DelegatedWork::default(),
            progress: ProgressSink::default(),
            usage: ChatUsageTotals::default(),
            model: String::new(),
        }
    }

    /// Track the work this turn's `run_coding_task` delegates.
    pub(super) fn with_delegated_work(self, delegated: DelegatedWork) -> Self {
        Self { delegated, ..self }
    }

    /// Stream `run_coding_task` progress into the turn's event channel.
    pub(super) fn with_progress_sink(self, progress: ProgressSink) -> Self {
        Self { progress, ..self }
    }

    /// Count the turn's provider calls into `usage` under `model`.
    pub(super) fn with_usage(self, usage: ChatUsageTotals, model: String) -> Self {
        Self {
            usage,
            model,
            ..self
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
        input,
        delegated,
        progress,
        usage,
        model,
    } = prepared;
    let (event_tx, mut event_rx) = mpsc::channel(CHAT_STREAM_CHANNEL_CAPACITY);
    // Publish the channel before the turn starts: a delegation tool built for
    // this turn reads the sink the moment its call runs.
    progress.set(event_tx.clone()).await;

    let forward = {
        let session = session.clone();
        let pending = pending.clone();
        async move {
            // WHY announced on the bus: the confirmation itself reaches only
            // the clients attached to this turn, while every client's root
            // card should say the session waits for a human (ADR-0012).
            let mut awaiting = false;
            while let Some(event) = event_rx.recv().await {
                if let koteli_core::chat::ChatEvent::LlmCallCompleted(telemetry) = &event {
                    usage.record(&model, &telemetry.usage);
                }
                let (wire, response) = chat_agent_event_from_core(event);
                // Held back and published after the transcript; see below.
                if matches!(wire, ChatAgentEvent::Done) {
                    continue;
                }
                // Park the reply channel *before* publishing, so a client that
                // answers the instant it sees the request finds it waiting.
                if let (ChatAgentEvent::ConfirmRequest { id, .. }, Some(response)) =
                    (&wire, response)
                {
                    let key = (session.id.clone(), id.clone());
                    pending.lock().await.insert(key.clone(), response);
                    expire_confirmation(pending.clone(), key, confirmation_timeout);
                }
                match &wire {
                    ChatAgentEvent::ConfirmRequest { name, .. } => {
                        session.announce_awaiting(Some(name.clone())).await;
                        awaiting = true;
                    }
                    // The parked call ran, was denied, or expired: its
                    // result is the turn's next tool outcome.
                    ChatAgentEvent::ToolSuccess { .. } | ChatAgentEvent::ToolError { .. }
                        if awaiting =>
                    {
                        session.announce_awaiting(None).await;
                        awaiting = false;
                    }
                    _ => {}
                }
                session.publish_event(wire).await;
            }
        }
    };

    let turn = async {
        let outcome = match input {
            AgentTurnInput::Fresh(messages) => {
                agent.process_prepared_turn(messages, event_tx).await
            }
            AgentTurnInput::Retry(failed) => {
                agent.restore_failed_turn(failed);
                agent.retry_failed_turn(event_tx).await
            }
        };
        // Release the delegation progress sender before joining the
        // forwarder: its retained clone would otherwise keep the event
        // channel open and the join below would never complete.
        progress.clear().await;
        outcome
    };
    let (outcome, ()) = tokio::join!(turn, forward);

    // Drop any question the turn left unanswered: its sender is dead weight,
    // and keeping it would leak one entry per abandoned confirmation.
    forget_session(&pending, &session.id).await;

    // WHY: a delegated change is committed by the task pipeline, outside this
    // turn's transaction, so the rollback of a failed turn leaves it in the
    // workspace. Replaying the turn would run that work a second time.
    if delegated.committed() {
        agent.mark_retry_uncertain();
    }

    // INVARIANT: the transcript precedes `Done` and the terminal state, so a
    // client that sees the turn end already holds the history to continue
    // from — the rolled-back one, with its retry, when the turn failed.
    let messages = agent
        .conversation
        .messages
        .iter()
        .cloned()
        .map(chat_message_from_core)
        .collect();
    let failed_turn = agent.take_failed_turn().map(failed_turn_from_core);
    session
        .publish_event(ChatAgentEvent::Transcript {
            messages,
            failed_turn,
        })
        .await;
    let terminal = match outcome {
        Ok(()) => {
            session.publish_event(ChatAgentEvent::Done).await;
            Ok(final_result(&agent))
        }
        Err(failure) => Err(chat_failure_from_core(failure)),
    };
    session.finish(terminal).await;
}

/// Drop every confirmation `session_id` left parked.
///
/// Dropping a sender denies its call, so this is safe on any path that ends a
/// turn — normal completion or an interrupt that aborted the task mid-wait.
pub(super) async fn forget_session(pending: &PendingConfirmations, session_id: &str) {
    pending
        .lock()
        .await
        .retain(|(parked_session, _), _| parked_session != session_id);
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
/// The system prompt follows the same precedence as a plain completion, so a
/// profile means the same thing whichever path serves it. The context warning
/// fires at the daemon's configured `auto_compact_threshold`, the same value
/// clients read from status to decide when to compact.
pub(super) fn turn_config(
    params: &ChatAgentStartParams,
    profile_prompt: Option<String>,
    context_window: Option<u64>,
    auto_compact_threshold: u8,
) -> ChatConfig {
    let default = ChatConfig::default();
    let system_prompt =
        super::effective_system_prompt(profile_prompt.as_deref(), params.system_prompt.as_deref())
            .map_or(default.system_prompt.clone(), str::to_owned);
    ChatConfig {
        allow_destructive: params.allow_destructive,
        context_window,
        auto_compact_threshold,
        system_prompt,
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

    /// Refuses every request, so the turn ends in a failure.
    struct AlwaysFails;

    #[async_trait]
    impl ChatBackend for AlwaysFails {
        async fn chat(
            &self,
            _messages: &[ChatMessage],
            _system_prompt: Option<&str>,
            _tools: &[ToolDef],
        ) -> Result<ChatResponse, ChatFailure> {
            Err(ChatFailure::invalid("provider refused"))
        }
    }

    fn turn(root: &tempfile::TempDir, allow_destructive: bool) -> PreparedAgentTurn {
        turn_with(
            root,
            Arc::new(WritesThenAnswers {
                calls: AtomicUsize::new(0),
            }),
            allow_destructive,
        )
    }

    fn turn_with(
        root: &tempfile::TempDir,
        backend: Arc<dyn ChatBackend>,
        allow_destructive: bool,
    ) -> PreparedAgentTurn {
        turn_after(
            root,
            backend,
            allow_destructive,
            Vec::new(),
            AgentTurnInput::Fresh(vec![ChatMessage::user("write notes")]),
        )
    }

    /// A turn continuing `history`, built the way the daemon builds one.
    fn turn_after(
        root: &tempfile::TempDir,
        backend: Arc<dyn ChatBackend>,
        allow_destructive: bool,
        history: Vec<ChatMessage>,
        input: AgentTurnInput,
    ) -> PreparedAgentTurn {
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
            None,
        )
        .unwrap();
        PreparedAgentTurn::with_chat_backend(
            backend,
            tools,
            ChatConfig {
                allow_destructive,
                ..ChatConfig::default()
            },
            TurnHistory {
                messages: history,
                conversation_id: "conversation-1".into(),
                previous_manifest: None,
            },
            input,
        )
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

    /// Answers at once, reporting exact usage.
    struct AnswersWithUsage;

    #[async_trait]
    impl ChatBackend for AnswersWithUsage {
        async fn chat(
            &self,
            _messages: &[ChatMessage],
            _system_prompt: Option<&str>,
            _tools: &[ToolDef],
        ) -> Result<ChatResponse, ChatFailure> {
            Ok(ChatResponse {
                content: "done".into(),
                tool_calls: Vec::new(),
                reasoning: String::new(),
                reasoning_signature: None,
                provider_state: None,
                token_usage: 0,
                telemetry: Some(koteli_shared::context::LlmCallTelemetry {
                    usage: koteli_shared::context::LlmUsage {
                        status: koteli_shared::context::LlmUsageStatus::Exact,
                        input_tokens: Some(40),
                        output_tokens: Some(4),
                        ..Default::default()
                    },
                    ..Default::default()
                }),
            })
        }
    }

    #[tokio::test]
    async fn a_turn_counts_its_provider_calls() {
        let root = tempfile::tempdir().unwrap();
        let usage = ChatUsageTotals::default();

        run_turn(
            turn_with(&root, Arc::new(AnswersWithUsage), true)
                .with_usage(usage.clone(), "stub-model".into()),
            session(),
            Arc::new(Mutex::new(HashMap::new())),
            CONFIRMATION_TIMEOUT,
        )
        .await;

        let counted = usage.snapshot()["stub-model"];
        assert_eq!(
            (
                counted.model_calls,
                counted.estimated_calls,
                counted.input_tokens,
                counted.output_tokens
            ),
            (1, 0, 40, 4)
        );
    }

    #[tokio::test]
    async fn a_finished_turn_releases_its_delegation_progress_channel() {
        use crate::daemon::chat::coding_task::ProgressSink;

        let root = tempfile::tempdir().unwrap();
        let session = session();
        let pending: PendingConfirmations = Arc::new(Mutex::new(HashMap::new()));
        let progress = ProgressSink::default();

        run_turn(
            turn(&root, true).with_progress_sink(progress.clone()),
            session.clone(),
            pending.clone(),
            CONFIRMATION_TIMEOUT,
        )
        .await;

        assert!(
            !progress.is_set(),
            "the sink's retained sender would keep the event channel open \
             and wedge the turn's join with its forwarder"
        );
        assert!(pending.lock().await.is_empty());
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
        let events = published(&session).await;
        let steps = names(&events);
        assert!(steps.contains(&"tool_call_made".to_string()), "{steps:?}");
        assert!(steps.contains(&"tool_success".to_string()), "{steps:?}");
        assert!(pending.lock().await.is_empty());

        // The turn hands back the whole history, tool traffic included, so
        // the client's next turn does not forget what the tool returned — and
        // does so before `Done`, so a client that stops at the end has it.
        let [
            ..,
            ChatAgentEvent::Transcript {
                messages,
                failed_turn: None,
            },
            ChatAgentEvent::Done,
        ] = events.as_slice()
        else {
            panic!("a successful turn must end with its transcript, then done: {steps:?}");
        };
        let wire = serde_json::to_value(messages).unwrap();
        let roles: Vec<_> = messages.iter().map(|message| message.role).collect();
        assert_eq!(
            roles,
            [
                koteli_protocol::ChatRole::User,
                koteli_protocol::ChatRole::Assistant,
                koteli_protocol::ChatRole::Tool,
                koteli_protocol::ChatRole::Assistant,
            ]
        );
        assert_eq!(wire[1]["tool_calls"][0]["id"], "call-1");
        assert_eq!(wire[2]["tool_call_id"], "call-1");
        assert_eq!(wire[3]["content"], "wrote it");
    }

    #[tokio::test]
    async fn a_failed_turn_rolls_back_only_itself_and_hands_back_its_retry() {
        let root = tempfile::tempdir().unwrap();
        let session = session();
        let pending: PendingConfirmations = Arc::new(Mutex::new(HashMap::new()));
        let history = vec![
            ChatMessage::user("earlier"),
            ChatMessage::assistant("earlier answer"),
        ];

        run_turn(
            turn_after(
                &root,
                Arc::new(AlwaysFails),
                true,
                history.clone(),
                AgentTurnInput::Fresh(vec![ChatMessage::user("write notes")]),
            ),
            session.clone(),
            pending,
            CONFIRMATION_TIMEOUT,
        )
        .await;

        let events = published(&session).await;
        let steps = names(&events);
        let Some(ChatAgentEvent::Transcript {
            messages,
            failed_turn: Some(failed),
        }) = events.last()
        else {
            panic!("a failed turn must end with its rolled-back transcript: {steps:?}");
        };
        // The history survives; only the failed turn left it.
        let kept: Vec<_> = messages.iter().map(|m| m.content.as_str()).collect();
        assert_eq!(kept, ["earlier", "earlier answer"]);
        assert_eq!((failed.turn_start, failed.checkpoint_len), (2, 2));
        assert_eq!(failed.prepared[0].content, "write notes");
        assert!(failed.retry_allowed);
        assert!(!steps.contains(&"done".to_string()), "{steps:?}");
    }

    #[tokio::test]
    async fn a_failed_turn_whose_delegated_work_landed_is_not_retryable() {
        let root = tempfile::tempdir().unwrap();
        let session = session();
        let pending: PendingConfirmations = Arc::new(Mutex::new(HashMap::new()));
        let delegated = DelegatedWork::default();
        // What `run_coding_task` records once a delegated task merged.
        delegated.record();

        run_turn(
            turn_with(&root, Arc::new(AlwaysFails), true).with_delegated_work(delegated),
            session.clone(),
            pending,
            CONFIRMATION_TIMEOUT,
        )
        .await;

        let events = published(&session).await;
        let Some(ChatAgentEvent::Transcript {
            failed_turn: Some(failed),
            ..
        }) = events.last()
        else {
            panic!("a failed turn must end with its rolled-back transcript");
        };
        assert!(
            !failed.retry_allowed,
            "the delegated change survives the rollback, so a replay would repeat it"
        );
    }

    #[tokio::test]
    async fn a_retried_turn_replays_its_prepared_messages() {
        let root = tempfile::tempdir().unwrap();
        let session = session();
        let pending: PendingConfirmations = Arc::new(Mutex::new(HashMap::new()));
        let history = vec![ChatMessage::user("earlier")];

        run_turn(
            turn_after(
                &root,
                Arc::new(WritesThenAnswers {
                    calls: AtomicUsize::new(0),
                }),
                true,
                history.clone(),
                AgentTurnInput::Retry(FailedTurn::prepared(
                    vec![ChatMessage::user("write notes")],
                    history.len(),
                )),
            ),
            session.clone(),
            pending,
            CONFIRMATION_TIMEOUT,
        )
        .await;

        assert_eq!(
            std::fs::read_to_string(root.path().join("notes.txt")).unwrap(),
            "from the daemon"
        );
        let events = published(&session).await;
        let Some(ChatAgentEvent::Transcript {
            messages,
            failed_turn: None,
        }) = events.iter().rev().nth(1)
        else {
            panic!("a successful retry must publish its transcript before done");
        };
        let contents: Vec<_> = messages.iter().map(|m| m.content.as_str()).collect();
        assert_eq!(contents[..2], ["earlier", "write notes"]);
        assert_eq!(contents.last(), Some(&"wrote it"));
    }

    #[tokio::test]
    async fn forgetting_a_session_drops_only_its_own_confirmations() {
        let pending: PendingConfirmations = Arc::new(Mutex::new(HashMap::new()));
        let (mine, _mine_rx) = oneshot::channel();
        let (theirs, _theirs_rx) = oneshot::channel();
        pending
            .lock()
            .await
            .insert(("session-1".into(), "c1".into()), mine);
        pending
            .lock()
            .await
            .insert(("session-2".into(), "c1".into()), theirs);

        forget_session(&pending, "session-1").await;

        let remaining: Vec<_> = pending.lock().await.keys().cloned().collect();
        assert_eq!(remaining, [("session-2".to_string(), "c1".to_string())]);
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
    async fn a_parked_confirmation_is_announced_on_the_bus_until_its_call_settles() {
        use koteli_shared::event::Event;

        let root = tempfile::tempdir().unwrap();
        let bus = Arc::new(koteli_core::event::EventBus::new());
        let session = Arc::new(
            ChatSession::new(
                "session-1".into(),
                ChatCompletionParams {
                    profile_name: None,
                    messages: Vec::new(),
                    system_prompt: None,
                    tools: Vec::new(),
                    request_context: LlmRequestContext::default(),
                },
            )
            .announcing(super::super::session::TurnAnnouncer {
                events: crate::daemon::EventService::new(bus.clone()),
                session: "conversation".into(),
                turn_times: super::super::usage::ChatTurnTimes::default(),
            }),
        );

        // Nobody answers: the wait is announced, then cleared by the denial.
        run_turn(
            turn(&root, false),
            session.clone(),
            Arc::new(Mutex::new(HashMap::new())),
            Duration::from_millis(50),
        )
        .await;

        let waits: Vec<_> = bus
            .replay(koteli_core::event::EventCursor::START)
            .await
            .unwrap()
            .records
            .into_iter()
            .filter_map(|record| match record.event {
                Event::ChatTurnAwaiting {
                    session,
                    turn_id,
                    tool,
                } => {
                    assert_eq!(
                        (session.as_str(), turn_id.as_str()),
                        ("conversation", "session-1")
                    );
                    Some(tool)
                }
                _ => None,
            })
            .collect();
        assert_eq!(waits, [Some("write_file".to_string()), None]);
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
