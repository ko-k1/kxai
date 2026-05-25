use async_trait::async_trait;
use kxai_core::tool::ToolCall;
use kxai_shared::error::LLMError;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::time::{Duration, SystemTime};

use super::{Conversation, MessageRole, Response, SamplingBackend};

pub struct AnthropicConfig {
    pub api_key: String,
    pub model: String,
    pub max_tokens: u64,
    pub temperature: f64,
}

impl AnthropicConfig {
    pub fn validate(&self) -> Result<(), anyhow::Error> {
        if !(0.0..=2.0).contains(&self.temperature) {
            return Err(anyhow::anyhow!(
                "temperature must be between 0.0 and 2.0, got {}",
                self.temperature
            ));
        }
        let max_allowed = self.model_max_tokens();
        if self.max_tokens == 0 || self.max_tokens > max_allowed {
            return Err(anyhow::anyhow!(
                "max_tokens must be between 1 and {max_allowed} for model '{}', got {}",
                self.model,
                self.max_tokens
            ));
        }
        Ok(())
    }
}

pub struct AnthropicBackend {
    client: Client,
    api_key: String,
    model: String,
    max_tokens: u64,
    temperature: f64,
}

impl AnthropicConfig {
    fn model_max_tokens(&self) -> u64 {
        let model_lower = self.model.to_lowercase();
        if model_lower.contains("sonnet-4") || model_lower.contains("opus-4") {
            8192
        } else if model_lower.contains("sonnet-3.5") || model_lower.contains("opus-3") {
            8192
        } else if model_lower.contains("haiku-3.5") || model_lower.contains("haiku-4") {
            8192
        } else {
            4096
        }
    }
}

impl AnthropicBackend {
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
    #[serde(skip_serializing_if = "Option::is_none")]
    tools: Option<Vec<AnthropicToolDef>>,
}

#[derive(Serialize)]
struct AnthropicToolDef {
    name: String,
    description: String,
    input_schema: serde_json::Value,
}

#[derive(Serialize)]
struct AnthropicMessage {
    role: String,
    content: Vec<AnthropicContentBlock>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum AnthropicContentBlock {
    Text {
        r#type: String,
        text: String,
    },
    ToolUse {
        r#type: String,
        id: String,
        name: String,
        input: serde_json::Value,
    },
    ToolResult {
        r#type: String,
        tool_use_id: String,
        content: String,
    },
}

#[derive(Deserialize)]
struct AnthropicResponse {
    content: Vec<AnthropicContentBlockResponse>,
    #[serde(default)]
    usage: Option<AnthropicUsage>,
}

#[derive(Deserialize)]
struct AnthropicContentBlockResponse {
    #[serde(rename = "type")]
    block_type: String,
    text: Option<String>,
    id: Option<String>,
    name: Option<String>,
    input: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct AnthropicUsage {
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
}

fn convert_messages(msgs: &[super::Message]) -> Vec<AnthropicMessage> {
    let mut result: Vec<AnthropicMessage> = Vec::new();
    for m in msgs {
        match m.role {
            MessageRole::User => {
                result.push(AnthropicMessage {
                    role: "user".into(),
                    content: vec![AnthropicContentBlock::Text {
                        r#type: "text".into(),
                        text: m.content.clone(),
                    }],
                });
            }
            MessageRole::Assistant => {
                let mut blocks = Vec::new();
                if !m.content.is_empty() {
                    blocks.push(AnthropicContentBlock::Text {
                        r#type: "text".into(),
                        text: m.content.clone(),
                    });
                }
                for tc in &m.tool_calls {
                    blocks.push(AnthropicContentBlock::ToolUse {
                        r#type: "tool_use".into(),
                        id: tc.id.clone(),
                        name: tc.name.clone(),
                        input: tc.args.clone(),
                    });
                }
                if !blocks.is_empty() {
                    result.push(AnthropicMessage {
                        role: "assistant".into(),
                        content: blocks,
                    });
                }
            }
            MessageRole::Tool => {
                let tool_use_id = match &m.tool_call_id {
                    Some(id) if !id.is_empty() => id.clone(),
                    _ => {
                        tracing::warn!("MessageRole::Tool missing tool_call_id, skipping");
                        continue;
                    }
                };
                result.push(AnthropicMessage {
                    role: "user".into(),
                    content: vec![AnthropicContentBlock::ToolResult {
                        r#type: "tool_result".into(),
                        tool_use_id,
                        content: m.content.clone(),
                    }],
                });
            }
        }
    }
    result
}

#[async_trait]
impl SamplingBackend for AnthropicBackend {
    async fn think(&self, conversation: Conversation) -> Result<Response, LLMError> {
        let url = "https://api.anthropic.com/v1/messages";

        let messages = convert_messages(&conversation.messages);

        let max_tokens = if conversation.max_tokens > 0 {
            conversation.max_tokens
        } else {
            self.max_tokens
        };

        let tools = if conversation.tools.is_empty() {
            None
        } else {
            Some(
                conversation
                    .tools
                    .iter()
                    .map(|t| AnthropicToolDef {
                        name: t.name.clone(),
                        description: t.description.clone(),
                        input_schema: t.input_schema.clone(),
                    })
                    .collect(),
            )
        };

        let body = AnthropicRequest {
            model: self.model.clone(),
            max_tokens,
            messages,
            system: conversation.system_prompt,
            temperature: self.temperature,
            tools,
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

        let api_resp: AnthropicResponse =
            resp.json().await.map_err(|e| LLMError::InvalidResponse {
                reason: format!("failed to parse Anthropic response: {e}"),
            })?;

        let mut content = String::new();
        let mut tool_calls = Vec::new();

        for block in api_resp.content {
            match block.block_type.as_str() {
                "text" => {
                    if let Some(text) = block.text {
                        content.push_str(&text);
                    }
                }
                "tool_use" => {
                    if let (Some(id), Some(name)) = (block.id, block.name) {
                        let args = block.input.unwrap_or(serde_json::json!({}));
                        tool_calls.push(ToolCall { id, name, args });
                    }
                }
                _ => {}
            }
        }

        let token_usage = api_resp
            .usage
            .map(|u| u.input_tokens + u.output_tokens)
            .unwrap_or(0);

        Ok(Response {
            content,
            token_usage,
            tool_calls,
        })
    }
}
