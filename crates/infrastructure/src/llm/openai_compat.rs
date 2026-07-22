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

use super::http::{classify_http_error, classify_reqwest_error, send_with_retries};
use super::{Conversation, MessageRole, Response, SamplingBackend, SseDecoder};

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
    reasoning_content: Option<String>,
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
    reasoning_content: Option<String>,
    #[serde(default)]
    reasoning: Option<String>,
    #[serde(default)]
    tool_calls: Vec<OpenAiToolCall>,
}

impl ChoiceMessage {
    fn into_parts(self) -> (String, String, Vec<ToolCall>) {
        let visible = self.content.unwrap_or_default();
        let reasoning = self
            .reasoning_content
            .filter(|text| !text.trim().is_empty())
            .or_else(|| self.reasoning.filter(|text| !text.trim().is_empty()))
            .unwrap_or_default();
        let tool_calls = self
            .tool_calls
            .into_iter()
            .map(|call| {
                let args = serde_json::from_str(&call.function.arguments)
                    .unwrap_or_else(|_| serde_json::json!({"raw": call.function.arguments}));
                ToolCall {
                    id: call.id,
                    name: call.function.name,
                    args,
                }
            })
            .collect::<Vec<_>>();
        (visible, reasoning, tool_calls)
    }
}

#[derive(Deserialize)]
struct StreamResponse {
    #[serde(default)]
    choices: Vec<StreamChoice>,
    #[serde(default)]
    usage: Option<Usage>,
}

#[derive(Deserialize)]
struct StreamChoice {
    delta: StreamDelta,
}

#[derive(Default, Deserialize)]
struct StreamDelta {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    reasoning_content: Option<String>,
    #[serde(default)]
    reasoning: Option<String>,
    #[serde(default)]
    tool_calls: Vec<StreamToolCall>,
}

#[derive(Deserialize)]
struct StreamToolCall {
    #[serde(default)]
    index: usize,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    function: Option<StreamFunctionCall>,
}

#[derive(Deserialize)]
struct StreamFunctionCall {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    arguments: Option<String>,
}

#[derive(Default)]
struct PendingToolCall {
    id: String,
    name: String,
    arguments: String,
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
                reasoning_content: None,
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
                reasoning_content: (msg.role == MessageRole::Assistant
                    && !msg.tool_calls.is_empty()
                    && !msg.reasoning.is_empty())
                .then(|| msg.reasoning.clone()),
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

        let (content, reasoning, tool_calls) = choice.message.into_parts();

        let usage = chat_resp
            .usage
            .map(Usage::normalized)
            .unwrap_or_else(|| LlmUsage::estimated(0, content.len().div_ceil(4) as u64));
        let token_usage = usage.legacy_total();

        Ok(Response {
            content,
            reasoning,
            reasoning_signature: None,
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
            if msg.role == MessageRole::Assistant
                && !msg.tool_calls.is_empty()
                && !msg.reasoning.is_empty()
            {
                entry["reasoning_content"] = serde_json::json!(msg.reasoning);
            }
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
        let mut reasoning = String::new();
        let mut tool_call_parts = BTreeMap::<usize, PendingToolCall>::new();
        let mut usage = None;
        let mut decoder = SseDecoder::default();
        let mut stream = resp.bytes_stream();
        let mut done = false;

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
            for data in decoder.push(&chunk) {
                if data == "[DONE]" {
                    done = true;
                    break;
                }
                let Ok(chunk) = serde_json::from_str::<StreamResponse>(&data) else {
                    continue;
                };
                if chunk.usage.is_some() {
                    usage = chunk.usage;
                }
                for choice in chunk.choices {
                    if let Some(content) = choice.delta.content {
                        full_content.push_str(&content);
                    }
                    if let Some(delta) = choice
                        .delta
                        .reasoning_content
                        .or(choice.delta.reasoning)
                        .filter(|text| !text.is_empty())
                    {
                        reasoning.push_str(&delta);
                        let _ = token_tx.send(delta);
                    }
                    for call in choice.delta.tool_calls {
                        let pending = tool_call_parts.entry(call.index).or_default();
                        if let Some(id) = call.id {
                            pending.id.push_str(&id);
                        }
                        if let Some(function) = call.function {
                            if let Some(name) = function.name {
                                pending.name.push_str(&name);
                            }
                            if let Some(arguments) = function.arguments {
                                pending.arguments.push_str(&arguments);
                            }
                        }
                    }
                }
            }
            if done {
                break;
            }
        }

        let tool_calls = tool_call_parts
            .into_values()
            .map(|call| ToolCall {
                id: call.id,
                name: call.name,
                args: serde_json::from_str(&call.arguments)
                    .unwrap_or_else(|_| serde_json::json!({ "raw": call.arguments })),
            })
            .collect();
        let usage = usage.map(Usage::normalized).unwrap_or_else(|| {
            LlmUsage::estimated(0, (full_content.len() + reasoning.len()).div_ceil(4) as u64)
        });
        let token_usage = usage.legacy_total();

        Ok(Response {
            content: full_content,
            reasoning,
            reasoning_signature: None,
            token_usage,
            usage,
            tool_calls,
        })
    }
}

