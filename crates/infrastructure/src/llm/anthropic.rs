use async_trait::async_trait;
use kxai_core::tool::ToolCall;
use kxai_shared::context::{LlmUsage, LlmUsageStatus};
use kxai_shared::error::LLMError;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::time::Duration;

use super::http::send_with_retries;
use super::{Conversation, MessageRole, Response, SamplingBackend};

pub struct AnthropicConfig {
    pub base_url: String,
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
    base_url: String,
    api_key: String,
    model: String,
    max_tokens: u64,
    temperature: f64,
}

impl AnthropicConfig {
    fn model_max_tokens(&self) -> u64 {
        let model_lower = self.model.to_lowercase();
        let supports_extended_output = [
            "sonnet-4",
            "opus-4",
            "sonnet-3.5",
            "opus-3",
            "haiku-3.5",
            "haiku-4",
        ]
        .iter()
        .any(|model| model_lower.contains(model));

        if supports_extended_output { 8192 } else { 4096 }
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
            base_url: config.base_url.trim_end_matches('/').to_string(),
            api_key: config.api_key,
            model: config.model,
            max_tokens: config.max_tokens,
            temperature: config.temperature,
        })
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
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
    input_tokens: Option<u64>,
    #[serde(default)]
    output_tokens: Option<u64>,
    #[serde(default)]
    cache_creation_input_tokens: Option<u64>,
    #[serde(default)]
    cache_read_input_tokens: Option<u64>,
}

impl AnthropicUsage {
    fn normalized(self) -> LlmUsage {
        let total_tokens = match (self.input_tokens, self.output_tokens) {
            (Some(input), Some(output)) => Some(
                input
                    .saturating_add(output)
                    .saturating_add(self.cache_creation_input_tokens.unwrap_or_default())
                    .saturating_add(self.cache_read_input_tokens.unwrap_or_default()),
            ),
            _ => None,
        };
        LlmUsage {
            status: LlmUsageStatus::Exact,
            input_tokens: self.input_tokens,
            output_tokens: self.output_tokens,
            cached_input_tokens: self.cache_read_input_tokens,
            cache_write_tokens: self.cache_creation_input_tokens,
            reasoning_tokens: None,
            total_tokens,
        }
    }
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
        let url = format!("{}/v1/messages", self.base_url);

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

        let resp = send_with_retries("anthropic", &self.model, Duration::from_secs(180), || {
            self.client
                .post(&url)
                .header("x-api-key", &self.api_key)
                .header("anthropic-version", "2023-06-01")
                .json(&body)
        })
        .await?;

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

        let usage = api_resp
            .usage
            .map(AnthropicUsage::normalized)
            .unwrap_or_else(|| LlmUsage::estimated(0, content.len().div_ceil(4) as u64));
        let token_usage = usage.legacy_total();

        Ok(Response {
            content,
            token_usage,
            usage,
            tool_calls,
        })
    }
}

#[cfg(test)]
mod usage_tests {
    use super::*;

    #[test]
    fn normalizes_cache_create_and_read_tokens() {
        let usage: AnthropicUsage = serde_json::from_value(serde_json::json!({
            "input_tokens": 4,
            "output_tokens": 3,
            "cache_creation_input_tokens": 5,
            "cache_read_input_tokens": 7
        }))
        .unwrap();
        let usage = usage.normalized();
        assert_eq!(usage.status, LlmUsageStatus::Exact);
        assert_eq!(usage.cache_write_tokens, Some(5));
        assert_eq!(usage.cached_input_tokens, Some(7));
        assert_eq!(usage.total_tokens, Some(19));
    }
}
