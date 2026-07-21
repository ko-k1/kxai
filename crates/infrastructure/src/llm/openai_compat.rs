use async_trait::async_trait;
use futures::StreamExt;
use kxai_core::tool::ToolCall;
use kxai_shared::context::{LlmUsage, LlmUsageStatus};
use kxai_shared::error::LLMError;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;

use super::http::{classify_http_error, classify_reqwest_error, send_with_retries};
use super::{Conversation, MessageRole, Response, SamplingBackend};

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
            return Err(anyhow::anyhow!(
                "temperature must be between 0.0 and 2.0, got {}",
                self.temperature
            ));
        }
        Ok(())
    }
}

pub struct OpenAiCompatibleBackend {
    client: Client,
    base_url: String,
    api_key: String,
    model: String,
    provider_name: String,
    temperature: f64,
}

impl OpenAiCompatibleBackend {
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

    pub fn base_url(&self) -> &str {
        &self.base_url
    }
}

#[derive(Serialize)]
struct ChatRequest {
    model: String,
    messages: Vec<Message>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u64>,
    temperature: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    tools: Option<Vec<OpenAiToolDef>>,
}

#[derive(Serialize)]
struct OpenAiToolDef {
    r#type: String,
    function: OpenAiFunctionDef,
}

#[derive(Serialize)]
struct OpenAiFunctionDef {
    name: String,
    description: String,
    parameters: serde_json::Value,
}

#[derive(Serialize)]
struct Message {
    role: String,
    content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    tool_calls: Vec<OpenAiToolCallRequest>,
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
    #[serde(default)]
    tool_calls: Vec<OpenAiToolCall>,
}

#[derive(Deserialize)]
struct OpenAiToolCall {
    id: String,
    #[allow(dead_code)]
    r#type: Option<String>,
    function: OpenAiFunctionCall,
}

#[derive(Deserialize)]
struct OpenAiFunctionCall {
    name: String,
    arguments: String,
}

#[derive(Serialize)]
struct OpenAiToolCallRequest {
    id: String,
    r#type: String,
    function: OpenAiFunctionCallRequest,
}

#[derive(Serialize)]
struct OpenAiFunctionCallRequest {
    name: String,
    arguments: String,
}

#[derive(Deserialize)]
struct Usage {
    #[serde(default)]
    total_tokens: Option<u64>,
    #[serde(default)]
    prompt_tokens: Option<u64>,
    #[serde(default)]
    completion_tokens: Option<u64>,
    #[serde(default)]
    prompt_tokens_details: Option<PromptTokenDetails>,
    #[serde(default)]
    completion_tokens_details: Option<CompletionTokenDetails>,
}

#[derive(Deserialize)]
struct PromptTokenDetails {
    #[serde(default)]
    cached_tokens: Option<u64>,
}

#[derive(Deserialize)]
struct CompletionTokenDetails {
    #[serde(default)]
    reasoning_tokens: Option<u64>,
}

impl Usage {
    fn normalized(self) -> LlmUsage {
        let total_tokens = self
            .total_tokens
            .or_else(|| Some(self.prompt_tokens?.saturating_add(self.completion_tokens?)));
        LlmUsage {
            status: LlmUsageStatus::Exact,
            input_tokens: self.prompt_tokens,
            output_tokens: self.completion_tokens,
            cached_input_tokens: self
                .prompt_tokens_details
                .and_then(|details| details.cached_tokens),
            cache_write_tokens: None,
            reasoning_tokens: self
                .completion_tokens_details
                .and_then(|details| details.reasoning_tokens),
            total_tokens,
        }
    }
}