#[cfg(test)]
mod usage_tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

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

    #[test]
    fn separates_openai_compatible_reasoning_from_visible_content() {
        let parse = |message| {
            serde_json::from_value::<ChoiceMessage>(message)
                .unwrap()
                .into_parts()
        };
        let tool_call = serde_json::json!({
            "id": "call-1",
            "type": "function",
            "function": { "name": "read_file", "arguments": "{}" }
        });

        let (content, reasoning, _) = parse(serde_json::json!({
            "content": null,
            "reasoning_content": "I should inspect the file.",
            "tool_calls": [tool_call.clone()]
        }));
        assert!(content.is_empty());
        assert_eq!(reasoning, "I should inspect the file.");

        let (content, reasoning, _) = parse(serde_json::json!({
            "content": "I will inspect it.",
            "reasoning": "The file is relevant.",
            "tool_calls": [tool_call]
        }));
        assert_eq!(content, "I will inspect it.");
        assert_eq!(reasoning, "The file is relevant.");

        let (content, reasoning, _) = parse(serde_json::json!({
            "content": "Final answer",
            "reasoning_content": "Private final reasoning",
            "tool_calls": []
        }));
        assert_eq!(content, "Final answer");
        assert_eq!(reasoning, "Private final reasoning");
    }

    #[test]
    fn parses_stream_reasoning_aliases_and_tool_fragments() {
        let chunk: StreamResponse = serde_json::from_value(serde_json::json!({
            "choices": [{
                "delta": {
                    "reasoning_content": "checking",
                    "tool_calls": [{
                        "index": 0,
                        "id": "call-1",
                        "function": { "name": "read", "arguments": "{\"path\":" }
                    }]
                }
            }]
        }))
        .unwrap();
        let delta = &chunk.choices[0].delta;
        assert_eq!(delta.reasoning_content.as_deref(), Some("checking"));
        assert_eq!(delta.tool_calls[0].index, 0);

        let alias: StreamResponse = serde_json::from_value(serde_json::json!({
            "choices": [{ "delta": { "reasoning": "alias" } }]
        }))
        .unwrap();
        assert_eq!(alias.choices[0].delta.reasoning.as_deref(), Some("alias"));
    }

    #[tokio::test]
    async fn streams_reasoning_and_reassembles_tool_calls() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut chunk = [0; 4096];
            loop {
                let read = stream.read(&mut chunk).await.unwrap();
                request.extend_from_slice(&chunk[..read]);
                let Some(headers) = request.windows(4).position(|bytes| bytes == b"\r\n\r\n")
                else {
                    continue;
                };
                let content_length = String::from_utf8_lossy(&request[..headers])
                    .lines()
                    .filter_map(|line| line.split_once(':'))
                    .find_map(|(name, value)| {
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().ok())
                            .flatten()
                    })
                    .unwrap_or_default();
                if request.len() >= headers + 4 + content_length {
                    break;
                }
            }
            let events = [
                serde_json::json!({"choices":[{"delta":{"reasoning_content":"check "}}]}),
                serde_json::json!({"choices":[{"delta":{
                    "reasoning":"file",
                    "tool_calls":[{"index":0,"id":"call-1","function":{
                        "name":"read_file","arguments":"{\"path\":"
                    }}]
                }}]}),
                serde_json::json!({"choices":[{"delta":{"tool_calls":[{
                    "index":0,"function":{"arguments":"\"a.rs\"}"}
                }]}}]}),
            ]
            .into_iter()
            .map(|event| format!("data: {event}\n\n"))
            .collect::<String>()
                + "data: [DONE]\n\n";
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                events.len(),
                events
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        });
        let backend = OpenAiCompatibleBackend::new(OpenAiCompatConfig {
            base_url: format!("http://{address}"),
            api_key: String::new(),
            model: "reasoning-model".into(),
            provider_name: "test".into(),
            temperature: 0.7,
        })
        .unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();

        let response = backend
            .think_stream(
                Conversation::new(None, vec![crate::llm::Message::user("inspect")], 0),
                tx,
            )
            .await
            .unwrap();
        let mut streamed = String::new();
        while let Some(delta) = rx.recv().await {
            streamed.push_str(&delta);
        }

        assert_eq!(streamed, "check file");
        assert_eq!(response.reasoning, streamed);
        assert_eq!(response.tool_calls[0].id, "call-1");
        assert_eq!(
            response.tool_calls[0].args,
            serde_json::json!({"path":"a.rs"})
        );
        server.await.unwrap();
    }
}
