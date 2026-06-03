use async_trait::async_trait;
use futures::StreamExt;
use kxai_core::tool::ToolCall;
use kxai_shared::error::LLMError;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;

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
    total_tokens: u64,
    #[serde(default)]
    _prompt_tokens: u64,
    #[serde(default)]
    _completion_tokens: u64,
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
        let retry_after = resp
            .headers()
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

        let token_usage = chat_resp.usage.map(|u| u.total_tokens).unwrap_or(0);

        Ok(Response {
            content,
            token_usage,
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
            if msg.role == MessageRole::Tool {
                if let Some(ref id) = msg.tool_call_id {
                    entry["tool_call_id"] = serde_json::json!(id);
                }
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
            if e.is_timeout() {
                LLMError::Timeout {
                    model: self.model.clone(),
                    duration: Duration::from_secs(TIMEOUT_SECS),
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
        if !(200..300).contains(&status_code) {
            let body_text = resp.text().await.unwrap_or_else(|_| "no body".into());
            return if status_code == 429 {
                Err(LLMError::RateLimited {
                    retry_after: Duration::from_secs(10),
                })
            } else {
                Err(LLMError::ProviderError {
                    provider: self.provider_name.clone(),
                    status_code: Some(status_code),
                    message: body_text,
                })
            };
        }

        let mut full_content = String::new();
        let mut buffer = String::new();
        let mut stream = resp.bytes_stream();

        while let Some(chunk_result) = stream.next().await {
            let chunk = chunk_result.map_err(|e| LLMError::ProviderError {
                provider: self.provider_name.clone(),
                status_code: None,
                message: format!("stream read error: {e}"),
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

        let token_usage = (full_content.len() / 4) as u64;

        Ok(Response {
            content: full_content,
            token_usage,
            tool_calls: Vec::new(),
        })
    }
}