#[async_trait]
impl SamplingBackend for OpenAiCompatibleBackend {
    async fn think(&self, conversation: Conversation) -> Result<Response, LLMError> {
        let url = format!("{}/chat/completions", self.base_url.trim_end_matches('/'));

        let mut messages = Vec::new();
        if let Some(system) = &conversation.system_prompt {
            messages.push(Message {
                role: "system".into(),
                content: system.clone(),
                tool_call_id: None,
                tool_calls: Vec::new(),
            });
        }
        for msg in &conversation.messages {
            let role = match msg.role {
                MessageRole::User => "user",
                MessageRole::Assistant => "assistant",
                MessageRole::Tool => "tool",
            };
            let tool_calls = if msg.role == MessageRole::Assistant && !msg.tool_calls.is_empty() {
                msg.tool_calls
                    .iter()
                    .map(|tc| OpenAiToolCallRequest {
                        id: tc.id.clone(),
                        r#type: "function".into(),
                        function: OpenAiFunctionCallRequest {
                            name: tc.name.clone(),
                            arguments: serde_json::to_string(&tc.args)
                                .unwrap_or_else(|_| "{}".into()),
                        },
                    })
                    .collect()
            } else {
                Vec::new()
            };
            messages.push(Message {
                role: role.to_string(),
                content: msg.content.clone(),
                tool_call_id: msg.tool_call_id.clone(),
                tool_calls,
            });
        }

        let tools = if conversation.tools.is_empty() {
            None
        } else {
            Some(
                conversation
                    .tools
                    .iter()
                    .map(|t| OpenAiToolDef {
                        r#type: "function".into(),
                        function: OpenAiFunctionDef {
                            name: t.name.clone(),
                            description: t.description.clone(),
                            parameters: t.input_schema.clone(),
                        },
                    })
                    .collect(),
            )
        };

        let max_tokens = if conversation.max_tokens > 0 {
            Some(conversation.max_tokens)
        } else {
            None
        };

        let body = ChatRequest {
            model: self.model.clone(),
            messages,
            max_tokens,
            temperature: self.temperature,
            tools,
        };

        let resp = send_with_retries(
            &self.provider_name,
            &self.model,
            Duration::from_secs(TIMEOUT_SECS),
            || {
                let mut req = self.client.post(&url).json(&body);
                if !self.api_key.is_empty() {
                    req = req.header("Authorization", format!("Bearer {}", self.api_key));
                }
                req
            },
        )
        .await?;

        let chat_resp: ChatResponse = resp.json().await.map_err(|e| LLMError::InvalidResponse {
            reason: format!("failed to parse response: {e}"),
        })?;

        let choice =
            chat_resp
                .choices
                .into_iter()
                .next()
                .ok_or_else(|| LLMError::InvalidResponse {
                    reason: "no choices in response".into(),
                })?;

        let content = choice.message.content.unwrap_or_default();

        let tool_calls: Vec<ToolCall> = choice
            .message
            .tool_calls
            .into_iter()
            .map(|tc| {
                let args: serde_json::Value = serde_json::from_str(&tc.function.arguments)
                    .unwrap_or_else(|_| serde_json::json!({"raw": tc.function.arguments}));
                ToolCall {
                    id: tc.id,
                    name: tc.function.name,
                    args,
                }
            })
            .collect();

        let usage = chat_resp
            .usage
            .map(Usage::normalized)
            .unwrap_or_else(|| LlmUsage::estimated(0, content.len().div_ceil(4) as u64));
        let token_usage = usage.legacy_total();

        Ok(Response {
            content,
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
        let url = format!("{}/chat/completions", self.base_url.trim_end_matches('/'));

        let mut messages = Vec::new();
        if let Some(system) = &conversation.system_prompt {
            messages.push(serde_json::json!({
                "role": "system",
                "content": system,
            }));
        }
        for msg in &conversation.messages {
            let role = match msg.role {
                MessageRole::User => "user",
                MessageRole::Assistant => "assistant",
                MessageRole::Tool => "tool",
            };
            let mut entry = serde_json::json!({
                "role": role,
                "content": msg.content,
            });
            if msg.role == MessageRole::Tool
                && let Some(ref id) = msg.tool_call_id
            {
                entry["tool_call_id"] = serde_json::json!(id);
            }
            if msg.role == MessageRole::Assistant && !msg.tool_calls.is_empty() {
                let tool_calls: Vec<serde_json::Value> = msg
                    .tool_calls
                    .iter()
                    .map(|tc| {
                        serde_json::json!({
                            "id": tc.id,
                            "type": "function",
                            "function": {
                                "name": tc.name,
                                "arguments": serde_json::to_string(&tc.args)
                                    .unwrap_or_else(|_| "{}".into()),
                            }
                        })
                    })
                    .collect();
                entry["tool_calls"] = serde_json::json!(tool_calls);
            }
            messages.push(entry);
        }

        let tools = if conversation.tools.is_empty() {
            None
        } else {
            Some(
                conversation
                    .tools
                    .iter()
                    .map(|t| {
                        serde_json::json!({
                            "type": "function",
                            "function": {
                                "name": t.name,
                                "description": t.description,
                                "parameters": t.input_schema,
                            }
                        })
                    })
                    .collect::<Vec<_>>(),
            )
        };

        let mut body = serde_json::json!({
            "model": self.model,
            "messages": messages,
            "temperature": self.temperature,
            "stream": true,
        });
        if conversation.max_tokens > 0 {
            body["max_tokens"] = serde_json::json!(conversation.max_tokens);
        }
        if let Some(t) = tools {
            body["tools"] = serde_json::json!(t);
        }

        let mut req = self.client.post(&url).json(&body);
        if !self.api_key.is_empty() {
            req = req.header("Authorization", format!("Bearer {}", self.api_key));
        }

        let resp = req.send().await.map_err(|e| {
            classify_reqwest_error(
                &self.provider_name,
                &self.model,
                Duration::from_secs(TIMEOUT_SECS),
                &e,
            )
            .error
        })?;

        if !resp.status().is_success() {
            let status = resp.status();
            let headers = resp.headers().clone();
            let body_text = resp.text().await.unwrap_or_else(|_| "no body".into());
            return Err(
                classify_http_error(&self.provider_name, status, &headers, &body_text).error,
            );
        }

        let mut full_content = String::new();
        let mut buffer = String::new();
        let mut stream = resp.bytes_stream();

        while let Some(chunk_result) = stream.next().await {
            let chunk = chunk_result.map_err(|e| {
                classify_reqwest_error(
                    &self.provider_name,
                    &self.model,
                    Duration::from_secs(TIMEOUT_SECS),
                    &e,
                )
                .error
            })?;
            let text = String::from_utf8_lossy(&chunk);
            buffer.push_str(&text);

            while let Some(pos) = buffer.find('\n') {
                let line = buffer[..pos].trim().to_string();
                buffer = buffer[pos + 1..].to_string();

                if line.is_empty() {
                    continue;
                }

                if let Some(data) = line.strip_prefix("data: ") {
                    if data == "[DONE]" {
                        break;
                    }

                    if let Ok(delta) = serde_json::from_str::<serde_json::Value>(data)
                        && let Some(choices) = delta["choices"].as_array()
                    {
                        for choice in choices {
                            if let Some(content) = choice["delta"]["content"].as_str() {
                                full_content.push_str(content);
                                let _ = token_tx.send(content.to_string());
                            }
                        }
                    }
                }
            }
        }

        let usage = LlmUsage::estimated(0, full_content.len().div_ceil(4) as u64);
        let token_usage = usage.legacy_total();

        Ok(Response {
            content: full_content,
            token_usage,
            usage,
            tool_calls: Vec::new(),
        })
    }
}

#[cfg(test)]
mod usage_tests {
    use super::*;

    #[test]
    fn normalizes_exact_cached_and_partial_usage() {
        let usage: Usage = serde_json::from_value(serde_json::json!({
            "prompt_tokens": 100,
            "completion_tokens": 20,
            "total_tokens": 120,
            "prompt_tokens_details": { "cached_tokens": 75 },
            "completion_tokens_details": { "reasoning_tokens": 5 }
        }))
        .unwrap();
        let normalized = usage.normalized();
        assert_eq!(normalized.status, LlmUsageStatus::Exact);
        assert_eq!(normalized.input_tokens, Some(100));
        assert_eq!(normalized.cached_input_tokens, Some(75));
        assert_eq!(normalized.reasoning_tokens, Some(5));
        assert_eq!(normalized.total_tokens, Some(120));

        let partial: Usage = serde_json::from_value(serde_json::json!({
            "total_tokens": 9
        }))
        .unwrap();
        let partial = partial.normalized();
        assert_eq!(partial.total_tokens, Some(9));
        assert_eq!(partial.input_tokens, None);
        assert_eq!(partial.cached_input_tokens, None);
    }
}
