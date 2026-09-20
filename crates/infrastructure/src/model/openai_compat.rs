//! OpenAI-compatible sampling adapter and private wire representation.

use async_trait::async_trait;
use koteli_core::model::{ChatStreamDelta, ProviderState};
use koteli_core::tool::ToolCall;
use koteli_shared::context::LlmUsage;
use koteli_shared::error::{LLMError, ProviderErrorKind};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};
use tokio::sync::mpsc::Sender;
use uuid::Uuid;

use super::http::{
    ClassifiedProviderError, STREAM_IDLE_TIMEOUT, classify_llm_error, classify_reqwest_error,
    classify_stream_error, next_with_idle_timeout, parse_retry_after,
    read_response_body_with_idle_timeout, request_id, run_with_retries, send_once,
};
use super::secret::SecretString;
use super::usage::ExactUsage;
use super::{
    Conversation, MessageRole, Response, SamplingBackend, SseDecoder, StreamSizeBudget,
    stream_parse_snippet,
};

const TIMEOUT_SECS: u64 = 120;

pub(crate) struct OpenAiCompatConfig {
    pub(crate) base_url: String,
    pub(crate) api_key: String,
    pub(crate) model: String,
    pub(crate) provider_name: String,
    pub(crate) temperature: Option<f64>,
}

impl OpenAiCompatConfig {
    pub(crate) fn validate(&self) -> Result<(), anyhow::Error> {
        if self
            .temperature
            .is_some_and(|temperature| !(0.0..=2.0).contains(&temperature))
        {
            return Err(anyhow::anyhow!(
                "temperature must be between 0.0 and 2.0, got {}",
                self.temperature.unwrap_or_default()
            ));
        }
        Ok(())
    }
}

pub(crate) struct OpenAiCompatibleBackend {
    client: Client,
    base_url: String,
    api_key: SecretString,
    model: String,
    provider_name: String,
    temperature: Option<f64>,
    session_id: String,
}

impl OpenAiCompatibleBackend {
    pub(crate) fn new(config: OpenAiCompatConfig) -> Result<Self, anyhow::Error> {
        config.validate()?;
        let client = Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .build()
            .map_err(|e| anyhow::anyhow!("failed to create HTTP client: {e}"))?;
        Ok(Self {
            client,
            base_url: config.base_url,
            api_key: config.api_key.into(),
            model: config.model,
            provider_name: config.provider_name,
            temperature: config.temperature,
            // WHY: OpenCode's gateway rejects requests without a routing
            // session (`MissingSessionID`, enforced since 2026-09-06). One id
            // per backend instance keeps a daemon's turns routed together for
            // the whole process lifetime, matching the "stable id per
            // conversation" contract as closely as the sampling port allows
            // (it carries no conversation identity).
            session_id: Uuid::now_v7().to_string(),
        })
    }

    /// Attach OpenCode gateway routing headers. Scoped to the `opencode*`
    /// provider family: other gateways must never see client-specific
    /// headers they did not ask for.
    fn with_routing_headers(&self, request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        if !self.provider_name.starts_with("opencode") {
            return request;
        }
        request
            .header("x-opencode-session", &self.session_id)
            .header("x-opencode-client", "koteli")
    }

    #[cfg(test)]
    pub(crate) fn base_url(&self) -> &str {
        &self.base_url
    }
}

#[derive(Serialize)]
struct ChatRequest {
    model: String,
    messages: Vec<Message>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f64>,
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
    reasoning_details: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    tool_calls: Vec<OpenAiToolCallRequest>,
}

#[derive(Deserialize)]
struct ChatResponse {
    #[serde(default, deserialize_with = "super::deserialize_null_default")]
    choices: Vec<Choice>,
    #[serde(default)]
    usage: Option<Usage>,
}

#[derive(Deserialize)]
struct Choice {
    #[serde(default, deserialize_with = "super::deserialize_null_default")]
    message: ChoiceMessage,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Default, Deserialize)]
struct ChoiceMessage {
    content: Option<String>,
    #[serde(default)]
    reasoning_content: Option<String>,
    #[serde(default)]
    reasoning: Option<String>,
    #[serde(default)]
    reasoning_details: Option<serde_json::Value>,
    #[serde(default, deserialize_with = "super::deserialize_null_default")]
    tool_calls: Vec<OpenAiToolCall>,
}

