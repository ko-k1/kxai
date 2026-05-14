use async_trait::async_trait;
use kxai_shared::error::LLMError;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::time::Duration;

use super::{Brain, Context, Response};

const TIMEOUT_SECS: u64 = 120;

pub struct OpenAiCompatConfig {
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    pub provider_name: String,
    pub temperature: f64,
}

impl OpenAiCompatConfig {
    pub fn validate(&self) -> Result<(), anyhow::Error> {
        if !(0.0..=2.0).contains(&self.temperature) {
            return Err(anyhow::anyhow!("temperature must be between 0.0 and 2.0, got {}", self.temperature));
        }
        Ok(())
    }
}

pub struct OpenAiCompatibleBrain {
    client: Client,
    base_url: String,
    api_key: String,
    model: String,
    provider_name: String,
    temperature: f64,
}

impl OpenAiCompatibleBrain {
    pub fn new(config: OpenAiCompatConfig) -> Result<Self, anyhow::Error> {
        config.validate()?;
        let client = Client::builder()
            .timeout(Duration::from_secs(TIMEOUT_SECS))
            .build()
            .map_err(|e| anyhow::anyhow!("failed to create HTTP client: {e}"))?;
        Ok(Self {
            client,
            base_url: config.base_url,
            api_key: config.api_key,
            model: config.model,
            provider_name: config.provider_name,
            temperature: config.temperature,
        })
    }
}

#[derive(Serialize)]
struct ChatRequest {
    model: String,
    messages: Vec<Message>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u64>,
    temperature: f64,
}

#[derive(Serialize)]
struct Message {
    role: String,
    content: String,
}

#[derive(Deserialize)]
struct ChatResponse {
    choices: Vec<Choice>,
    #[serde(default)]
    usage: Option<Usage>,
}

#[derive(Deserialize)]
struct Choice {
    message: ChoiceMessage,
}

#[derive(Deserialize)]
struct ChoiceMessage {
    content: Option<String>,
}

#[derive(Deserialize)]
struct Usage {
    #[serde(default)]
    total_tokens: u64,
    #[allow(dead_code)]
    #[serde(default)]
    prompt_tokens: u64,
    #[allow(dead_code)]
    #[serde(default)]
    completion_tokens: u64,
}

#[async_trait]
impl Brain for OpenAiCompatibleBrain {
    async fn think(&self, input: Context) -> Result<Response, LLMError> {
        let url = format!("{}/chat/completions", self.base_url.trim_end_matches('/'));

        let mut messages = Vec::new();
        if let Some(system) = &input.system_prompt {
            messages.push(Message {
                role: "system".into(),
                content: system.clone(),
            });
        }
        messages.push(Message {
            role: "user".into(),
            content: input.prompt,
        });

        let body = ChatRequest {
            model: self.model.clone(),
            messages,
            max_tokens: Some(input.max_tokens),
            temperature: self.temperature,
        };

        let mut req = self.client.post(&url).json(&body);

        if !self.api_key.is_empty() {
            req = req.header("Authorization", format!("Bearer {}", self.api_key));
        }

        let resp = req.send().await.map_err(|e| {
            if e.is_timeout() {
                LLMError::Timeout {
                    model: self.model.clone(),
                    duration: Duration::from_secs(120),
                }
            } else if e.is_connect() {
                LLMError::ProviderError {
                    provider: self.provider_name.clone(),
                    status_code: None,
                    message: format!("connection refused: {}", e),
                }
            } else {
                LLMError::ProviderError {
                    provider: self.provider_name.clone(),
                    status_code: None,
                    message: e.to_string(),
                }
            }
        })?;

        let status_code = resp.status().as_u16();
        let retry_after = resp.headers()
            .get("retry-after")
            .and_then(|h| h.to_str().ok())
            .and_then(|s| s.parse::<u64>().ok())
            .map(Duration::from_secs)
            .unwrap_or(Duration::from_secs(10));

        if !(200..300).contains(&status_code) {
            let body_text = resp.text().await.unwrap_or_else(|_| "no body".into());
            return if status_code == 429 {
                Err(LLMError::RateLimited { retry_after })
            } else {
                Err(LLMError::ProviderError {
                    provider: self.provider_name.clone(),
                    status_code: Some(status_code),
                    message: body_text,
                })
            };
        }

        let chat_resp: ChatResponse = resp.json().await.map_err(|e| LLMError::InvalidResponse {
            reason: format!("failed to parse response: {e}"),
        })?;

        let content = chat_resp
            .choices
            .into_iter()
            .next()
            .and_then(|c| c.message.content)
            .unwrap_or_default();

        let token_usage = chat_resp
            .usage
            .map(|u| u.total_tokens)
            .unwrap_or(0);

        Ok(Response {
            content,
            token_usage,
        })
    }
}
