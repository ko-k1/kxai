use async_trait::async_trait;
use kxai_shared::context::{LlmUsage, LlmUsageStatus};
use kxai_shared::error::LLMError;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::time::Duration;

use super::http::send_with_retries;
use super::{Conversation, MessageRole, Response, SamplingBackend};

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
            .into_iter()
            .filter(|part| part.part_type == "text")
            .filter_map(|part| part.text)
            .collect::<Vec<_>>()
            .join("\n");
        let usage = msg_resp.info.tokens.map_or_else(
            || LlmUsage::estimated(0, content.len().div_ceil(4) as u64),
            |tokens| LlmUsage {
                status: LlmUsageStatus::Exact,
                total_tokens: Some(tokens),
                ..LlmUsage::default()
            },
        );

        Ok(Response {
            content,
            token_usage: usage.legacy_total(),
            usage,
            tool_calls: Vec::new(),
        })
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
    tokens: Option<u64>,
}

#[derive(Deserialize)]
struct ResponsePart {
    #[serde(rename = "type")]
    part_type: String,
    text: Option<String>,
}

#[async_trait]
impl SamplingBackend for OpencodeBackend {
    async fn think(&self, conversation: Conversation) -> Result<Response, LLMError> {
        let session_id = self.create_session().await?;
        let result = self.call_session(&session_id, conversation).await;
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
}
