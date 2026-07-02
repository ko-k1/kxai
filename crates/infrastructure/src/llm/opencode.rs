use async_trait::async_trait;
use kxai_shared::error::LLMError;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tokio::sync::Mutex;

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
    session_id: Mutex<Option<String>>,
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
            session_id: Mutex::new(None),
        }
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    async fn ensure_session(&self) -> Result<String, LLMError> {
        let mut guard = self.session_id.lock().await;
        if let Some(id) = guard.clone() {
            return Ok(id);
        }
        let id = self.create_session().await?;
        *guard = Some(id.clone());
        Ok(id)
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
        let session_id = self.ensure_session().await?;

        let url = format!("{}/session/{}/message", self.base_url, session_id);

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
        .await
        .inspect_err(|err| {
            if matches!(
                err,
                LLMError::ProviderError {
                    status_code: Some(404),
                    ..
                }
            ) {
                let _ = self.session_id.try_lock().map(|mut session| session.take());
            }
        })?;

        let msg_resp: MessageResponse =
            resp.json().await.map_err(|e| LLMError::InvalidResponse {
                reason: format!("failed to parse response: {e}"),
            })?;

        let content: String = msg_resp
            .parts
            .into_iter()
            .filter(|p| p.part_type == "text")
            .filter_map(|p| p.text)
            .collect::<Vec<_>>()
            .join("\n");

        let token_usage = msg_resp.info.tokens.unwrap_or((content.len() / 4) as u64);

        Ok(Response {
            content,
            token_usage,
            tool_calls: Vec::new(),
        })
    }
}
