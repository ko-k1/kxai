use async_trait::async_trait;
use kxai_application::protocol_conversion::{
    chat_failure_to_core, chat_request_from_core, chat_response_to_core, chat_stream_delta_to_core,
};
use kxai_client::DaemonClient;
use kxai_core::chat::{
    CHAT_STREAM_CHANNEL_CAPACITY, ChatBackend, ChatFailure, ChatResponse, ChatStreamDelta,
    LlmRequestContext,
};
use kxai_core::tool::{ChatMessage, ToolDef};
use kxai_shared::error::{LLMError, ProviderErrorKind};
use tokio::sync::mpsc;

use super::SharedDaemonEndpoint;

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
            daemon_failure("daemon not connected; start kxaid or reconnect from the TUI")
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
        let result = client
            .chat_completion_stream(
                chat_request_from_core(
                    Some(self.profile_name.clone()),
                    messages,
                    system_prompt,
                    tools,
                    request_context,
                ),
                wire_tx,
            )
            .await
            .map_err(client_failure)
            .map(chat_response_to_core);
        forwarder
            .await
            .map_err(|error| daemon_failure(format!("chat stream forwarder failed: {error}")))?;
        result
    }
}

fn client_failure(error: kxai_client::ClientError) -> ChatFailure {
    match error {
        kxai_client::ClientError::Chat(failure) => chat_failure_to_core(*failure),
        error => daemon_failure(error.to_string()),
    }
}

fn daemon_failure(message: impl Into<String>) -> ChatFailure {
    LLMError::provider_error("kxaid", ProviderErrorKind::Network, None, None, message).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use kxai_protocol::frame as transport;
    use kxai_protocol::{
        ChatCompletionDelta, ChatCompletionResult, ChatRetryStatus, DaemonEndpoint,
        RequestEnvelope, ResponseEnvelope, RpcMethod,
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
            let (mut stream, _) = listener.accept().await.unwrap();
            let status: RequestEnvelope =
                serde_json::from_value(transport::recv_frame(&mut stream).await.unwrap().unwrap())
                    .unwrap();
            transport::send_frame(
                &mut stream,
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
                serde_json::from_value(transport::recv_frame(&mut stream).await.unwrap().unwrap())
                    .unwrap();
            assert_eq!(request.method, RpcMethod::ChatCompletionStream.as_str());
            transport::send_frame(
                &mut stream,
                &ChatCompletionDelta {
                    request_id: request.id,
                    reasoning: "live thought".into(),
                    content: String::new(),
                    retry: None,
                },
            )
            .await
            .unwrap();
            transport::send_frame(
                &mut stream,
                &ChatCompletionDelta {
                    request_id: request.id,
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
                },
            )
            .await
            .unwrap();
            transport::send_frame(
                &mut stream,
                &ChatCompletionDelta {
                    request_id: request.id,
                    reasoning: String::new(),
                    content: "live answer".into(),
                    retry: None,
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
        let backend =
            DaemonChatBackend::new(shared_endpoint(DaemonEndpoint::loopback(port)), "architect");
        let (stream_tx, mut stream_rx) = mpsc::channel(CHAT_STREAM_CHANNEL_CAPACITY);

        let response = backend
            .chat_with_context_stream(
                &[ChatMessage::user("question")],
                None,
                &[],
                &LlmRequestContext::default(),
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
        server.await.unwrap();
    }
}
