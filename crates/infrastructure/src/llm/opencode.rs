use async_trait::async_trait;
use futures::StreamExt;
use kxai_shared::context::{LlmUsage, LlmUsageStatus};
use kxai_shared::error::LLMError;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;

use super::http::{classify_reqwest_error, send_with_retries};
use super::{Conversation, MessageRole, Response, SamplingBackend, SseDecoder};

pub struct OpencodeConfig {
    pub base_url: String,
    pub password: String,
    pub model: String,
    pub max_tokens: u64,
    pub temperature: f64,
}

pub struct OpencodeBackend {
    client: Client,
    base_url: String,
    password: String,
    model: String,
    max_tokens: u64,
    temperature: f64,
}

impl OpencodeBackend {
    pub fn new(config: OpencodeConfig) -> Self {
        let client = Client::builder()
            .timeout(Duration::from_secs(120))
            .build()
            .expect("failed to create HTTP client");
        Self {
            client,
            base_url: config.base_url.trim_end_matches('/').to_string(),
            password: config.password,
            model: config.model,
            max_tokens: config.max_tokens,
            temperature: config.temperature,
        }
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    async fn create_session(&self) -> Result<String, LLMError> {
        #[derive(Serialize)]
        struct CreateSessionPayload;

        let url = format!("{}/session", self.base_url);
        let resp = send_with_retries("opencode", &self.model, Duration::from_secs(120), || {
            let mut req = self.client.post(&url).json(&CreateSessionPayload);
            if !self.password.is_empty() {
                req = req.basic_auth("opencode", Some(&self.password));
            }
            req
        })
        .await?;

        #[derive(Deserialize)]
        struct SessionResponse {
            id: String,
        }

        let session: SessionResponse =
            resp.json().await.map_err(|e| LLMError::InvalidResponse {
                reason: format!("failed to parse session response: {e}"),
            })?;

        Ok(session.id)
    }

    async fn delete_session(&self, session_id: &str) {
        let url = format!("{}/session/{session_id}", self.base_url);
        let mut request = self.client.delete(url);
        if !self.password.is_empty() {
            request = request.basic_auth("opencode", Some(&self.password));
        }
        if let Err(error) = request.send().await {
            tracing::warn!("failed to clean up OpenCode session {session_id}: {error}");
        }
    }

    async fn call_session(
        &self,
        session_id: &str,
        conversation: Conversation,
    ) -> Result<Response, LLMError> {
        let url = format!("{}/session/{session_id}/message", self.base_url);

        let mut parts = Vec::new();
        for msg in &conversation.messages {
            let prefix = match msg.role {
                MessageRole::User => "[User] ",
                MessageRole::Assistant => "[Assistant] ",
                MessageRole::Tool => "[Tool] ",
            };
            parts.push(MessagePart {
                part_type: "text".into(),
                text: format!("{}{}", prefix, msg.content),
            });
        }

        let max_tokens = if conversation.max_tokens > 0 {
            conversation.max_tokens
        } else {
            self.max_tokens
        };
        let body = MessageBody {
            model: self.model.clone(),
            system: conversation.system_prompt,
            parts,
            max_tokens,
            temperature: self.temperature,
        };
        let resp = send_with_retries("opencode", &self.model, Duration::from_secs(120), || {
            let mut req = self.client.post(&url).json(&body);
            if !self.password.is_empty() {
                req = req.basic_auth("opencode", Some(&self.password));
            }
            req
        })
        .await?;
        let msg_resp: MessageResponse =
            resp.json().await.map_err(|e| LLMError::InvalidResponse {
                reason: format!("failed to parse response: {e}"),
            })?;
        let content = msg_resp
            .parts
            .iter()
            .filter(|part| part.part_type == "text")
            .filter_map(|part| part.text.as_deref())
            .collect::<Vec<_>>()
            .join("\n");
        let reasoning = msg_resp
            .parts
            .iter()
            .filter(|part| part.part_type == "reasoning")
            .filter_map(|part| part.text.as_deref())
            .collect::<Vec<_>>()
            .join("\n");
        let usage = msg_resp.info.tokens.map_or_else(
            || LlmUsage::estimated(0, content.len().div_ceil(4) as u64),
            OpenCodeTokens::normalized,
        );

        Ok(Response {
            content,
            reasoning,
            reasoning_signature: None,
            token_usage: usage.legacy_total(),
            usage,
            tool_calls: Vec::new(),
        })
    }

    async fn subscribe_events(&self) -> Result<reqwest::Response, LLMError> {
        let url = format!("{}/event", self.base_url);
        send_with_retries("opencode", &self.model, Duration::from_secs(120), || {
            let mut request = self.client.get(&url);
            if !self.password.is_empty() {
                request = request.basic_auth("opencode", Some(&self.password));
            }
            request
        })
        .await
    }
}

#[derive(Serialize)]
struct MessageBody {
    model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    system: Option<String>,
    parts: Vec<MessagePart>,
    max_tokens: u64,
    temperature: f64,
}

#[derive(Serialize)]
struct MessagePart {
    #[serde(rename = "type")]
    part_type: String,
    text: String,
}

#[derive(Deserialize)]
struct MessageResponse {
    info: MessageInfo,
    parts: Vec<ResponsePart>,
}

#[derive(Deserialize)]
struct MessageInfo {
    #[serde(default)]
    tokens: Option<OpenCodeTokens>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum OpenCodeTokens {
    Total(u64),
    Detailed {
        input: u64,
        output: u64,
        reasoning: u64,
        cache: OpenCodeCacheTokens,
    },
}

#[derive(Deserialize)]
struct OpenCodeCacheTokens {
    read: u64,
    write: u64,
}

impl OpenCodeTokens {
    fn normalized(self) -> LlmUsage {
        match self {
            Self::Total(total) => LlmUsage {
                status: LlmUsageStatus::Exact,
                total_tokens: Some(total),
                ..LlmUsage::default()
            },
            Self::Detailed {
                input,
                output,
                reasoning,
                cache,
            } => LlmUsage {
                status: LlmUsageStatus::Exact,
                input_tokens: Some(input),
                output_tokens: Some(output),
                reasoning_tokens: Some(reasoning),
                cached_input_tokens: Some(cache.read),
                cache_write_tokens: Some(cache.write),
                total_tokens: Some(
                    input
                        .saturating_add(output)
                        .saturating_add(reasoning)
                        .saturating_add(cache.read)
                        .saturating_add(cache.write),
                ),
            },
        }
    }
}

#[derive(Deserialize)]
struct ResponsePart {
    #[serde(rename = "type")]
    part_type: String,
    text: Option<String>,
}

fn reasoning_delta(
    data: &str,
    session_id: &str,
    seen: &mut HashMap<String, String>,
) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(data).ok()?;
    let event = value.get("payload").unwrap_or(&value);
    if event["type"] != "message.part.updated" {
        return None;
    }
    let properties = &event["properties"];
    let part = &properties["part"];
    if part["sessionID"] != session_id || part["type"] != "reasoning" {
        return None;
    }
    let id = part["id"].as_str()?.to_string();
    let text = part["text"].as_str().unwrap_or_default().to_string();
    let previous = seen.insert(id, text.clone()).unwrap_or_default();
    properties["delta"]
        .as_str()
        .filter(|delta| !delta.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            text.strip_prefix(&previous)
                .filter(|delta| !delta.is_empty())
                .map(str::to_owned)
        })
}

