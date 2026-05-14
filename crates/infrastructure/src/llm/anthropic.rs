use async_trait::async_trait;
use kxai_shared::error::LLMError;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::time::{Duration, SystemTime};

use super::{Brain, Context, Response};

pub struct AnthropicConfig {
    pub api_key: String,
    pub model: String,
    pub max_tokens: u64,
    pub temperature: f64,
}

impl AnthropicConfig {
    pub fn validate(&self) -> Result<(), anyhow::Error> {
        if !(0.0..=2.0).contains(&self.temperature) {
            return Err(anyhow::anyhow!("temperature must be between 0.0 and 2.0, got {}", self.temperature));
        }
        if self.max_tokens == 0 || self.max_tokens > 4096 {
            return Err(anyhow::anyhow!("max_tokens must be between 1 and 4096, got {}", self.max_tokens));
        }
        Ok(())
    }
}

pub struct AnthropicBrain {
    client: Client,
    api_key: String,
    model: String,
    max_tokens: u64,
    temperature: f64,
}

impl AnthropicBrain {
    pub fn new(config: AnthropicConfig) -> Result<Self, anyhow::Error> {
        config.validate()?;
        let client = Client::builder()
            .timeout(Duration::from_secs(180))
            .build()
            .map_err(|e| anyhow::anyhow!("failed to create HTTP client: {e}"))?;
        Ok(Self {
            client,
            api_key: config.api_key,
            model: config.model,
            max_tokens: config.max_tokens,
            temperature: config.temperature,
        })
    }
}

#[derive(Serialize)]
struct AnthropicRequest {
    model: String,
    max_tokens: u64,
    messages: Vec<AnthropicMessage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    system: Option<String>,
    temperature: f64,
}

#[derive(Serialize)]
struct AnthropicMessage {
    role: String,
    content: String,
}

#[derive(Deserialize)]
struct AnthropicResponse {
    content: Vec<AnthropicContent>,
    #[serde(default)]
    usage: Option<AnthropicUsage>,
}

#[derive(Deserialize)]
struct AnthropicContent {
    #[allow(dead_code)]
    #[serde(rename = "type")]
    content_type: Option<String>,
    text: Option<String>,
}

#[derive(Deserialize)]
struct AnthropicUsage {
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
}

#[async_trait]
impl Brain for AnthropicBrain {
    async fn think(&self, input: Context) -> Result<Response, LLMError> {
        let url = "https://api.anthropic.com/v1/messages";

        let messages = vec![AnthropicMessage {
            role: "user".into(),
            content: input.prompt,
        }];

        let body = AnthropicRequest {
            model: self.model.clone(),
            max_tokens: self.max_tokens,
            messages,
            system: input.system_prompt,
            temperature: self.temperature,
        };

        let resp = self
            .client
            .post(url)
            .header("x-api-key", &self.api_key)
            .header("anthropic-version", "2023-06-01")
            .json(&body)
            .send()
            .await
            .map_err(|e| {
                if e.is_timeout() {
                    LLMError::Timeout {
                        model: self.model.clone(),
                        duration: Duration::from_secs(180),
                    }
                } else if e.is_connect() {
                    LLMError::ProviderError {
                        provider: "anthropic".into(),
                        status_code: None,
                        message: format!("connection refused: {e}"),
                    }
                } else {
                    LLMError::ProviderError {
                        provider: "anthropic".into(),
                        status_code: None,
                        message: e.to_string(),
                    }
                }
            })?;

        let status_code = resp.status().as_u16();
        let retry_after = resp
            .headers()
            .get("retry-after")
            .and_then(|h| h.to_str().ok())
            .and_then(|s| {
                if let Ok(secs) = s.parse::<u64>() {
                    return Some(Duration::from_secs(secs));
                }

                if let Ok(time) = httpdate::parse_http_date(s) {
                    return Some(time.duration_since(SystemTime::now()).unwrap_or_default());
                }

                None
            })
            .unwrap_or(Duration::from_secs(10));

        if !(200..300).contains(&status_code) {
            let body_text = resp.text().await.unwrap_or_else(|_| "no body".into());
            return if status_code == 429 {
                Err(LLMError::RateLimited { retry_after })
            } else {
                Err(LLMError::ProviderError {
                    provider: "anthropic".into(),
                    status_code: Some(status_code),
                    message: body_text,
                })
            };
        }

        let api_resp: AnthropicResponse = resp.json().await.map_err(|e| {
            LLMError::InvalidResponse {
                reason: format!("failed to parse Anthropic response: {e}"),
            }
        })?;

        let content = api_resp
            .content
            .into_iter()
            .next()
            .and_then(|c| c.text)
            .unwrap_or_default();

        let token_usage = api_resp
            .usage
            .map(|u| u.input_tokens + u.output_tokens)
            .unwrap_or(0);

        Ok(Response {
            content,
            token_usage,
        })
    }
}
