use async_trait::async_trait;
use koteli_application::protocol_conversion::{
    chat_failure_to_core, chat_request_from_core, chat_request_to_core, chat_response_to_core,
    chat_stream_delta_to_core,
};
use koteli_client::{ClientError, DaemonClient};
use koteli_core::chat::{
    CHAT_EVENT_CHANNEL_CAPACITY, CHAT_STREAM_CHANNEL_CAPACITY, ChatBackend, ChatEvent, ChatFailure,
    ChatResponse, ChatStreamDelta, LlmRequestContext,
};
use koteli_core::tool::{ChatMessage, ToolDef};
use koteli_protocol::{
    ChatSessionCancelledResult, ChatSessionResolveResult, ChatSessionStatus, DaemonEndpoint,
};
use koteli_shared::error::{LLMError, ProviderErrorKind};
use tokio::sync::{mpsc, oneshot};

use super::{ChatSessionLedger, SharedDaemonEndpoint};
use crate::model::chat::AgentTurnResult;

pub(crate) struct LiveChatObservation {
    pub(crate) initial_messages: Vec<ChatMessage>,
    pub(crate) event_rx: mpsc::Receiver<ChatEvent>,
    pub(crate) result_rx: oneshot::Receiver<AgentTurnResult>,
    pub(crate) task: tokio::task::JoinHandle<()>,
    pub(crate) status: ChatSessionStatus,
}

pub struct DaemonChatBackend {
    endpoint: SharedDaemonEndpoint,
    profile_name: String,
}

impl DaemonChatBackend {
    pub fn new(endpoint: SharedDaemonEndpoint, profile_name: impl Into<String>) -> Self {
        Self {
            endpoint,
            profile_name: profile_name.into(),
        }
    }

    async fn connect(&self) -> Result<DaemonClient, ChatFailure> {
        let endpoint = self.endpoint.current().ok_or_else(|| {
            daemon_failure("daemon not connected; start kotelid or reconnect from the TUI")
        })?;
        DaemonClient::connect_endpoint(endpoint)
            .await
            .map_err(client_failure)
    }
}

#[async_trait]
impl ChatBackend for DaemonChatBackend {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        system_prompt: Option<&str>,
        tools: &[ToolDef],
    ) -> Result<ChatResponse, ChatFailure> {
        self.chat_with_context(
            messages,
            system_prompt,
            tools,
            &LlmRequestContext::default(),
        )
        .await
    }

    async fn chat_with_context(
        &self,
        messages: &[ChatMessage],
        system_prompt: Option<&str>,
        tools: &[ToolDef],
        request_context: &LlmRequestContext,
    ) -> Result<ChatResponse, ChatFailure> {
        let mut client = self.connect().await?;
        client
            .chat_completion(chat_request_from_core(
                Some(self.profile_name.clone()),
                messages,
                system_prompt,
                tools,
                request_context,
            ))
            .await
            .map_err(client_failure)
            .map(chat_response_to_core)
    }

    async fn chat_with_context_stream(
        &self,
        messages: &[ChatMessage],
        system_prompt: Option<&str>,
        tools: &[ToolDef],
        request_context: &LlmRequestContext,
        stream_tx: mpsc::Sender<ChatStreamDelta>,
    ) -> Result<ChatResponse, ChatFailure> {
        let mut client = self.connect().await?;
        let (wire_tx, mut wire_rx) = mpsc::channel(CHAT_STREAM_CHANNEL_CAPACITY);
        let forwarder = tokio::spawn(async move {
            while let Some(delta) = wire_rx.recv().await {
                if stream_tx
                    .send(chat_stream_delta_to_core(delta))
                    .await
                    .is_err()
                {
                    break;
                }
            }
        });
        let request = chat_request_from_core(
            Some(self.profile_name.clone()),
            messages,
            system_prompt,
            tools,
            request_context,
        );
        let result = match client.chat_session_start(request.clone()).await {
            Ok(started) => {
                // This turn renders the session's outcome itself: the live
                // monitor must never re-attach to it once the turn ends.
                if let Some(conversation_id) = request_context.conversation_id.as_deref() {
                    self.endpoint
                        .sessions()
                        .record(conversation_id, &started.session_id);
                }
                client
                    .chat_session_attach(started.session_id, started.next_cursor, wire_tx)
                    .await
            }
            Err(koteli_client::ClientError::Daemon {
                code: Some(koteli_protocol::ProtocolErrorCode::MethodNotFound),
                ..
            }) => {
                // Compatibility with daemons predating shared chat sessions.
                client.chat_completion_stream(request, wire_tx).await
            }
            Err(error) => Err(error),
        }
        .map_err(client_failure)
        .map(chat_response_to_core);
        forwarder
            .await
            .map_err(|error| daemon_failure(format!("chat stream forwarder failed: {error}")))?;
        result
    }
}