#[async_trait]
impl SamplingBackend for OpencodeBackend {
    async fn think(&self, conversation: Conversation) -> Result<Response, LLMError> {
        let session_id = self.create_session().await?;
        let result = self.call_session(&session_id, conversation).await;
        self.delete_session(&session_id).await;
        result
    }

    async fn think_stream(
        &self,
        conversation: Conversation,
        token_tx: UnboundedSender<String>,
    ) -> Result<Response, LLMError> {
        let session_id = self.create_session().await?;
        let event_response = match self.subscribe_events().await {
            Ok(response) => response,
            Err(error) => {
                tracing::warn!(
                    "OpenCode event stream unavailable, using buffered response: {error}"
                );
                let result = self.call_session(&session_id, conversation).await;
                if let Ok(response) = &result
                    && !response.reasoning.is_empty()
                {
                    let _ = token_tx.send(response.reasoning.clone());
                }
                self.delete_session(&session_id).await;
                return result;
            }
        };

        let request = self.call_session(&session_id, conversation);
        tokio::pin!(request);
        let mut events = event_response.bytes_stream();
        let mut decoder = SseDecoder::default();
        let mut seen = HashMap::new();
        let result = loop {
            tokio::select! {
                result = &mut request => break result,
                chunk = events.next() => match chunk {
                    Some(Ok(chunk)) => {
                        for data in decoder.push(&chunk) {
                            if let Some(delta) = reasoning_delta(&data, &session_id, &mut seen) {
                                let _ = token_tx.send(delta);
                            }
                        }
                    }
                    Some(Err(error)) => {
                        tracing::warn!("OpenCode event stream ended early: {}", classify_reqwest_error(
                            "opencode",
                            &self.model,
                            Duration::from_secs(120),
                            &error,
                        ).error);
                        break request.await;
                    }
                    None => break request.await,
                },
            }
        };
        self.delete_session(&session_id).await;
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::Message;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    async fn read_request(stream: &mut TcpStream) -> (String, String) {
        let mut request = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            let read = stream.read(&mut chunk).await.unwrap();
            if read == 0 {
                break;
            }
            request.extend_from_slice(&chunk[..read]);
            let Some(header_end) = request.windows(4).position(|part| part == b"\r\n\r\n") else {
                continue;
            };
            let headers = String::from_utf8_lossy(&request[..header_end]);
            let content_length = headers
                .lines()
                .filter_map(|line| line.split_once(':'))
                .find_map(|(name, value)| {
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())
                        .flatten()
                })
                .unwrap_or_default();
            if request.len() >= header_end + 4 + content_length {
                break;
            }
        }
        let first = String::from_utf8_lossy(&request)
            .lines()
            .next()
            .unwrap_or_default()
            .to_string();
        let mut parts = first.split_whitespace();
        (
            parts.next().unwrap_or_default().to_string(),
            parts.next().unwrap_or_default().to_string(),
        )
    }

    #[tokio::test]
    async fn each_call_uses_and_cleans_up_a_distinct_remote_session() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let server_requests = Arc::clone(&requests);
        let server = tokio::spawn(async move {
            let mut next_session = 1;
            for _ in 0..6 {
                let (mut stream, _) = listener.accept().await.unwrap();
                let (method, path) = read_request(&mut stream).await;
                server_requests
                    .lock()
                    .unwrap()
                    .push((method.clone(), path.clone()));
                let body = if method == "POST" && path == "/session" {
                    let body = format!(r#"{{"id":"session-{next_session}"}}"#);
                    next_session += 1;
                    body
                } else if method == "POST" && path.ends_with("/message") {
                    r#"{"info":{"tokens":3},"parts":[{"type":"text","text":"ok"}]}"#.to_string()
                } else {
                    "{}".to_string()
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                stream.write_all(response.as_bytes()).await.unwrap();
            }
        });

        let backend = OpencodeBackend::new(OpencodeConfig {
            base_url: format!("http://{address}"),
            password: String::new(),
            model: "test".into(),
            max_tokens: 100,
            temperature: 0.0,
        });
        for _ in 0..2 {
            let response = backend
                .think(Conversation::new(None, vec![Message::user("hello")], 10))
                .await
                .unwrap();
            assert_eq!(response.content, "ok");
            assert_eq!(response.token_usage, 3);
        }
        server.await.unwrap();

        let requests = requests.lock().unwrap();
        assert_eq!(
            requests.as_slice(),
            &[
                ("POST".into(), "/session".into()),
                ("POST".into(), "/session/session-1/message".into()),
                ("DELETE".into(), "/session/session-1".into()),
                ("POST".into(), "/session".into()),
                ("POST".into(), "/session/session-2/message".into()),
                ("DELETE".into(), "/session/session-2".into()),
            ]
        );
    }

    #[test]
    fn extracts_incremental_reasoning_from_opencode_events() {
        let mut seen = HashMap::new();
        let event = |text: &str, delta: Option<&str>| {
            serde_json::json!({
                "type": "message.part.updated",
                "properties": {
                    "part": {
                        "id": "part-1",
                        "sessionID": "session-1",
                        "type": "reasoning",
                        "text": text
                    },
                    "delta": delta
                }
            })
            .to_string()
        };

        assert_eq!(
            reasoning_delta(&event("first", Some("first")), "session-1", &mut seen).as_deref(),
            Some("first")
        );
        assert_eq!(
            reasoning_delta(&event("first second", None), "session-1", &mut seen).as_deref(),
            Some(" second")
        );
        assert!(reasoning_delta(&event("other", None), "session-2", &mut seen).is_none());
    }

    #[test]
    fn accepts_current_opencode_token_breakdown() {
        let response: MessageResponse = serde_json::from_value(serde_json::json!({
            "info": {
                "tokens": {
                    "input": 10,
                    "output": 3,
                    "reasoning": 4,
                    "cache": { "read": 2, "write": 1 }
                }
            },
            "parts": []
        }))
        .unwrap();
        let usage = response.info.tokens.unwrap().normalized();
        assert_eq!(usage.reasoning_tokens, Some(4));
        assert_eq!(usage.total_tokens, Some(20));
    }
}
