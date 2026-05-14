use async_trait::async_trait;
use kxai_shared::error::LLMError;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::time::Duration;

use super::{Brain, Context, Response};

pub struct GeminiConfig {
    pub api_key: String,
    pub model: String,
    pub max_tokens: u64,
    pub temperature: f64,
}

pub struct GeminiBrain {
    client: Client,
    api_key: String,
    model: String,
    max_tokens: u64,
    temperature: f64,
}

impl GeminiBrain {
    pub fn new(config: GeminiConfig) -> Result<Self, anyhow::Error> {
        let client = Client::builder()
            .timeout(Duration::from_secs(120))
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
struct GeminiRequest {
    contents: Vec<GeminiContent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    system_instruction: Option<GeminiSystemInstruction>,
    generation_config: GeminiGenerationConfig,
}

#[derive(Serialize)]
struct GeminiContent {
    parts: Vec<GeminiPart>,
}

#[derive(Serialize)]
struct GeminiPart {
    text: String,
}

#[derive(Serialize)]
struct GeminiSystemInstruction {
    parts: Vec<GeminiPart>,
}

#[derive(Serialize)]
struct GeminiGenerationConfig {
    max_output_tokens: u64,
    temperature: f64,
}

#[derive(Deserialize)]
struct GeminiResponse {
    candidates: Vec<GeminiCandidate>,
    #[serde(default)]
    usage_metadata: Option<GeminiUsageMetadata>,
}

#[derive(Deserialize)]
struct GeminiCandidate {
    content: GeminiContentResponse,
}

#[derive(Deserialize)]
struct GeminiContentResponse {
    parts: Vec<GeminiPartResponse>,
}

#[derive(Deserialize)]
struct GeminiPartResponse {
    text: Option<String>,
}

#[derive(Deserialize)]
struct GeminiUsageMetadata {
    #[serde(default)]
    total_token_count: u64,
}

#[async_trait]
impl Brain for GeminiBrain {
    async fn think(&self, input: Context) -> Result<Response, LLMError> {
        let url = format!(
            "https://generativelanguage.googleapis.com/v1beta/models/{}:generateContent",
            self.model
        );

        let parts = vec![GeminiPart {
            text: input.prompt,
        }];

        let system_instruction = input.system_prompt.map(|sys| GeminiSystemInstruction {
            parts: vec![GeminiPart { text: sys }],
        });

        let body = GeminiRequest {
            contents: vec![GeminiContent { parts }],
            system_instruction,
            generation_config: GeminiGenerationConfig {
                max_output_tokens: self.max_tokens,
                temperature: self.temperature,
            },
        };

        let resp = self
            .client
            .post(&url)
            .header("x-goog-api-key", &self.api_key)
            .json(&body)
            .send()
            .await
            .map_err(|e| {
                if e.is_timeout() {
                    LLMError::Timeout {
                        model: self.model.clone(),
                        duration: Duration::from_secs(120),
                    }
                } else if e.is_connect() {
                    LLMError::ProviderError {
                        provider: "gemini".into(),
                        status_code: None,
                        message: format!("connection refused: {e}"),
                    }
                } else {
                    LLMError::ProviderError {
                        provider: "gemini".into(),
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
                    provider: "gemini".into(),
                    status_code: Some(status_code),
                    message: body_text,
                })
            };
        }

        let api_resp: GeminiResponse = resp.json().await.map_err(|e| {
            LLMError::InvalidResponse {
                reason: format!("failed to parse Gemini response: {e}"),
            }
        })?;

        let content = api_resp
            .candidates
            .into_iter()
            .next()
            .and_then(|c| c.content.parts.into_iter().next())
            .and_then(|p| p.text)
            .ok_or_else(|| LLMError::InvalidResponse {
                reason: "no candidates returned from Gemini API — possible content filtering".into(),
            })?;

        let token_usage = api_resp
            .usage_metadata
            .map(|u| u.total_token_count)
            .unwrap_or(0);

        Ok(Response {
            content,
            token_usage,
        })
    }
}