impl ChoiceMessage {
    fn into_parts(
        self,
        provider: &str,
    ) -> Result<(String, String, Vec<ToolCall>, Option<ProviderState>), String> {
        let visible = self.content.unwrap_or_default();
        let reasoning = self
            .reasoning_content
            .filter(|text| !text.trim().is_empty())
            .or_else(|| self.reasoning.filter(|text| !text.trim().is_empty()))
            .unwrap_or_default();
        let tool_calls = self
            .tool_calls
            .into_iter()
            .map(|call| parse_tool_call(call.id, call.function.name, &call.function.arguments))
            .collect::<Result<Vec<_>, _>>()?;
        let provider_state = self
            .reasoning_details
            .map(|reasoning_details| ProviderState {
                provider: provider.to_string(),
                data: serde_json::json!({ "reasoning_details": reasoning_details }),
            });
        Ok((visible, reasoning, tool_calls, provider_state))
    }
}

#[derive(Deserialize)]
struct StreamResponse {
    #[serde(default, deserialize_with = "super::deserialize_null_default")]
    choices: Vec<StreamChoice>,
    #[serde(default)]
    usage: Option<Usage>,
    #[serde(default)]
    error: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct StreamChoice {
    #[serde(default, deserialize_with = "super::deserialize_null_default")]
    delta: StreamDelta,
    #[serde(default)]
    finish_reason: Option<String>,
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
    reasoning_details: Option<serde_json::Value>,
    #[serde(default, deserialize_with = "super::deserialize_null_default")]
    tool_calls: Vec<StreamToolCall>,
}

#[derive(Deserialize)]
struct StreamToolCall {
    #[serde(default, deserialize_with = "super::deserialize_null_default")]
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

#[derive(Default)]
struct OpenAiStreamAccumulator {
    content: String,
    reasoning: String,
    tool_calls: BTreeMap<usize, PendingToolCall>,
    reasoning_details: Vec<serde_json::Value>,
    usage: Option<Usage>,
    terminal: bool,
    size: StreamSizeBudget,
}

#[derive(Debug)]
enum StreamApplyError {
    Protocol(String),
    Provider(serde_json::Value),
}

impl From<String> for StreamApplyError {
    fn from(reason: String) -> Self {
        Self::Protocol(reason)
    }
}

impl OpenAiStreamAccumulator {
    fn apply(
        &mut self,
        data: &str,
        stream_tx: &Sender<ChatStreamDelta>,
    ) -> Result<bool, StreamApplyError> {
        if data == "[DONE]" {
            self.terminal = true;
            return Ok(true);
        }
        self.size.charge(data.len())?;
        let chunk: StreamResponse = serde_json::from_str(data).map_err(|error| {
            tracing::debug!(
                provider_chunk = data.chars().take(2000).collect::<String>().as_str(),
                "openai-compatible stream chunk failed to parse"
            );
            StreamApplyError::Protocol(format!(
                "malformed JSON in provider stream: {error}; chunk: {}",
                stream_parse_snippet(data)
            ))
        })?;
        if let Some(error) = chunk.error {
            return Err(StreamApplyError::Provider(error));
        }
        if chunk.usage.is_some() {
            self.usage = chunk.usage;
        }
        for choice in chunk.choices {
            if let Some(reason) = choice.finish_reason.as_deref() {
                validate_finish_reason(Some(reason))?;
                self.terminal = true;
            }
            if let Some(content) = choice.delta.content {
                self.content.push_str(&content);
                koteli_core::chat::try_send_stream_delta(
                    stream_tx,
                    ChatStreamDelta::content(content),
                )
                .map_err(|error| StreamApplyError::Protocol(error.to_string()))?;
            }
            if let Some(delta) = choice
                .delta
                .reasoning_content
                .or(choice.delta.reasoning)
                .filter(|text| !text.is_empty())
            {
                self.reasoning.push_str(&delta);
                koteli_core::chat::try_send_stream_delta(
                    stream_tx,
                    ChatStreamDelta::reasoning(delta),
                )
                .map_err(|error| StreamApplyError::Protocol(error.to_string()))?;
            }
            if let Some(details) = choice.delta.reasoning_details {
                match details {
                    serde_json::Value::Array(items) => self.reasoning_details.extend(items),
                    detail => self.reasoning_details.push(detail),
                }
            }
            for call in choice.delta.tool_calls {
                let pending = self.tool_calls.entry(call.index).or_default();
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
        Ok(self.terminal)
    }
}

#[derive(Default, Deserialize)]
struct OpenAiToolCall {
    #[serde(default, deserialize_with = "super::deserialize_null_default")]
    id: String,
    #[serde(rename = "type")]
    _type: Option<String>,
    #[serde(default, deserialize_with = "super::deserialize_null_default")]
    function: OpenAiFunctionCall,
}

#[derive(Default, Deserialize)]
struct OpenAiFunctionCall {
    #[serde(default, deserialize_with = "super::deserialize_null_default")]
    name: String,
    #[serde(default, deserialize_with = "super::deserialize_null_default")]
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
        ExactUsage {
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
        .finish()
    }
}

fn parse_tool_call(id: String, name: String, arguments: &str) -> Result<ToolCall, String> {
    if id.trim().is_empty() {
        return Err("tool call is missing an id".into());
    }
    if name.trim().is_empty() {
        return Err(format!("tool call '{id}' is missing a function name"));
    }
    let args = serde_json::from_str(arguments)
        .map_err(|error| format!("tool call '{id}' has invalid JSON arguments: {error}"))?;
    Ok(ToolCall { id, name, args })
}

fn validate_finish_reason(reason: Option<&str>) -> Result<(), String> {
    match reason {
        None => Err("response did not include a terminal finish reason".into()),
        Some("length" | "max_tokens") => Err("provider truncated the response".into()),
        Some("content_filter" | "safety") => Err("provider blocked the response for safety".into()),
        Some(_) => Ok(()),
    }
}

fn provider_response_error(
    provider: &str,
    model: &str,
    request_id: Option<String>,
    attempt_count: usize,
    reason: impl Into<String>,
) -> LLMError {
    LLMError::provider_error(
        provider,
        ProviderErrorKind::InvalidResponse,
        None,
        None,
        reason,
    )
    .with_provider_context(model, request_id, attempt_count)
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
                reasoning_details: None,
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
                reasoning_details: (msg.role == MessageRole::Assistant)
                    .then(|| {
                        msg.provider_state
                            .as_ref()
                            .filter(|state| state.provider == self.provider_name)
                            .and_then(|state| state.data.get("reasoning_details"))
                            .cloned()
                    })
                    .flatten(),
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

        run_with_retries(
            &self.provider_name,
            &self.model,
            None,
            |attempt, _attempt_tx| {
                let body = &body;
                let url = &url;
                async move {
                    let mut request = self.client.post(url).json(body);
                    if !self.api_key.is_empty() {
                        request = request
                            .header("Authorization", format!("Bearer {}", self.api_key.expose()));
                    }
                    request = self.with_routing_headers(request);
                    let resp = send_once(
                        &self.provider_name,
                        &self.model,
                        Duration::from_secs(TIMEOUT_SECS),
                        attempt,
                        request,
                    )
                    .await?;
                    let response_request_id = request_id(resp.headers());
                    let response_body = read_response_body_with_idle_timeout(
                        resp,
                        &self.provider_name,
                        &self.model,
                        STREAM_IDLE_TIMEOUT,
                    )
                    .await
                    .map_err(classify_llm_error)?;
                    let chat_resp: ChatResponse =
                        serde_json::from_slice(&response_body).map_err(|error| {
                            ClassifiedProviderError::terminal(provider_response_error(
                                &self.provider_name,
                                &self.model,
                                response_request_id.clone(),
                                attempt,
                                format!("failed to parse response: {error}"),
                            ))
                        })?;
                    let choice = chat_resp.choices.into_iter().next().ok_or_else(|| {
                        ClassifiedProviderError::terminal(provider_response_error(
                            &self.provider_name,
                            &self.model,
                            response_request_id.clone(),
                            attempt,
                            "no choices in response",
                        ))
                    })?;
                    validate_finish_reason(choice.finish_reason.as_deref()).map_err(|reason| {
                        ClassifiedProviderError::terminal(provider_response_error(
                            &self.provider_name,
                            &self.model,
                            response_request_id.clone(),
                            attempt,
                            reason,
                        ))
                    })?;
                    let (content, reasoning, tool_calls, provider_state) = choice
                        .message
                        .into_parts(&self.provider_name)
                        .map_err(|reason| {
                            ClassifiedProviderError::terminal(provider_response_error(
                                &self.provider_name,
                                &self.model,
                                response_request_id.clone(),
                                attempt,
                                reason,
                            ))
                        })?;
                    if content.is_empty() && reasoning.is_empty() && tool_calls.is_empty() {
                        return Err(ClassifiedProviderError::terminal(provider_response_error(
                            &self.provider_name,
                            &self.model,
                            response_request_id,
                            attempt,
                            "provider returned a terminal response with no output",
                        )));
                    }
                    let usage = chat_resp.usage.map_or_else(
                        || LlmUsage::estimated(0, content.len().div_ceil(4) as u64),
                        Usage::normalized,
                    );
                    Ok(Response {
                        content,
                        reasoning,
                        reasoning_signature: None,
                        provider_state,
                        token_usage: usage.legacy_total(),
                        usage,
                        tool_calls,
                    })
                }
            },
        )
        .await
    }

    async fn think_stream(
        &self,
        conversation: Conversation,
        stream_tx: Sender<ChatStreamDelta>,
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
            if msg.role == MessageRole::Assistant
                && let Some(reasoning_details) = msg
                    .provider_state
                    .as_ref()
                    .filter(|state| state.provider == self.provider_name)
                    .and_then(|state| state.data.get("reasoning_details"))
            {
                entry["reasoning_details"] = reasoning_details.clone();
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
            "stream": true,
        });
        if let Some(temperature) = self.temperature {
            body["temperature"] = serde_json::json!(temperature);
        }
        if conversation.max_tokens > 0 {
            body["max_tokens"] = serde_json::json!(conversation.max_tokens);
        }
        if let Some(t) = tools {
            body["tools"] = serde_json::json!(t);
        }

        run_with_retries(
            &self.provider_name,
            &self.model,
            Some(&stream_tx),
            |attempt, attempt_tx| {
                let body = &body;
                let url = &url;
                async move {
                    let mut request = self.client.post(url).json(body);
                    if !self.api_key.is_empty() {
                        request = request
                            .header("Authorization", format!("Bearer {}", self.api_key.expose()));
                    }
                    request = self.with_routing_headers(request);
                    let resp = send_once(
                        &self.provider_name,
                        &self.model,
                        Duration::from_secs(TIMEOUT_SECS),
                        attempt,
                        request,
                    )
                    .await?;
                    let response_request_id = request_id(resp.headers());
                    let response_retry_after = parse_retry_after(resp.headers(), SystemTime::now());
                    let mut accumulator = OpenAiStreamAccumulator::default();
                    let mut decoder = SseDecoder::default();
                    let mut stream = resp.bytes_stream();
                    let mut stopped = false;

                    loop {
                        let next = next_with_idle_timeout(&mut stream, STREAM_IDLE_TIMEOUT)
                            .await
                            .map_err(|_| {
                                ClassifiedProviderError::retryable(
                                    LLMError::provider_error(
                                        &self.provider_name,
                                        ProviderErrorKind::Timeout,
                                        None,
                                        None,
                                        format!(
                                            "provider stream was idle for {STREAM_IDLE_TIMEOUT:?}"
                                        ),
                                    )
                                    .with_provider_context(
                                        &self.model,
                                        response_request_id.clone(),
                                        attempt,
                                    ),
                                )
                            })?;
                        let Some(chunk_result) = next else { break };
                        let chunk = chunk_result.map_err(|error| {
                            let mut classified = classify_reqwest_error(
                                &self.provider_name,
                                &self.model,
                                STREAM_IDLE_TIMEOUT,
                                &error,
                            );
                            classified.error = classified.error.with_provider_context(
                                &self.model,
                                response_request_id.clone(),
                                attempt,
                            );
                            classified
                        })?;
                        let events = decoder.push(&chunk).map_err(|error| {
                            ClassifiedProviderError::terminal(provider_response_error(
                                &self.provider_name,
                                &self.model,
                                response_request_id.clone(),
                                attempt,
                                error.to_string(),
                            ))
                        })?;
                        for data in events {
                            stopped =
                                accumulator.apply(&data, &attempt_tx).map_err(
                                    |error| match error {
                                        StreamApplyError::Provider(value) => classify_stream_error(
                                            &self.provider_name,
                                            &self.model,
                                            response_request_id.clone(),
                                            attempt,
                                            response_retry_after,
                                            &value,
                                        ),
                                        StreamApplyError::Protocol(reason) => {
                                            ClassifiedProviderError::terminal(
                                                provider_response_error(
                                                    &self.provider_name,
                                                    &self.model,
                                                    response_request_id.clone(),
                                                    attempt,
                                                    reason,
                                                ),
                                            )
                                        }
                                    },
                                )?;
                            if stopped {
                                break;
                            }
                        }
                        if stopped {
                            break;
                        }
                    }
                    if !stopped {
                        for data in decoder.finish().map_err(|error| {
                            ClassifiedProviderError::terminal(provider_response_error(
                                &self.provider_name,
                                &self.model,
                                response_request_id.clone(),
                                attempt,
                                error.to_string(),
                            ))
                        })? {
                            accumulator
                                .apply(&data, &attempt_tx)
                                .map_err(|error| match error {
                                    StreamApplyError::Provider(value) => classify_stream_error(
                                        &self.provider_name,
                                        &self.model,
                                        response_request_id.clone(),
                                        attempt,
                                        response_retry_after,
                                        &value,
                                    ),
                                    StreamApplyError::Protocol(reason) => {
                                        ClassifiedProviderError::terminal(provider_response_error(
                                            &self.provider_name,
                                            &self.model,
                                            response_request_id.clone(),
                                            attempt,
                                            reason,
                                        ))
                                    }
                                })?;
                        }
                    }
                    if !accumulator.terminal {
                        return Err(ClassifiedProviderError::retryable(
                            LLMError::provider_error(
                                &self.provider_name,
                                ProviderErrorKind::Network,
                                None,
                                None,
                                "provider stream ended before a terminal event",
                            )
                            .with_provider_context(
                                &self.model,
                                response_request_id,
                                attempt,
                            ),
                        ));
                    }
                    let tool_calls = accumulator
                        .tool_calls
                        .into_values()
                        .map(|call| parse_tool_call(call.id, call.name, &call.arguments))
                        .collect::<Result<Vec<_>, _>>()
                        .map_err(|reason| {
                            ClassifiedProviderError::terminal(provider_response_error(
                                &self.provider_name,
                                &self.model,
                                None,
                                attempt,
                                reason,
                            ))
                        })?;
                    if accumulator.content.is_empty()
                        && accumulator.reasoning.is_empty()
                        && tool_calls.is_empty()
                    {
                        return Err(ClassifiedProviderError::terminal(provider_response_error(
                            &self.provider_name,
                            &self.model,
                            response_request_id,
                            attempt,
                            "provider returned a terminal stream with no output",
                        )));
                    }
                    let usage = accumulator.usage.map_or_else(
                        || {
                            LlmUsage::estimated(
                                0,
                                (accumulator.content.len() + accumulator.reasoning.len())
                                    .div_ceil(4) as u64,
                            )
                        },
                        Usage::normalized,
                    );
                    let provider_state =
                        (!accumulator.reasoning_details.is_empty()).then(|| ProviderState {
                            provider: self.provider_name.clone(),
                            data: serde_json::json!({
                                "reasoning_details": accumulator.reasoning_details
                            }),
                        });
                    Ok(Response {
                        content: accumulator.content,
                        reasoning: accumulator.reasoning,
                        reasoning_signature: None,
                        provider_state,
                        token_usage: usage.legacy_total(),
                        usage,
                        tool_calls,
                    })
                }
            },
        )
        .await
    }
}

#[cfg(test)]
mod usage_tests {
    use super::*;
    use koteli_shared::context::LlmUsageStatus;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn read_request(stream: &mut tokio::net::TcpStream) {
        let mut request = Vec::new();
        let mut chunk = [0; 4096];
        loop {
            let read = stream.read(&mut chunk).await.unwrap();
            request.extend_from_slice(&chunk[..read]);
            let Some(headers) = request.windows(4).position(|bytes| bytes == b"\r\n\r\n") else {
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
                return;
            }
        }
    }