fn client_failure(error: koteli_client::ClientError) -> ChatFailure {
    match error {
        koteli_client::ClientError::Chat(failure) => chat_failure_to_core(*failure),
        error => daemon_failure(error.to_string()),
    }
}

fn daemon_failure(message: impl Into<String>) -> ChatFailure {
    LLMError::provider_error("kotelid", ProviderErrorKind::Network, None, None, message).into()
}

/// Resolve the conversation's newest daemon session and, when it holds
/// something this tab does not show, follow it.
///
/// Sessions this process already accounted for (its own turns, or ones it
/// followed to their end) are never observed again, and neither is a
/// stopped conversation's finished session: its owner recorded the
/// interruption, and replaying it only stacks a second marker.
pub(crate) async fn observe_live_conversation(
    endpoint: DaemonEndpoint,
    ledger: ChatSessionLedger,
    conversation_id: String,
    known_message_count: usize,
    resolve_attempts: usize,
) -> Result<Option<LiveChatObservation>, String> {
    let mut client = DaemonClient::connect_endpoint(endpoint)
        .await
        .map_err(|error| error.to_string())?;
    let mut binding = None;
    let resolve_attempts = resolve_attempts.max(1);
    for attempt in 0..resolve_attempts {
        let candidate = match client.chat_session_resolve(&conversation_id).await {
            Ok(binding) => binding,
            Err(koteli_client::ClientError::Daemon {
                code: Some(koteli_protocol::ProtocolErrorCode::MethodNotFound),
                ..
            }) => return Ok(None),
            Err(koteli_client::ClientError::Daemon {
                code: Some(koteli_protocol::ProtocolErrorCode::NotFound),
                ..
            }) if attempt + 1 < resolve_attempts => {
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                continue;
            }
            Err(koteli_client::ClientError::Daemon {
                code: Some(koteli_protocol::ProtocolErrorCode::NotFound),
                ..
            }) => return Ok(None),
            Err(error) => return Err(error.to_string()),
        };
        if ledger.is_accounted(&conversation_id, &candidate.session_id)
            || (candidate.interrupted && candidate.status != ChatSessionStatus::Running)
        {
            return Ok(None);
        }
        if candidate.status == ChatSessionStatus::Running {
            binding = Some(candidate);
            break;
        }
        let state = client
            .chat_session_get(candidate.session_id.clone())
            .await
            .map_err(|error| error.to_string())?;
        let should_replay = state
            .result
            .as_ref()
            .is_some_and(|result| !result.tool_calls.is_empty())
            || (state.failure.is_some() && known_message_count < candidate.request.messages.len())
            || (state.status == ChatSessionStatus::Completed
                && known_message_count < candidate.request.messages.len());
        if should_replay {
            binding = Some(candidate);
            break;
        }
        if attempt + 1 < resolve_attempts {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    }
    let Some(binding) = binding else {
        return Ok(None);
    };

    let (event_tx, event_rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    let (result_tx, result_rx) = oneshot::channel();
    let initial_messages = chat_request_to_core(binding.request.clone()).messages;
    let status = binding.status;
    let task = tokio::spawn(follow_live_conversation(
        client,
        ledger,
        conversation_id,
        binding,
        event_tx,
        result_tx,
    ));
    Ok(Some(LiveChatObservation {
        initial_messages,
        event_rx,
        result_rx,
        task,
        status,
    }))
}

async fn follow_live_conversation(
    mut client: DaemonClient,
    ledger: ChatSessionLedger,
    conversation_id: String,
    mut binding: ChatSessionResolveResult,
    event_tx: mpsc::Sender<ChatEvent>,
    result_tx: oneshot::Sender<AgentTurnResult>,
) {
    let mut total_usage = 0_u64;
    let mut result_tx = Some(result_tx);
    loop {
        // Followed to its end here (or detached by this tab's user, who then
        // sees the interruption marker): either way, never replayed again.
        ledger.record(&conversation_id, &binding.session_id);
        let started_at = std::time::Instant::now();
        let (delta_tx, mut delta_rx) = mpsc::channel(CHAT_STREAM_CHANNEL_CAPACITY);
        let attachment = client.chat_session_attach(binding.session_id.clone(), 0, delta_tx);
        let forward = async {
            while let Some(delta) = delta_rx.recv().await {
                if !forward_observed_delta(&event_tx, delta).await {
                    // Observer gone: keep draining so the attachment can
                    // finish instead of blocking on a full channel forever.
                    while delta_rx.recv().await.is_some() {}
                    return;
                }
            }
        };
        let (result, ()) = tokio::join!(attachment, forward);
        if event_tx.is_closed() {
            return;
        }
        let result = match result {
            Ok(result) => result,
            Err(error) if is_interrupted_error(&error) => {
                // The session ended because the user asked to cancel it:
                // surface it as an interruption marker rather than a
                // completed turn or a scary provider error.
                finish_observation_terminal(
                    &event_tx,
                    result_tx.take(),
                    &binding,
                    ChatFailure::invalid("chat session interrupted"),
                )
                .await;
                return;
            }
            Err(error) => {
                finish_observation_terminal(
                    &event_tx,
                    result_tx.take(),
                    &binding,
                    daemon_failure(error.to_string()),
                )
                .await;
                return;
            }
        };
        let response = chat_response_to_core(result);
        total_usage = total_usage.saturating_add(response.token_usage);
        if !response.reasoning.trim().is_empty() {
            let _ = event_tx
                .send(ChatEvent::ThoughtCompleted {
                    text: response.reasoning.clone(),
                    duration: started_at.elapsed(),
                })
                .await;
        }
        let _ = event_tx.send(ChatEvent::TokenUsage(total_usage)).await;
        if let Some(telemetry) = response.telemetry.clone() {
            let _ = event_tx.send(ChatEvent::LlmCallCompleted(telemetry)).await;
        }

        if response.tool_calls.is_empty() {
            let mut messages = chat_request_to_core(binding.request).messages;
            let mut assistant = ChatMessage::assistant(response.content);
            assistant.reasoning = response.reasoning;
            assistant.reasoning_signature = response.reasoning_signature;
            assistant.provider_state = response.provider_state;
            messages.push(assistant);
            if let Some(result_tx) = result_tx.take() {
                let _ = result_tx.send(AgentTurnResult {
                    messages,
                    failed_turn: None,
                });
            }
            let _ = event_tx.send(ChatEvent::Done).await;
            return;
        }

        let current_session_id = binding.session_id.clone();
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            // A dropped observation must not keep polling the daemon.
            if event_tx.is_closed() {
                return;
            }
            match client.chat_session_resolve(&conversation_id).await {
                Ok(next) if next.session_id != current_session_id => {
                    binding = next;
                    break;
                }
                // Stopped between tool-loop sessions: the daemon refuses the
                // continuation, so none will come. Without this the observer
                // spun forever and never showed the interruption marker.
                Ok(next) if next.interrupted => {
                    finish_observation_terminal(
                        &event_tx,
                        result_tx.take(),
                        &binding,
                        ChatFailure::invalid("chat session interrupted"),
                    )
                    .await;
                    return;
                }
                Ok(_) => {}
                Err(error) => {
                    finish_observation_terminal(
                        &event_tx,
                        result_tx.take(),
                        &binding,
                        daemon_failure(error.to_string()),
                    )
                    .await;
                    return;
                }
            }
        }
    }
}

/// Forward one observed stream delta; `false` once the observer is gone.
async fn forward_observed_delta(
    event_tx: &mpsc::Sender<ChatEvent>,
    delta: koteli_protocol::ChatStreamDelta,
) -> bool {
    let delta = chat_stream_delta_to_core(delta);
    if let Some(retry) = delta.retry
        && event_tx.send(ChatEvent::Retry(retry)).await.is_err()
    {
        return false;
    }
    if !delta.reasoning.is_empty()
        && event_tx
            .send(ChatEvent::ThoughtDelta(delta.reasoning))
            .await
            .is_err()
    {
        return false;
    }
    delta.content.is_empty() || event_tx.send(ChatEvent::Token(delta.content)).await.is_ok()
}

pub(crate) async fn cancel_live_conversation(
    endpoint: DaemonEndpoint,
    conversation_id: String,
) -> Result<ChatSessionCancelledResult, String> {
    let mut client = DaemonClient::connect_endpoint(endpoint)
        .await
        .map_err(|error| error.to_string())?;
    client
        .chat_session_cancel(conversation_id)
        .await
        .map_err(|error| error.to_string())
}

/// An observation ending in a client stop is a clean detach, not a provider
/// error.
fn is_interrupted_error(error: &ClientError) -> bool {
    crate::model::chat::is_interruption_message(&error.to_string())
}

/// Deliver an observation's terminal state: the request messages for state
/// sync plus a single error event. Callers choose the marker: cancellations
/// surface as interruptions (never a success footer), other failures wrapped
/// as daemon errors.
async fn finish_observation_terminal(
    event_tx: &mpsc::Sender<ChatEvent>,
    result_tx: Option<oneshot::Sender<AgentTurnResult>>,
    binding: &ChatSessionResolveResult,
    error: ChatFailure,
) {
    if let Some(result_tx) = result_tx {
        let messages = chat_request_to_core(binding.request.clone()).messages;
        let _ = result_tx.send(AgentTurnResult {
            messages,
            failed_turn: None,
        });
    }
    let _ = event_tx.send(ChatEvent::Error(error)).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use koteli_protocol::frame as transport;
    use koteli_protocol::{
        ChatCompletionResult, ChatRetryStatus, ChatSessionDelta, ChatSessionDeltaFrame,
        ChatSessionStartResult, ChatSessionStatus, DaemonEndpoint, RequestEnvelope,
        ResponseEnvelope, RpcMethod,
    };
    use tokio::net::TcpListener;

    fn shared_endpoint(endpoint: DaemonEndpoint) -> SharedDaemonEndpoint {
        let shared = SharedDaemonEndpoint::default();
        shared.replace(Some(endpoint));
        shared
    }

    #[tokio::test]
    async fn sends_chat_completion_to_current_daemon_endpoint() {
        let listener = TcpListener::bind("127.0.0.2:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let value = transport::recv_frame(&mut stream).await.unwrap().unwrap();
            let request: RequestEnvelope = serde_json::from_value(value).unwrap();
            assert_eq!(request.method, RpcMethod::DaemonStatus.as_str());
            transport::send_frame(
                &mut stream,
                &ResponseEnvelope::ok(
                    request.id,
                    serde_json::json!({
                        "running_tasks": 0,
                        "queued_tasks": 0,
                        "total_events": 0,
                        "uptime_secs": 0,
                    }),
                ),
            )
            .await
            .unwrap();

            let value = transport::recv_frame(&mut stream).await.unwrap().unwrap();
            let request: RequestEnvelope = serde_json::from_value(value).unwrap();
            assert_eq!(request.method, RpcMethod::ChatCompletion.as_str());
            assert_eq!(request.params["profile_name"], "architect");
            let response = ResponseEnvelope::ok(
                request.id,
                serde_json::to_value(ChatCompletionResult {
                    content: "remote answer".into(),
                    reasoning: String::new(),
                    reasoning_signature: None,
                    provider_state: None,
                    tool_calls: Vec::new(),
                    token_usage: 3,
                    telemetry: None,
                })
                .unwrap(),
            );
            transport::send_frame(&mut stream, &response).await.unwrap();
        });
        let backend = DaemonChatBackend::new(
            shared_endpoint(DaemonEndpoint::new("127.0.0.2", port)),
            "architect",
        );

        let response = backend
            .chat(&[ChatMessage::user("question")], Some("fallback"), &[])
            .await
            .unwrap();

        assert_eq!(response.content, "remote answer");
        assert_eq!(response.token_usage, 3);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn rejects_chat_without_a_daemon_endpoint() {
        let backend = DaemonChatBackend::new(SharedDaemonEndpoint::default(), "architect");

        let error = backend
            .chat(&[ChatMessage::user("question")], None, &[])
            .await
            .unwrap_err();

        assert!(error.to_string().contains("daemon not connected"));
    }

    #[tokio::test]
    async fn forwards_reasoning_deltas_before_the_final_response() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut control, _) = listener.accept().await.unwrap();
            let status: RequestEnvelope =
                serde_json::from_value(transport::recv_frame(&mut control).await.unwrap().unwrap())
                    .unwrap();
            transport::send_frame(
                &mut control,
                &ResponseEnvelope::ok(
                    status.id,
                    serde_json::json!({
                        "running_tasks": 0,
                        "queued_tasks": 0,
                        "total_events": 0,
                        "uptime_secs": 0,
                    }),
                ),
            )
            .await
            .unwrap();
            let request: RequestEnvelope =
                serde_json::from_value(transport::recv_frame(&mut control).await.unwrap().unwrap())
                    .unwrap();
            assert_eq!(request.method, RpcMethod::ChatSessionStart.as_str());
            transport::send_frame(
                &mut control,
                &ResponseEnvelope::ok(
                    request.id,
                    serde_json::to_value(ChatSessionStartResult {
                        session_id: "shared-session".into(),
                        next_cursor: 0,
                        status: ChatSessionStatus::Running,
                    })
                    .unwrap(),
                ),
            )
            .await
            .unwrap();

            let (mut stream, _) = listener.accept().await.unwrap();
            let request: RequestEnvelope =
                serde_json::from_value(transport::recv_frame(&mut stream).await.unwrap().unwrap())
                    .unwrap();
            assert_eq!(request.method, RpcMethod::ChatSessionAttach.as_str());
            transport::send_frame(
                &mut stream,
                &ChatSessionDeltaFrame {
                    request_id: request.id,
                    delta: ChatSessionDelta {
                        session_id: "shared-session".into(),
                        cursor: 0,
                        reasoning: "live thought".into(),
                        content: String::new(),
                        retry: None,
                        event: None,
                    },
                },
            )
            .await
            .unwrap();
            transport::send_frame(
                &mut stream,
                &ChatSessionDeltaFrame {
                    request_id: request.id,
                    delta: ChatSessionDelta {
                        session_id: "shared-session".into(),
                        cursor: 1,
                        reasoning: String::new(),
                        content: String::new(),
                        retry: Some(ChatRetryStatus {
                            attempt: 2,
                            max_attempts: 6,
                            delay_ms: 2_000,
                            kind: ProviderErrorKind::Network,
                            message: "network error".into(),
                            reset_partial: true,
                        }),
                        event: None,
                    },
                },
            )
            .await
            .unwrap();
            transport::send_frame(
                &mut stream,
                &ChatSessionDeltaFrame {
                    request_id: request.id,
                    delta: ChatSessionDelta {
                        session_id: "shared-session".into(),
                        cursor: 2,
                        reasoning: String::new(),
                        content: "live answer".into(),
                        retry: None,
                        event: None,
                    },
                },
            )
            .await
            .unwrap();
            transport::send_frame(
                &mut stream,
                &ResponseEnvelope::ok(
                    request.id,
                    serde_json::to_value(ChatCompletionResult {
                        content: "answer".into(),
                        reasoning: "live thought".into(),
                        reasoning_signature: None,
                        provider_state: None,
                        tool_calls: Vec::new(),
                        token_usage: 4,
                        telemetry: None,
                    })
                    .unwrap(),
                ),
            )
            .await
            .unwrap();
        });
        let endpoint = shared_endpoint(DaemonEndpoint::loopback(port));
        let backend = DaemonChatBackend::new(endpoint.clone(), "architect");
        let (stream_tx, mut stream_rx) = mpsc::channel(CHAT_STREAM_CHANNEL_CAPACITY);

        let response = backend
            .chat_with_context_stream(
                &[ChatMessage::user("question")],
                None,
                &[],
                &LlmRequestContext {
                    conversation_id: Some("conversation".into()),
                    ..LlmRequestContext::default()
                },
                stream_tx,
            )
            .await
            .unwrap();

        assert_eq!(
            stream_rx.recv().await,
            Some(ChatStreamDelta::reasoning("live thought"))
        );
        let retry = stream_rx.recv().await.unwrap().retry.unwrap();
        assert_eq!(retry.attempt, 2);
        assert!(retry.reset_partial);
        assert_eq!(
            stream_rx.recv().await,
            Some(ChatStreamDelta::content("live answer"))
        );
        assert_eq!(response.content, "answer");
        // The started session belongs to this turn: never re-observed.
        assert!(
            endpoint
                .sessions()
                .is_accounted("conversation", "shared-session")
        );
        server.await.unwrap();
    }

    #[tokio::test]
    async fn second_tui_observes_stream_resolved_from_persisted_session() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = DaemonEndpoint::loopback(listener.local_addr().unwrap().port());
        let server = tokio::spawn(async move {
            let (mut control, _) = listener.accept().await.unwrap();
            let status: RequestEnvelope =
                serde_json::from_value(transport::recv_frame(&mut control).await.unwrap().unwrap())
                    .unwrap();
            transport::send_frame(
                &mut control,
                &ResponseEnvelope::ok(
                    status.id,
                    serde_json::json!({
                        "running_tasks": 0,
                        "queued_tasks": 0,
                        "total_events": 0,
                        "uptime_secs": 0
                    }),
                ),
            )
            .await
            .unwrap();
            let early_resolve: RequestEnvelope =
                serde_json::from_value(transport::recv_frame(&mut control).await.unwrap().unwrap())
                    .unwrap();
            assert_eq!(early_resolve.method, RpcMethod::ChatSessionResolve.as_str());
            transport::send_frame(
                &mut control,
                &ResponseEnvelope::coded_err(
                    early_resolve.id,
                    koteli_protocol::ProtocolErrorCode::NotFound,
                    "binding is not registered yet",
                ),
            )
            .await
            .unwrap();
            let resolve: RequestEnvelope =
                serde_json::from_value(transport::recv_frame(&mut control).await.unwrap().unwrap())
                    .unwrap();
            assert_eq!(resolve.method, RpcMethod::ChatSessionResolve.as_str());
            transport::send_frame(
                &mut control,
                &ResponseEnvelope::ok(
                    resolve.id,
                    serde_json::to_value(ChatSessionResolveResult {
                        conversation_id: "persisted-session".into(),
                        session_id: "live-provider-call".into(),
                        status: ChatSessionStatus::Running,
                        next_cursor: 0,
                        request: koteli_protocol::ChatCompletionParams {
                            profile_name: Some("architect".into()),
                            messages: vec![koteli_protocol::ChatMessage::user("question")],
                            system_prompt: None,
                            tools: Vec::new(),
                            request_context: koteli_protocol::LlmRequestContext {
                                conversation_id: Some("persisted-session".into()),
                                ..Default::default()
                            },
                        },
                        interrupted: false,
                    })
                    .unwrap(),
                ),
            )
            .await
            .unwrap();

            let (mut attachment, _) = listener.accept().await.unwrap();
            let attach: RequestEnvelope = serde_json::from_value(
                transport::recv_frame(&mut attachment)
                    .await
                    .unwrap()
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(attach.method, RpcMethod::ChatSessionAttach.as_str());
            transport::send_frame(
                &mut attachment,
                &ChatSessionDeltaFrame {
                    request_id: attach.id,
                    delta: ChatSessionDelta {
                        session_id: "live-provider-call".into(),
                        cursor: 0,
                        reasoning: String::new(),
                        content: "live answer".into(),
                        retry: None,
                        event: None,
                    },
                },
            )
            .await
            .unwrap();
            transport::send_frame(
                &mut attachment,
                &ResponseEnvelope::ok(
                    attach.id,
                    serde_json::to_value(ChatCompletionResult {
                        content: "live answer".into(),
                        reasoning: String::new(),
                        reasoning_signature: None,
                        provider_state: None,
                        tool_calls: Vec::new(),
                        token_usage: 4,
                        telemetry: None,
                    })
                    .unwrap(),
                ),
            )
            .await
            .unwrap();
        });

        let observation = observe_live_conversation(
            endpoint,
            ChatSessionLedger::default(),
            "persisted-session".into(),
            1,
            20,
        )
        .await
        .unwrap()
        .unwrap();
        let LiveChatObservation {
            mut event_rx,
            result_rx,
            task,
            ..
        } = observation;
        let mut saw_live_answer = false;
        loop {
            match tokio::time::timeout(std::time::Duration::from_secs(2), event_rx.recv())
                .await
                .unwrap()
                .unwrap()
            {
                ChatEvent::Token(text) => saw_live_answer |= text == "live answer",
                ChatEvent::Done => break,
                _ => {}
            }
        }
        let result = result_rx.await.unwrap();
        assert!(saw_live_answer);
        assert_eq!(result.messages.len(), 2);
        assert_eq!(result.messages[1].content, "live answer");
        task.await.unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn cancelled_observation_surfaces_interrupted_error_not_done() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = DaemonEndpoint::loopback(listener.local_addr().unwrap().port());
        let server = tokio::spawn(async move {
            let (mut control, _) = listener.accept().await.unwrap();
            // Daemon status probe.
            let status: RequestEnvelope =
                serde_json::from_value(transport::recv_frame(&mut control).await.unwrap().unwrap())
                    .unwrap();
            transport::send_frame(
                &mut control,
                &ResponseEnvelope::ok(
                    status.id,
                    serde_json::json!({
                        "running_tasks": 0,
                        "queued_tasks": 0,
                        "total_events": 0,
                        "uptime_secs": 0
                    }),
                ),
            )
            .await
            .unwrap();
            // Resolve reports a still-running session.
            let resolve: RequestEnvelope =
                serde_json::from_value(transport::recv_frame(&mut control).await.unwrap().unwrap())
                    .unwrap();
            assert_eq!(resolve.method, RpcMethod::ChatSessionResolve.as_str());
            transport::send_frame(
                &mut control,
                &ResponseEnvelope::ok(
                    resolve.id,
                    serde_json::to_value(ChatSessionResolveResult {
                        conversation_id: "cancelled-session".into(),
                        session_id: "cancelled-provider-call".into(),
                        status: ChatSessionStatus::Running,
                        next_cursor: 0,
                        request: koteli_protocol::ChatCompletionParams {
                            profile_name: Some("architect".into()),
                            messages: vec![koteli_protocol::ChatMessage::user("question")],
                            system_prompt: None,
                            tools: Vec::new(),
                            request_context: koteli_protocol::LlmRequestContext {
                                conversation_id: Some("cancelled-session".into()),
                                ..Default::default()
                            },
                        },
                        interrupted: false,
                    })
                    .unwrap(),
                ),
            )
            .await
            .unwrap();

            // The attach then fails because the session was cancelled.
            let (mut attachment, _) = listener.accept().await.unwrap();
            let attach: RequestEnvelope = serde_json::from_value(
                transport::recv_frame(&mut attachment)
                    .await
                    .unwrap()
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(attach.method, RpcMethod::ChatSessionAttach.as_str());
            transport::send_frame(
                &mut attachment,
                &ResponseEnvelope::coded_err(
                    attach.id,
                    koteli_protocol::ProtocolErrorCode::Conflict,
                    "chat session interrupted",
                ),
            )
            .await
            .unwrap();
        });

        let observation = observe_live_conversation(
            endpoint,
            ChatSessionLedger::default(),
            "cancelled-session".into(),
            1,
            20,
        )
        .await
        .unwrap()
        .unwrap();
        let LiveChatObservation {
            mut event_rx,
            result_rx,
            task,
            ..
        } = observation;
        let mut saw_interrupted_error = false;
        let mut saw_done = false;
        loop {
            match tokio::time::timeout(std::time::Duration::from_secs(2), event_rx.recv())
                .await
                .unwrap()
            {
                Some(ChatEvent::Error(error)) => {
                    saw_interrupted_error |= error.to_string().contains("interrupted");
                    break;
                }
                Some(ChatEvent::Done) => {
                    saw_done = true;
                    break;
                }
                Some(_) => {}
                None => break,
            }
        }
        // A cancelled observation must not masquerade as a success footer.
        assert!(!saw_done);
        assert!(saw_interrupted_error);
        let result = result_rx.await.unwrap();
        assert_eq!(result.messages.len(), 1);
        task.await.unwrap();
        server.await.unwrap();
    }

    #[test]
    fn interrupted_error_detects_user_cancellation_failure() {
        let chat = ClientError::Chat(Box::new(koteli_protocol::ChatFailure::invalid(
            "chat session interrupted",
        )));
        assert!(is_interrupted_error(&chat));
    }

    #[test]
    fn interrupted_error_ignores_unrelated_failures() {
        let chat = ClientError::Chat(Box::new(koteli_protocol::ChatFailure::invalid(
            "upstream provider refused",
        )));
        assert!(!is_interrupted_error(&chat));
        let network = ClientError::Daemon {
            code: None,
            message: "connection reset".to_string(),
        };
        assert!(!is_interrupted_error(&network));
    }

    async fn answer_status_probe(stream: &mut tokio::net::TcpStream) {
        let status: RequestEnvelope =
            serde_json::from_value(transport::recv_frame(stream).await.unwrap().unwrap()).unwrap();
        transport::send_frame(
            stream,
            &ResponseEnvelope::ok(
                status.id,
                serde_json::json!({
                    "running_tasks": 0,
                    "queued_tasks": 0,
                    "total_events": 0,
                    "uptime_secs": 0
                }),
            ),
        )
        .await
        .unwrap();
    }

    async fn answer_resolve(
        stream: &mut tokio::net::TcpStream,
        session_id: &str,
        status: ChatSessionStatus,
        interrupted: bool,
    ) {
        let resolve: RequestEnvelope =
            serde_json::from_value(transport::recv_frame(stream).await.unwrap().unwrap()).unwrap();
        assert_eq!(resolve.method, RpcMethod::ChatSessionResolve.as_str());
        transport::send_frame(
            stream,
            &ResponseEnvelope::ok(
                resolve.id,
                serde_json::to_value(ChatSessionResolveResult {
                    conversation_id: "conversation".into(),
                    session_id: session_id.into(),
                    status,
                    next_cursor: 0,
                    request: koteli_protocol::ChatCompletionParams {
                        profile_name: Some("architect".into()),
                        messages: vec![koteli_protocol::ChatMessage::user("question")],
                        system_prompt: None,
                        tools: Vec::new(),
                        request_context: koteli_protocol::LlmRequestContext {
                            conversation_id: Some("conversation".into()),
                            ..Default::default()
                        },
                    },
                    interrupted,
                })
                .unwrap(),
            ),
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn observer_never_replays_sessions_this_process_accounted_for() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = DaemonEndpoint::loopback(listener.local_addr().unwrap().port());
        let server = tokio::spawn(async move {
            let (mut control, _) = listener.accept().await.unwrap();
            answer_status_probe(&mut control).await;
            // The newest session is the dead one of this TUI's own
            // interrupted turn: failed, with more history than the tab.
            answer_resolve(
                &mut control,
                "own-session",
                ChatSessionStatus::Failed,
                false,
            )
            .await;
        });
        let ledger = ChatSessionLedger::default();
        ledger.record("conversation", "own-session");

        let observation = observe_live_conversation(endpoint, ledger, "conversation".into(), 0, 1)
            .await
            .unwrap();

        assert!(observation.is_none(), "own session must not be re-observed");
        server.await.unwrap();
    }

    #[tokio::test]
    async fn observer_skips_finished_sessions_of_a_stopped_conversation() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = DaemonEndpoint::loopback(listener.local_addr().unwrap().port());
        let server = tokio::spawn(async move {
            let (mut control, _) = listener.accept().await.unwrap();
            answer_status_probe(&mut control).await;
            // Another TUI's turn was stopped; its owner recorded the marker.
            answer_resolve(
                &mut control,
                "stopped-session",
                ChatSessionStatus::Completed,
                true,
            )
            .await;
        });

        let observation = observe_live_conversation(
            endpoint,
            ChatSessionLedger::default(),
            "conversation".into(),
            0,
            1,
        )
        .await
        .unwrap();

        assert!(observation.is_none());
        server.await.unwrap();
    }

    #[tokio::test]
    async fn observer_waiting_for_tool_continuation_stops_when_conversation_is_interrupted() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = DaemonEndpoint::loopback(listener.local_addr().unwrap().port());
        let server = tokio::spawn(async move {
            let (mut control, _) = listener.accept().await.unwrap();
            answer_status_probe(&mut control).await;
            answer_resolve(
                &mut control,
                "tool-round",
                ChatSessionStatus::Running,
                false,
            )
            .await;

            // The followed provider call ends by requesting a tool.
            let (mut attachment, _) = listener.accept().await.unwrap();
            let attach: RequestEnvelope = serde_json::from_value(
                transport::recv_frame(&mut attachment)
                    .await
                    .unwrap()
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(attach.method, RpcMethod::ChatSessionAttach.as_str());
            transport::send_frame(
                &mut attachment,
                &ResponseEnvelope::ok(
                    attach.id,
                    serde_json::to_value(ChatCompletionResult {
                        content: String::new(),
                        reasoning: String::new(),
                        reasoning_signature: None,
                        provider_state: None,
                        tool_calls: vec![koteli_protocol::ToolCall {
                            id: "call-1".into(),
                            name: "read_file".into(),
                            args: serde_json::json!({}),
                        }],
                        token_usage: 1,
                        telemetry: None,
                    })
                    .unwrap(),
                ),
            )
            .await
            .unwrap();

            // The owner is stopped while its tool runs: no next session will
            // ever start, and the daemon reports the conversation stopped.
            answer_resolve(
                &mut control,
                "tool-round",
                ChatSessionStatus::Completed,
                false,
            )
            .await;
            answer_resolve(
                &mut control,
                "tool-round",
                ChatSessionStatus::Completed,
                true,
            )
            .await;
        });

        let LiveChatObservation {
            mut event_rx,
            result_rx,
            task,
            ..
        } = observe_live_conversation(
            endpoint,
            ChatSessionLedger::default(),
            "conversation".into(),
            1,
            1,
        )
        .await
        .unwrap()
        .unwrap();

        let terminal = loop {
            match tokio::time::timeout(std::time::Duration::from_secs(5), event_rx.recv())
                .await
                .expect("observer must not wait forever")
            {
                Some(ChatEvent::Error(error)) => break Some(error.to_string()),
                Some(ChatEvent::Done) | None => break None,
                Some(_) => {}
            }
        };
        let terminal = terminal.expect("stop surfaces as an error terminal, not Done");
        assert!(crate::model::chat::is_interruption_message(&terminal));
        assert_eq!(result_rx.await.unwrap().messages.len(), 1);
        task.await.unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn followed_sessions_are_recorded_as_accounted() {
        let ledger = ChatSessionLedger::default();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = DaemonEndpoint::loopback(listener.local_addr().unwrap().port());
        let server = tokio::spawn(async move {
            let (mut control, _) = listener.accept().await.unwrap();
            answer_status_probe(&mut control).await;
            answer_resolve(&mut control, "followed", ChatSessionStatus::Running, false).await;
            let (mut attachment, _) = listener.accept().await.unwrap();
            let attach: RequestEnvelope = serde_json::from_value(
                transport::recv_frame(&mut attachment)
                    .await
                    .unwrap()
                    .unwrap(),
            )
            .unwrap();
            transport::send_frame(
                &mut attachment,
                &ResponseEnvelope::coded_err(
                    attach.id,
                    koteli_protocol::ProtocolErrorCode::Conflict,
                    "chat session interrupted",
                ),
            )
            .await
            .unwrap();
        });

        let observation =
            observe_live_conversation(endpoint, ledger.clone(), "conversation".into(), 1, 1)
                .await
                .unwrap()
                .unwrap();
        observation.task.await.unwrap();
        server.await.unwrap();

        assert!(ledger.is_accounted("conversation", "followed"));
    }
}
