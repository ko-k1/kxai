use async_trait::async_trait;
use futures::StreamExt;
use kxai_core::tool::ToolCall;
use kxai_shared::context::{LlmUsage, LlmUsageStatus};
use kxai_shared::error::LLMError;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;

use super::http::{classify_reqwest_error, send_with_retries};
use super::{Conversation, MessageRole, Response, SamplingBackend, SseDecoder};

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

    fn request(&self, conversation: Conversation, stream: bool) -> AnthropicRequest {
        let max_tokens = if conversation.max_tokens > 0 {
            conversation.max_tokens
        } else {
            self.max_tokens
        };
        let thinking = self.thinking(max_tokens);
        AnthropicRequest {
            model: self.model.clone(),
            max_tokens,
            messages: convert_messages(&conversation.messages),
            system: conversation.system_prompt,
            temperature: thinking.is_none().then_some(self.temperature),
            tools: (!conversation.tools.is_empty()).then(|| {
                conversation
                    .tools
                    .into_iter()
                    .map(|tool| AnthropicToolDef {
                        name: tool.name,
                        description: tool.description,
                        input_schema: tool.input_schema,
                    })
                    .collect()
            }),
            thinking,
            stream,
        }
    }

    fn thinking(&self, max_tokens: u64) -> Option<AnthropicThinking> {
        let model = self.model.to_ascii_lowercase();
        if max_tokens <= 1024
            || !(model.contains("claude-4")
                || model.contains("sonnet-4")
                || model.contains("opus-4")
                || model.contains("haiku-4")
                || model.contains("claude-5")
                || model.contains("fable")
                || model.contains("mythos"))
        {
            return None;
        }
        let adaptive = ["4-6", "4.6", "4-7", "4.7", "4-8", "4.8", "-5"]
            .iter()
            .any(|version| model.contains(version))
            || model.contains("fable")
            || model.contains("mythos");
        if adaptive {
            Some(AnthropicThinking::Adaptive {
                display: "summarized",
            })
        } else {
            Some(AnthropicThinking::Enabled {
                budget_tokens: 1024,
                display: "summarized",
            })
        }
    }
}

#[derive(Serialize)]
struct AnthropicRequest {
    model: String,
    max_tokens: u64,
    messages: Vec<AnthropicMessage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    system: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tools: Option<Vec<AnthropicToolDef>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    thinking: Option<AnthropicThinking>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    stream: bool,
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum AnthropicThinking {
    Enabled {
        budget_tokens: u64,
        display: &'static str,
    },
    Adaptive {
        display: &'static str,
    },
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
    Thinking {
        r#type: String,
        thinking: String,
        signature: String,
    },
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
    thinking: Option<String>,
    signature: Option<String>,
    id: Option<String>,
    name: Option<String>,
    input: Option<serde_json::Value>,
}

#[derive(Default, Deserialize)]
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

    fn merge(&mut self, other: Self) {
        self.input_tokens = other.input_tokens.or(self.input_tokens);
        self.output_tokens = other.output_tokens.or(self.output_tokens);
        self.cache_creation_input_tokens = other
            .cache_creation_input_tokens
            .or(self.cache_creation_input_tokens);
        self.cache_read_input_tokens = other
            .cache_read_input_tokens
            .or(self.cache_read_input_tokens);
    }
}

#[derive(Default)]
struct PendingAnthropicTool {
    id: String,
    name: String,
    input: String,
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
                if !m.reasoning.is_empty()
                    && let Some(signature) = &m.reasoning_signature
                {
                    blocks.push(AnthropicContentBlock::Thinking {
                        r#type: "thinking".into(),
                        thinking: m.reasoning.clone(),
                        signature: signature.clone(),
                    });
                }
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
        let body = self.request(conversation, false);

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
        let mut reasoning = String::new();
        let mut reasoning_signature = None;
        let mut tool_calls = Vec::new();