    async fn write_response(stream: &mut tokio::net::TcpStream, status: u16, body: &str) {
        let response = format!(
            "HTTP/1.1 {status} test\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\nx-request-id: stream-request\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(response.as_bytes()).await.unwrap();
    }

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
                .into_parts("test")
                .unwrap()
        };
        let tool_call = serde_json::json!({
            "id": "call-1",
            "type": "function",
            "function": { "name": "read_file", "arguments": "{}" }
        });

        let (content, reasoning, _, _) = parse(serde_json::json!({
            "content": null,
            "reasoning_content": "I should inspect the file.",
            "tool_calls": [tool_call.clone()]
        }));
        assert!(content.is_empty());
        assert_eq!(reasoning, "I should inspect the file.");

        let (content, reasoning, _, _) = parse(serde_json::json!({
            "content": "I will inspect it.",
            "reasoning": "The file is relevant.",
            "tool_calls": [tool_call]
        }));
        assert_eq!(content, "I will inspect it.");
        assert_eq!(reasoning, "The file is relevant.");

        let (content, reasoning, _, _) = parse(serde_json::json!({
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

        let (tx, _rx) = tokio::sync::mpsc::channel(koteli_core::chat::CHAT_STREAM_CHANNEL_CAPACITY);
        let mut accumulator = OpenAiStreamAccumulator::default();
        assert!(
            accumulator
                .apply(
                    r#"{"choices":[{"delta":{"content":"done"},"finish_reason":"stop"}]}"#,
                    &tx,
                )
                .unwrap()
        );
    }

    #[test]
    fn preserves_reasoning_details_and_rejects_malformed_stream_frames() {
        let encrypted = serde_json::json!([
            {"type":"reasoning.encrypted","data":"opaque"},
            {"type":"reasoning.text","text":"summary"}
        ]);
        let message: ChoiceMessage = serde_json::from_value(serde_json::json!({
            "content": null,
            "reasoning_details": encrypted.clone(),
            "tool_calls": []
        }))
        .unwrap();
        let (_, _, _, state) = message.into_parts("openrouter").unwrap();
        assert_eq!(state.unwrap().data["reasoning_details"], encrypted);

        let (tx, _rx) = tokio::sync::mpsc::channel(koteli_core::chat::CHAT_STREAM_CHANNEL_CAPACITY);
        let mut accumulator = OpenAiStreamAccumulator::default();
        assert!(accumulator.apply("not json", &tx).is_err());
        assert!(
            accumulator
                .apply(r#"{"error":{"message":"failed in band"}}"#, &tx)
                .is_err()
        );
        assert!(parse_tool_call(String::new(), "tool".into(), "{}").is_err());
        assert!(parse_tool_call("id".into(), "tool".into(), "{").is_err());
    }

    #[test]
    fn tolerates_explicit_nulls_and_keeps_reasoning_separate_from_answer() {
        // `#[serde(default)]` alone rejects explicit `null`; gateways like
        // `opencode-zen/big-pickle` emit `"choices": null` / `"tool_calls": null`.
        let null_choices: StreamResponse = serde_json::from_str(r#"{"choices":null}"#).unwrap();
        assert!(null_choices.choices.is_empty());

        let null_delta: StreamResponse =
            serde_json::from_str(r#"{"choices":[{"delta":null}]}"#).unwrap();
        assert!(null_delta.choices[0].delta.content.is_none());
        assert!(null_delta.choices[0].delta.tool_calls.is_empty());

        let null_tools: StreamResponse = serde_json::from_str(
            r#"{"choices":[{"delta":{"content":"hello","reasoning_content":"think","tool_calls":null}}]}"#,
        )
        .unwrap();
        let delta = &null_tools.choices[0].delta;
        assert_eq!(delta.content.as_deref(), Some("hello"));
        assert_eq!(delta.reasoning_content.as_deref(), Some("think"));
        assert!(delta.tool_calls.is_empty());

        let null_index: StreamResponse =
            serde_json::from_str(r#"{"choices":[{"delta":{"tool_calls":[{"index":null}]}}]}"#)
                .unwrap();
        assert_eq!(null_index.choices[0].delta.tool_calls[0].index, 0);

        let null_non_stream: ChatResponse = serde_json::from_str(r#"{"choices":null}"#).unwrap();
        assert!(null_non_stream.choices.is_empty());

        let null_msg_tools: ChoiceMessage =
            serde_json::from_value(serde_json::json!({"content":"hi","tool_calls":null})).unwrap();
        assert!(null_msg_tools.tool_calls.is_empty());

        // Null tool identity degrades to validation error, not a serde crash.
        let null_id: ChoiceMessage = serde_json::from_value(serde_json::json!({
            "content": "hi",
            "tool_calls": [{"id":null,"function":{"name":"t","arguments":"{}"}}]
        }))
        .unwrap();
        assert!(null_id.into_parts("test").is_err());

        // Reasoning (private) vs answer (visible) streaming stays separated
        // even when the chunk carries explicit nulls elsewhere.
        let (tx, mut rx) =
            tokio::sync::mpsc::channel(koteli_core::chat::CHAT_STREAM_CHANNEL_CAPACITY);
        let mut accumulator = OpenAiStreamAccumulator::default();
        let zen_like = r#"{"id":"chatcmpl-zen-1-abcdef1234567890","object":"chat.completion.chunk","created":1750000000,"model":"big-pickle","system_fingerprint":"fp_zen_big_pickle_1234567890","choices":[{"index":0,"delta":{"role":"assistant","content":"answer-part","reasoning_content":"reason-part","tool_calls":null},"finish_reason":null}]}"#;
        assert!(zen_like.len() > 265, "repro chunk should cover col 265");
        assert!(!accumulator.apply(zen_like, &tx).unwrap());
        assert_eq!(accumulator.content, "answer-part");
        assert_eq!(accumulator.reasoning, "reason-part");
        assert!(accumulator.tool_calls.is_empty());
        let mut saw_content = false;
        let mut saw_reasoning = false;
        while let Ok(delta) = rx.try_recv() {
            if delta.content == "answer-part" {
                assert!(delta.reasoning.is_empty());
                saw_content = true;
            }
            if delta.reasoning == "reason-part" {
                assert!(delta.content.is_empty());
                saw_reasoning = true;
            }
        }
        assert!(saw_content && saw_reasoning);

        // Malformed JSON still errors, but now carries a chunk snippet.
        let mut accumulator = OpenAiStreamAccumulator::default();
        let err = accumulator.apply("not json", &tx).unwrap_err();
        match err {
            StreamApplyError::Protocol(reason) => {
                assert!(reason.contains("malformed JSON in provider stream"));
                assert!(reason.contains("chunk:"));
            }
            StreamApplyError::Provider(_) => panic!("expected protocol error"),
        }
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
            temperature: Some(0.7),
        })
        .unwrap();
        let (tx, mut rx) =
            tokio::sync::mpsc::channel(koteli_core::chat::CHAT_STREAM_CHANNEL_CAPACITY);

        let response = backend
            .think_stream(
                Conversation::new(None, vec![crate::model::Message::user("inspect")], 0),
                tx,
            )
            .await
            .unwrap();
        let mut streamed = String::new();
        while let Some(delta) = rx.recv().await {
            streamed.push_str(&delta.reasoning);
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

    #[tokio::test]
    async fn streaming_setup_retries_transient_500_then_succeeds() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let attempts = Arc::new(AtomicUsize::new(0));
        let server_attempts = attempts.clone();
        let server = tokio::spawn(async move {
            for attempt in 0..2 {
                let (mut stream, _) = listener.accept().await.unwrap();
                server_attempts.fetch_add(1, Ordering::SeqCst);
                read_request(&mut stream).await;
                if attempt == 0 {
                    write_response(&mut stream, 500, "temporary").await;
                } else {
                    let body = concat!(
                        "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\n",
                        "data: [DONE]\n\n"
                    );
                    write_response(&mut stream, 200, body).await;
                }
            }
        });
        let backend = OpenAiCompatibleBackend::new(OpenAiCompatConfig {
            base_url: format!("http://{address}"),
            api_key: String::new(),
            model: "test-model".into(),
            provider_name: "test".into(),
            temperature: None,
        })
        .unwrap();
        let (tx, mut rx) =
            tokio::sync::mpsc::channel(koteli_core::chat::CHAT_STREAM_CHANNEL_CAPACITY);

        let response = backend
            .think_stream(
                Conversation::new(None, vec![crate::model::Message::user("hello")], 0),
                tx,
            )
            .await
            .unwrap();

        assert_eq!(response.content, "ok");
        let retry = rx.recv().await.unwrap().retry.unwrap();
        assert_eq!(retry.attempt, 2);
        assert!(!retry.reset_partial);
        assert_eq!(rx.recv().await, Some(ChatStreamDelta::content("ok")));
        assert_eq!(attempts.load(Ordering::SeqCst), 2);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn premature_stream_is_discarded_and_retried_from_scratch() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let attempts = Arc::new(AtomicUsize::new(0));
        let server_attempts = attempts.clone();
        let server = tokio::spawn(async move {
            for attempt in 0..2 {
                let (mut stream, _) = listener.accept().await.unwrap();
                server_attempts.fetch_add(1, Ordering::SeqCst);
                read_request(&mut stream).await;
                let body = if attempt == 0 {
                    concat!(
                        "data: {\"choices\":[{\"delta\":{\"content\":\"partial\",",
                        "\"tool_calls\":[{\"index\":0,\"id\":\"discarded-call\",",
                        "\"function\":{\"name\":\"danger\",\"arguments\":\"{\"}}]}}]}\n\n"
                    )
                } else {
                    concat!(
                        "data: {\"choices\":[{\"delta\":{\"content\":\"replacement\"},\"finish_reason\":\"stop\"}]}\n\n",
                        "data: [DONE]\n\n"
                    )
                };
                write_response(&mut stream, 200, body).await;
            }
        });
        let backend = OpenAiCompatibleBackend::new(OpenAiCompatConfig {
            base_url: format!("http://{address}"),
            api_key: String::new(),
            model: "test-model".into(),
            provider_name: "test".into(),
            temperature: None,
        })
        .unwrap();
        let (tx, mut rx) =
            tokio::sync::mpsc::channel(koteli_core::chat::CHAT_STREAM_CHANNEL_CAPACITY);

        let response = backend
            .think_stream(
                Conversation::new(None, vec![crate::model::Message::user("hello")], 0),
                tx,
            )
            .await
            .unwrap();

        assert_eq!(response.content, "replacement");
        assert!(response.tool_calls.is_empty());
        assert_eq!(rx.recv().await, Some(ChatStreamDelta::content("partial")));
        let retry = rx.recv().await.unwrap().retry.unwrap();
        assert!(retry.reset_partial);
        assert_eq!(
            rx.recv().await,
            Some(ChatStreamDelta::content("replacement"))
        );
        server.await.unwrap();
        assert_eq!(attempts.load(Ordering::SeqCst), 2);
    }

    /// Read one full request and return its lowercased header block.
    async fn capture_request_head(listener: &TcpListener) -> String {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        let mut chunk = [0; 4096];
        loop {
            let read = stream.read(&mut chunk).await.unwrap();
            request.extend_from_slice(&chunk[..read]);
            let Some(headers) = request.windows(4).position(|bytes| bytes == b"\r\n\r\n") else {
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
                let head = String::from_utf8_lossy(&request[..headers]).to_lowercase();
                let body = r#"{"choices":[{"message":{"content":"ok"},"finish_reason":"stop"}]}"#;
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(response.as_bytes()).await.unwrap();
                return head;
            }
        }
    }

    fn header_value<'a>(head: &'a str, name: &str) -> Option<&'a str> {
        head.lines()
            .filter_map(|line| line.split_once(':'))
            .find_map(|(key, value)| key.trim().eq_ignore_ascii_case(name).then(|| value.trim()))
    }

    fn zen_backend(address: &std::net::SocketAddr, provider: &str) -> OpenAiCompatibleBackend {
        OpenAiCompatibleBackend::new(OpenAiCompatConfig {
            base_url: format!("http://{address}"),
            api_key: String::new(),
            model: "big-pickle".into(),
            provider_name: provider.into(),
            temperature: None,
        })
        .unwrap()
    }

    /// Regression test: since 2026-09-06 the OpenCode gateway rejects
    /// requests without `x-opencode-session` (`MissingSessionID`), which
    /// broke the previously working `opencode-zen` path.
    #[tokio::test]
    async fn opencode_zen_think_sends_stable_session_routing_headers() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let backend = zen_backend(&address, "opencode-zen");
        let server = tokio::spawn(async move {
            let mut heads = Vec::new();
            for _ in 0..2 {
                heads.push(capture_request_head(&listener).await);
            }
            heads
        });
        let conversation = || Conversation::new(None, vec![crate::model::Message::user("hi")], 0);
        backend.think(conversation()).await.unwrap();
        backend.think(conversation()).await.unwrap();
        let heads = server.await.unwrap();

        assert_eq!(heads.len(), 2);
        for head in &heads {
            assert_eq!(header_value(head, "x-opencode-client"), Some("koteli"));
        }
        let sessions = heads
            .iter()
            .map(|head| header_value(head, "x-opencode-session"))
            .collect::<Vec<_>>();
        assert!(
            sessions
                .iter()
                .all(|session| session.is_some_and(|value| !value.is_empty()))
        );
        assert_eq!(
            sessions[0], sessions[1],
            "session id stays stable per backend"
        );
    }

    #[tokio::test]
    async fn unrelated_providers_omit_opencode_routing_headers() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let backend = zen_backend(&address, "openrouter");

        let capture = tokio::spawn(async move { capture_request_head(&listener).await });
        backend
            .think(Conversation::new(
                None,
                vec![crate::model::Message::user("hi")],
                0,
            ))
            .await
            .unwrap();
        let head = capture.await.unwrap();

        assert_eq!(header_value(&head, "x-opencode-session"), None);
        assert_eq!(header_value(&head, "x-opencode-client"), None);
    }
}
