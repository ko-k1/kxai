use std::sync::Arc;
use std::sync::atomic::{AtomicU16, Ordering};

use async_trait::async_trait;
use kxai_client::DaemonClient;
use kxai_core::chat::{ChatBackend, ChatResponse};
use kxai_core::tool::{ChatMessage, ToolDef};
use kxai_shared::error::{LLMError, ProviderErrorKind};
use kxai_shared::protocol::ChatCompletionParams;
use kxai_shared::protocol::{ChatFailure, ChatStreamDelta, LlmRequestContext};
use tokio::sync::mpsc;

pub struct DaemonChatBackend {
    port: Arc<AtomicU16>,
    profile_name: String,
}

impl DaemonChatBackend {
    pub fn new(port: Arc<AtomicU16>, profile_name: impl Into<String>) -> Self {
        Self {
            port,
            profile_name: profile_name.into(),
        }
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
        let port = self.port.load(Ordering::Relaxed);
        if port == 0 {
            return Err(daemon_failure(
                "daemon not connected; start kxaid or reconnect from the TUI",
            ));
        }

        let mut client = DaemonClient::connect_to("127.0.0.1", port)
            .await
            .map_err(client_failure)?;
        client
            .chat_completion(ChatCompletionParams {
                profile_name: Some(self.profile_name.clone()),
                messages: messages.to_vec(),
                system_prompt: system_prompt.map(str::to_owned),
                tools: tools.to_vec(),
                request_context: request_context.clone(),
            })
            .await
            .map_err(client_failure)
    }

    async fn chat_with_context_stream(
        &self,
        messages: &[ChatMessage],
        system_prompt: Option<&str>,
        tools: &[ToolDef],
        request_context: &LlmRequestContext,
        stream_tx: mpsc::UnboundedSender<ChatStreamDelta>,
    ) -> Result<ChatResponse, ChatFailure> {
        let port = self.port.load(Ordering::Relaxed);
        if port == 0 {
            return Err(daemon_failure(
                "daemon not connected; start kxaid or reconnect from the TUI",
            ));
        }
        let mut client = DaemonClient::connect_to("127.0.0.1", port)
            .await
            .map_err(client_failure)?;
        client
            .chat_completion_stream(
                ChatCompletionParams {
                    profile_name: Some(self.profile_name.clone()),
                    messages: messages.to_vec(),
                    system_prompt: system_prompt.map(str::to_owned),
                    tools: tools.to_vec(),
                    request_context: request_context.clone(),
                },
                stream_tx,
            )
            .await
            .map_err(client_failure)
    }
}

fn client_failure(error: kxai_client::ClientError) -> ChatFailure {
    match error {
        kxai_client::ClientError::Chat(failure) => *failure,
        error => daemon_failure(error.to_string()),
    }
}

fn daemon_failure(message: impl Into<String>) -> ChatFailure {
    LLMError::provider_error("kxaid", ProviderErrorKind::Network, None, None, message).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use kxai_client::transport;
    use kxai_shared::protocol::{
        ChatCompletionDelta, ChatCompletionResult, ChatRetryStatus, RequestEnvelope,
        ResponseEnvelope,
    };
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn sends_chat_completion_to_current_daemon_port() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let value = transport::recv_frame(&mut stream).await.unwrap().unwrap();
            let request: RequestEnvelope = serde_json::from_value(value).unwrap();
            assert_eq!(request.method, "daemon_status");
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
            assert_eq!(request.method, "chat_completion");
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
        let backend = DaemonChatBackend::new(Arc::new(AtomicU16::new(port)), "architect");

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
        let backend = DaemonChatBackend::new(Arc::new(AtomicU16::new(0)), "architect");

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
            assert_eq!(request.method, "chat_completion_stream");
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
        let backend = DaemonChatBackend::new(Arc::new(AtomicU16::new(port)), "architect");
        let (stream_tx, mut stream_rx) = mpsc::unbounded_channel();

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