        for block in api_resp.content {
            match block.block_type.as_str() {
                "text" => {
                    if let Some(text) = block.text {
                        content.push_str(&text);
                    }
                }
                "thinking" => {
                    if let Some(thinking) = block.thinking {
                        reasoning.push_str(&thinking);
                    }
                    if block.signature.is_some() {
                        reasoning_signature = block.signature;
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
            reasoning,
            reasoning_signature,
            token_usage,
            usage,
            tool_calls,
        })
    }

    async fn think_stream(
        &self,
        conversation: Conversation,
        token_tx: UnboundedSender<String>,
    ) -> Result<Response, LLMError> {
        let url = format!("{}/v1/messages", self.base_url);
        let body = self.request(conversation, true);
        let resp = send_with_retries("anthropic", &self.model, Duration::from_secs(180), || {
            self.client
                .post(&url)
                .header("x-api-key", &self.api_key)
                .header("anthropic-version", "2023-06-01")
                .json(&body)
        })
        .await?;

        let mut content = String::new();
        let mut reasoning = String::new();
        let mut reasoning_signature = None;
        let mut tools = BTreeMap::<u64, PendingAnthropicTool>::new();
        let mut usage = AnthropicUsage::default();
        let mut decoder = SseDecoder::default();
        let mut stream = resp.bytes_stream();

        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|error| {
                classify_reqwest_error("anthropic", &self.model, Duration::from_secs(180), &error)
                    .error
            })?;
            for data in decoder.push(&chunk) {
                let Ok(event) = serde_json::from_str::<serde_json::Value>(&data) else {
                    continue;
                };
                match event["type"].as_str().unwrap_or_default() {
                    "message_start" => {
                        if let Ok(update) =
                            serde_json::from_value(event["message"]["usage"].clone())
                        {
                            usage.merge(update);
                        }
                    }
                    "message_delta" => {
                        if let Ok(update) = serde_json::from_value(event["usage"].clone()) {
                            usage.merge(update);
                        }
                    }
                    "content_block_start" => {
                        let index = event["index"].as_u64().unwrap_or_default();
                        let block = &event["content_block"];
                        match block["type"].as_str().unwrap_or_default() {
                            "text" => content.push_str(block["text"].as_str().unwrap_or_default()),
                            "thinking" => {
                                let delta = block["thinking"].as_str().unwrap_or_default();
                                reasoning.push_str(delta);
                                if !delta.is_empty() {
                                    let _ = token_tx.send(delta.to_string());
                                }
                            }
                            "tool_use" => {
                                tools.insert(
                                    index,
                                    PendingAnthropicTool {
                                        id: block["id"].as_str().unwrap_or_default().into(),
                                        name: block["name"].as_str().unwrap_or_default().into(),
                                        input: String::new(),
                                    },
                                );
                            }
                            _ => {}
                        }
                    }
                    "content_block_delta" => {
                        let index = event["index"].as_u64().unwrap_or_default();
                        let delta = &event["delta"];
                        match delta["type"].as_str().unwrap_or_default() {
                            "text_delta" => {
                                content.push_str(delta["text"].as_str().unwrap_or_default());
                            }
                            "thinking_delta" => {
                                let text = delta["thinking"].as_str().unwrap_or_default();
                                reasoning.push_str(text);
                                if !text.is_empty() {
                                    let _ = token_tx.send(text.to_string());
                                }
                            }
                            "signature_delta" => {
                                reasoning_signature =
                                    delta["signature"].as_str().map(str::to_owned);
                            }
                            "input_json_delta" => {
                                if let Some(tool) = tools.get_mut(&index) {
                                    tool.input.push_str(
                                        delta["partial_json"].as_str().unwrap_or_default(),
                                    );
                                }
                            }
                            _ => {}
                        }
                    }
                    "error" => {
                        return Err(LLMError::InvalidResponse {
                            reason: event["error"]["message"]
                                .as_str()
                                .unwrap_or("Anthropic stream error")
                                .into(),
                        });
                    }
                    _ => {}
                }
            }
        }

        let tool_calls = tools
            .into_values()
            .map(|tool| ToolCall {
                id: tool.id,
                name: tool.name,
                args: serde_json::from_str(&tool.input).unwrap_or_else(|_| serde_json::json!({})),
            })
            .collect();
        let usage = if usage.input_tokens.is_some() || usage.output_tokens.is_some() {
            usage.normalized()
        } else {
            LlmUsage::estimated(0, (content.len() + reasoning.len()).div_ceil(4) as u64)
        };
        Ok(Response {
            content,
            reasoning,
            reasoning_signature,
            token_usage: usage.legacy_total(),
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

    #[test]
    fn streaming_request_enables_summarized_thinking_and_round_trips_signature() {
        let backend = AnthropicBackend::new(AnthropicConfig {
            base_url: "http://localhost".into(),
            api_key: "test".into(),
            model: "claude-sonnet-4-20250514".into(),
            max_tokens: 4000,
            temperature: 0.7,
        })
        .unwrap();
        let body =
            serde_json::to_value(backend.request(Conversation::new(None, Vec::new(), 0), true))
                .unwrap();
        assert_eq!(body["stream"], true);
        assert_eq!(body["thinking"]["type"], "enabled");
        assert_eq!(body["thinking"]["display"], "summarized");
        assert!(body.get("temperature").is_none());

        let mut message = crate::llm::Message::assistant("");
        message.reasoning = "summary".into();
        message.reasoning_signature = Some("signed".into());
        let messages = serde_json::to_value(convert_messages(&[message])).unwrap();
        assert_eq!(messages[0]["content"][0]["type"], "thinking");
        assert_eq!(messages[0]["content"][0]["signature"], "signed");
    }
}
