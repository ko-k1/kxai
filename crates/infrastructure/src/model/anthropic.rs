//! Anthropic sampling adapter and private wire representation.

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

pub(crate) struct AnthropicConfig {
    pub(crate) base_url: String,
    pub(crate) api_key: String,
    pub(crate) model: String,
    pub(crate) max_tokens: u64,
    pub(crate) temperature: Option<f64>,
}

impl AnthropicConfig {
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
        if self.max_tokens == 0 {
            return Err(anyhow::anyhow!("max_tokens must be greater than zero"));
        }
        Ok(())
    }
}

pub(crate) struct AnthropicBackend {
    client: Client,
    base_url: String,
    api_key: SecretString,
    model: String,
    max_tokens: u64,
    temperature: Option<f64>,
}

impl AnthropicBackend {
    pub(crate) fn new(config: AnthropicConfig) -> Result<Self, anyhow::Error> {
        config.validate()?;
        let client = Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .build()
            .map_err(|e| anyhow::anyhow!("failed to create HTTP client: {e}"))?;
        Ok(Self {
            client,
            base_url: config.base_url.trim_end_matches('/').to_string(),
            api_key: config.api_key.into(),
            model: config.model,
            max_tokens: config.max_tokens,
            temperature: config.temperature,
        })
    }

    #[cfg(test)]
    pub(crate) fn base_url(&self) -> &str {
        &self.base_url
    }

    fn request(&self, conversation: Conversation, stream: bool) -> AnthropicRequest {
        let max_tokens = if conversation.max_tokens > 0 {
            conversation.max_tokens
        } else {
            self.max_tokens
        };
        AnthropicRequest {
            model: self.model.clone(),
            max_tokens,
            messages: convert_messages(&conversation.messages),
            system: conversation.system_prompt,
            temperature: self.temperature,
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
            stream,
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
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    stream: bool,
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
    content: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
struct AnthropicResponse {
    #[serde(default, deserialize_with = "super::deserialize_null_default")]
    content: Vec<serde_json::Value>,
    #[serde(default)]
    usage: Option<AnthropicUsage>,
    #[serde(default)]
    stop_reason: Option<String>,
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
        ExactUsage {
            input_tokens: self.input_tokens,
            output_tokens: self.output_tokens,
            cached_input_tokens: self.cache_read_input_tokens,
            cache_write_tokens: self.cache_creation_input_tokens,
            reasoning_tokens: None,
            total_tokens,
        }
        .finish()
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

#[derive(Default)]
struct AnthropicStreamAccumulator {
    content: String,
    reasoning: String,
    reasoning_signature: Option<String>,
    tools: BTreeMap<u64, PendingAnthropicTool>,
    blocks: BTreeMap<u64, serde_json::Value>,
    usage: AnthropicUsage,
    stop_reason: Option<String>,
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

impl AnthropicStreamAccumulator {
    fn apply(
        &mut self,
        data: &str,
        stream_tx: &Sender<ChatStreamDelta>,
    ) -> Result<(), StreamApplyError> {
        self.size.charge(data.len())?;
        let event: serde_json::Value = serde_json::from_str(data).map_err(|error| {
            tracing::debug!(
                provider_chunk = data.chars().take(2000).collect::<String>().as_str(),
                "Anthropic stream chunk failed to parse"
            );
            StreamApplyError::Protocol(format!(
                "malformed JSON in Anthropic stream: {error}; chunk: {}",
                stream_parse_snippet(data)
            ))
        })?;
        match event["type"].as_str().unwrap_or_default() {
            "ping" => {}
            "message_start" => {
                if let Ok(update) = serde_json::from_value(event["message"]["usage"].clone()) {
                    self.usage.merge(update);
                }
            }
            "message_delta" => {
                if let Ok(update) = serde_json::from_value(event["usage"].clone()) {
                    self.usage.merge(update);
                }
                if let Some(reason) = event["delta"]["stop_reason"].as_str() {
                    validate_stop_reason(Some(reason))?;
                    self.stop_reason = Some(reason.to_string());
                }
            }
            "message_stop" => self.terminal = true,
            "content_block_start" => {
                let index = event["index"]
                    .as_u64()
                    .ok_or_else(|| "Anthropic content block is missing its index".to_string())?;
                let block = event["content_block"].clone();
                match block["type"].as_str().unwrap_or_default() {
                    "text" => {
                        let text = block["text"].as_str().unwrap_or_default();
                        self.content.push_str(text);
                        if !text.is_empty() {
                            koteli_core::chat::try_send_stream_delta(
                                stream_tx,
                                ChatStreamDelta::content(text),
                            )
                            .map_err(|error| StreamApplyError::Protocol(error.to_string()))?;
                        }
                    }
                    "thinking" => {
                        let text = block["thinking"].as_str().unwrap_or_default();
                        self.reasoning.push_str(text);
                        if !text.is_empty() {
                            koteli_core::chat::try_send_stream_delta(
                                stream_tx,
                                ChatStreamDelta::reasoning(text),
                            )
                            .map_err(|error| StreamApplyError::Protocol(error.to_string()))?;
                        }
                    }
                    "tool_use" => {
                        let id = block["id"]
                            .as_str()
                            .filter(|id| !id.is_empty())
                            .ok_or_else(|| "Anthropic tool_use is missing an id".to_string())?;
                        let name = block["name"]
                            .as_str()
                            .filter(|name| !name.is_empty())
                            .ok_or_else(|| {
                                format!("Anthropic tool_use '{id}' is missing a name")
                            })?;
                        self.tools.insert(
                            index,
                            PendingAnthropicTool {
                                id: id.to_string(),
                                name: name.to_string(),
                                input: String::new(),
                            },
                        );
                    }
                    "redacted_thinking" => {}
                    kind => {
                        return Err(format!("unknown Anthropic content block type '{kind}'").into());
                    }
                }
                self.blocks.insert(index, block);
            }
            "content_block_delta" => {
                let index = event["index"]
                    .as_u64()
                    .ok_or_else(|| "Anthropic content delta is missing its index".to_string())?;
                let delta = &event["delta"];
                let block = self
                    .blocks
                    .get_mut(&index)
                    .ok_or_else(|| format!("Anthropic delta references unknown block {index}"))?;
                match delta["type"].as_str().unwrap_or_default() {
                    "text_delta" => {
                        let text = delta["text"].as_str().unwrap_or_default();
                        self.content.push_str(text);
                        append_json_string(block, "text", text);
                        if !text.is_empty() {
                            koteli_core::chat::try_send_stream_delta(
                                stream_tx,
                                ChatStreamDelta::content(text),
                            )
                            .map_err(|error| StreamApplyError::Protocol(error.to_string()))?;
                        }
                    }
                    "thinking_delta" => {
                        let text = delta["thinking"].as_str().unwrap_or_default();
                        self.reasoning.push_str(text);
                        append_json_string(block, "thinking", text);
                        if !text.is_empty() {
                            koteli_core::chat::try_send_stream_delta(
                                stream_tx,
                                ChatStreamDelta::reasoning(text),
                            )
                            .map_err(|error| StreamApplyError::Protocol(error.to_string()))?;
                        }
                    }
                    "signature_delta" => {
                        let signature = delta["signature"].as_str().unwrap_or_default();
                        let current = self.reasoning_signature.get_or_insert_with(String::new);
                        current.push_str(signature);
                        append_json_string(block, "signature", signature);
                    }
                    "input_json_delta" => {
                        let partial = delta["partial_json"].as_str().ok_or_else(|| {
                            format!("Anthropic tool block {index} has a non-string JSON delta")
                        })?;
                        self.tools
                            .get_mut(&index)
                            .ok_or_else(|| {
                                format!("Anthropic JSON delta references unknown tool {index}")
                            })?
                            .input
                            .push_str(partial);
                    }
                    kind => {
                        return Err(format!("unknown Anthropic delta type '{kind}'").into());
                    }
                }
            }
            "content_block_stop" => {
                let index = event["index"]
                    .as_u64()
                    .ok_or_else(|| "Anthropic content stop is missing its index".to_string())?;
                if let Some(tool) = self.tools.get_mut(&index) {
                    let input: serde_json::Value = if tool.input.is_empty() {
                        self.blocks
                            .get(&index)
                            .and_then(|block| block.get("input"))
                            .cloned()
                            .unwrap_or_else(|| serde_json::json!({}))
                    } else {
                        serde_json::from_str(&tool.input).map_err(|error| {
                            format!(
                                "Anthropic tool_use '{}' has invalid streamed JSON: {error}",
                                tool.id
                            )
                        })?
                    };
                    if let Some(block) = self.blocks.get_mut(&index) {
                        block["input"] = input.clone();
                    }
                    tool.input = input.to_string();
                }
            }
            "error" => {
                return Err(StreamApplyError::Provider(event));
            }
            kind => return Err(format!("unknown Anthropic stream event '{kind}'").into()),
        }
        Ok(())
    }
}

fn append_json_string(value: &mut serde_json::Value, key: &str, suffix: &str) {
    let mut text = value[key].as_str().unwrap_or_default().to_string();
    text.push_str(suffix);
    value[key] = serde_json::Value::String(text);
}

fn convert_messages(msgs: &[super::Message]) -> Vec<AnthropicMessage> {
    let mut result: Vec<AnthropicMessage> = Vec::new();
    for m in msgs {
        match m.role {
            MessageRole::User => {
                result.push(AnthropicMessage {
                    role: "user".into(),
                    content: vec![serde_json::json!({
                        "type": "text",
                        "text": m.content,
                    })],
                });
            }
            MessageRole::Assistant => {
                let mut blocks = m
                    .provider_state
                    .as_ref()
                    .filter(|state| state.provider == "anthropic")
                    .and_then(|state| state.data.get("content"))
                    .and_then(serde_json::Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                if !blocks.is_empty() {
                    result.push(AnthropicMessage {
                        role: "assistant".into(),
                        content: blocks,
                    });
                    continue;
                }
                if !m.reasoning.is_empty()
                    && let Some(signature) = &m.reasoning_signature
                {
                    blocks.push(serde_json::json!({
                        "type": "thinking",
                        "thinking": m.reasoning,
                        "signature": signature,
                    }));
                }
                if !m.content.is_empty() {
                    blocks.push(serde_json::json!({ "type": "text", "text": m.content }));
                }
                for tc in &m.tool_calls {
                    blocks.push(serde_json::json!({
                        "type": "tool_use",
                        "id": tc.id,
                        "name": tc.name,
                        "input": tc.args,
                    }));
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
                    content: vec![serde_json::json!({
                        "type": "tool_result",
                        "tool_use_id": tool_use_id,
                        "content": m.content,
                    })],
                });
            }
        }
    }
    result
}

fn validate_stop_reason(reason: Option<&str>) -> Result<(), String> {
    match reason {
        None => Err("Anthropic response did not include a stop reason".into()),
        Some("max_tokens") => Err("Anthropic truncated the response at max_tokens".into()),
        Some("refusal") => Err("Anthropic blocked the response for safety".into()),
        Some(_) => Ok(()),
    }
}

fn anthropic_response_error(
    model: &str,
    request_id: Option<String>,
    attempt_count: usize,
    reason: impl Into<String>,
) -> LLMError {
    LLMError::provider_error(
        "anthropic",
        ProviderErrorKind::InvalidResponse,
        None,
        None,
        reason,
    )
    .with_provider_context(model, request_id, attempt_count)
}

#[async_trait]
impl SamplingBackend for AnthropicBackend {
    async fn think(&self, conversation: Conversation) -> Result<Response, LLMError> {
        let url = format!("{}/v1/messages", self.base_url);
        let body = self.request(conversation, false);

        run_with_retries("anthropic", &self.model, None, |attempt, _attempt_tx| {
            let body = &body;
            let url = &url;
            async move {
                let resp = send_once(
                    "anthropic",
                    &self.model,
                    Duration::from_secs(180),
                    attempt,
                    self.client
                        .post(url)
                        .header("x-api-key", self.api_key.expose())
                        .header("anthropic-version", "2023-06-01")
                        .json(body),
                )
                .await?;
                let response_request_id = request_id(resp.headers());
                let response_body = read_response_body_with_idle_timeout(
                    resp,
                    "anthropic",
                    &self.model,
                    STREAM_IDLE_TIMEOUT,
                )
                .await
                .map_err(classify_llm_error)?;
                let api_resp: AnthropicResponse =
                    serde_json::from_slice(&response_body).map_err(|error| {
                        ClassifiedProviderError::terminal(anthropic_response_error(
                            &self.model,
                            response_request_id.clone(),
                            attempt,
                            format!("failed to parse Anthropic response: {error}"),
                        ))
                    })?;
                validate_stop_reason(api_resp.stop_reason.as_deref()).map_err(|reason| {
                    ClassifiedProviderError::terminal(anthropic_response_error(
                        &self.model,
                        response_request_id.clone(),
                        attempt,
                        reason,
                    ))
                })?;

                let mut content = String::new();
                let mut reasoning = String::new();
                let mut reasoning_signature = None;
                let mut tool_calls = Vec::new();
                for block in &api_resp.content {
                    match block["type"].as_str().unwrap_or_default() {
                        "text" => {
                            if let Some(text) = block["text"].as_str() {
                                content.push_str(text);
                            }
                        }
                        "thinking" => {
                            if let Some(thinking) = block["thinking"].as_str() {
                                reasoning.push_str(thinking);
                            }
                            if let Some(signature) = block["signature"].as_str() {
                                reasoning_signature = Some(signature.to_string());
                            }
                        }
                        "tool_use" => {
                            let id = block["id"]
                                .as_str()
                                .filter(|id| !id.is_empty())
                                .ok_or_else(|| {
                                    ClassifiedProviderError::terminal(anthropic_response_error(
                                        &self.model,
                                        response_request_id.clone(),
                                        attempt,
                                        "Anthropic tool_use block is missing an id",
                                    ))
                                })?;
                            let name = block["name"]
                                .as_str()
                                .filter(|name| !name.is_empty())
                                .ok_or_else(|| {
                                    ClassifiedProviderError::terminal(anthropic_response_error(
                                        &self.model,
                                        response_request_id.clone(),
                                        attempt,
                                        format!("Anthropic tool_use '{id}' is missing a name"),
                                    ))
                                })?;
                            let args = block.get("input").cloned().ok_or_else(|| {
                                ClassifiedProviderError::terminal(anthropic_response_error(
                                    &self.model,
                                    response_request_id.clone(),
                                    attempt,
                                    format!("Anthropic tool_use '{id}' is missing input"),
                                ))
                            })?;
                            tool_calls.push(ToolCall {
                                id: id.to_string(),
                                name: name.to_string(),
                                args,
                            });
                        }
                        _ => {}
                    }
                }
                if content.is_empty() && reasoning.is_empty() && tool_calls.is_empty() {
                    return Err(ClassifiedProviderError::terminal(anthropic_response_error(
                        &self.model,
                        response_request_id,
                        attempt,
                        "Anthropic returned a terminal response with no output",
                    )));
                }
                let provider_state = Some(ProviderState {
                    provider: "anthropic".into(),
                    data: serde_json::json!({ "content": api_resp.content }),
                });
                let usage = api_resp
                    .usage
                    .map(AnthropicUsage::normalized)
                    .unwrap_or_else(|| LlmUsage::estimated(0, content.len().div_ceil(4) as u64));
                Ok(Response {
                    content,
                    reasoning,
                    reasoning_signature,
                    provider_state,
                    token_usage: usage.legacy_total(),
                    usage,
                    tool_calls,
                })
            }
        })
        .await
    }

    async fn think_stream(
        &self,
        conversation: Conversation,
        stream_tx: Sender<ChatStreamDelta>,
    ) -> Result<Response, LLMError> {
        let url = format!("{}/v1/messages", self.base_url);
        let body = self.request(conversation, true);
        run_with_retries(
            "anthropic",
            &self.model,
            Some(&stream_tx),
            |attempt, attempt_tx| {
                let body = &body;
                let url = &url;
                async move {
                    let resp = send_once(
                        "anthropic",
                        &self.model,
                        Duration::from_secs(180),
                        attempt,
                        self.client
                            .post(url)
                            .header("x-api-key", self.api_key.expose())
                            .header("anthropic-version", "2023-06-01")
                            .json(body),
                    )
                    .await?;
                    let response_request_id = request_id(resp.headers());
                    let response_retry_after = parse_retry_after(resp.headers(), SystemTime::now());
                    let mut accumulator = AnthropicStreamAccumulator::default();
                    let mut decoder = SseDecoder::default();
                    let mut stream = resp.bytes_stream();

                    'stream: loop {
                        let next = next_with_idle_timeout(&mut stream, STREAM_IDLE_TIMEOUT)
                            .await
                            .map_err(|_| {
                                ClassifiedProviderError::retryable(
                                    LLMError::provider_error(
                                        "anthropic",
                                        ProviderErrorKind::Timeout,
                                        None,
                                        None,
                                        format!(
                                            "Anthropic stream was idle for {STREAM_IDLE_TIMEOUT:?}"
                                        ),
                                    )
                                    .with_provider_context(
                                        &self.model,
                                        response_request_id.clone(),
                                        attempt,
                                    ),
                                )
                            })?;
                        let Some(chunk) = next else { break };
                        let chunk = chunk.map_err(|error| {
                            let mut classified = classify_reqwest_error(
                                "anthropic",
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
                        for data in decoder.push(&chunk).map_err(|error| {
                            ClassifiedProviderError::terminal(anthropic_response_error(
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
                                        "anthropic",
                                        &self.model,
                                        response_request_id.clone(),
                                        attempt,
                                        response_retry_after,
                                        &value,
                                    ),
                                    StreamApplyError::Protocol(reason) => {
                                        ClassifiedProviderError::terminal(anthropic_response_error(
                                            &self.model,
                                            response_request_id.clone(),
                                            attempt,
                                            reason,
                                        ))
                                    }
                                })?;
                            if accumulator.terminal {
                                break 'stream;
                            }
                        }
                    }
                    if !accumulator.terminal {
                        for data in decoder.finish().map_err(|error| {
                            ClassifiedProviderError::terminal(anthropic_response_error(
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
                                        "anthropic",
                                        &self.model,
                                        response_request_id.clone(),
                                        attempt,
                                        response_retry_after,
                                        &value,
                                    ),
                                    StreamApplyError::Protocol(reason) => {
                                        ClassifiedProviderError::terminal(anthropic_response_error(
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
                                "anthropic",
                                ProviderErrorKind::Network,
                                None,
                                None,
                                "Anthropic stream ended before message_stop",
                            )
                            .with_provider_context(
                                &self.model,
                                response_request_id,
                                attempt,
                            ),
                        ));
                    }

                    let mut tool_calls = Vec::with_capacity(accumulator.tools.len());
                    for tool in accumulator.tools.into_values() {
                        let args = serde_json::from_str(&tool.input).map_err(|error| {
                            ClassifiedProviderError::terminal(anthropic_response_error(
                                &self.model,
                                None,
                                attempt,
                                format!(
                                    "Anthropic tool_use '{}' has invalid streamed JSON: {error}",
                                    tool.id
                                ),
                            ))
                        })?;
                        tool_calls.push(ToolCall {
                            id: tool.id,
                            name: tool.name,
                            args,
                        });
                    }
                    if accumulator.content.is_empty()
                        && accumulator.reasoning.is_empty()
                        && tool_calls.is_empty()
                    {
                        return Err(ClassifiedProviderError::terminal(anthropic_response_error(
                            &self.model,
                            response_request_id,
                            attempt,
                            "Anthropic returned a terminal stream with no output",
                        )));
                    }
                    let usage = if accumulator.usage.input_tokens.is_some()
                        || accumulator.usage.output_tokens.is_some()
                    {
                        accumulator.usage.normalized()
                    } else {
                        LlmUsage::estimated(
                            0,
                            (accumulator.content.len() + accumulator.reasoning.len()).div_ceil(4)
                                as u64,
                        )
                    };
                    let provider_state = Some(ProviderState {
                        provider: "anthropic".into(),
                        data: serde_json::json!({
                            "content": accumulator.blocks.into_values().collect::<Vec<_>>()
                        }),
                    });
                    Ok(Response {
                        content: accumulator.content,
                        reasoning: accumulator.reasoning,
                        reasoning_signature: accumulator.reasoning_signature,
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
    fn request_avoids_guessed_thinking_and_replays_signed_state() {
        let backend = AnthropicBackend::new(AnthropicConfig {
            base_url: "http://localhost".into(),
            api_key: "test".into(),
            model: "claude-sonnet-4-20250514".into(),
            max_tokens: 4000,
            temperature: Some(0.7),
        })
        .unwrap();
        let body =
            serde_json::to_value(backend.request(Conversation::new(None, Vec::new(), 0), true))
                .unwrap();
        assert_eq!(body["stream"], true);
        assert!(body.get("thinking").is_none());
        assert_eq!(body["temperature"], 0.7);

        let mut message = crate::model::Message::assistant("");
        message.reasoning = "summary".into();
        message.reasoning_signature = Some("signed".into());
        let messages = serde_json::to_value(convert_messages(&[message])).unwrap();
        assert_eq!(messages[0]["content"][0]["type"], "thinking");
        assert_eq!(messages[0]["content"][0]["signature"], "signed");

        let redacted = serde_json::json!({"type":"redacted_thinking","data":"opaque"});
        let mut message = crate::model::Message::assistant("");
        message.provider_state = Some(ProviderState {
            provider: "anthropic".into(),
            data: serde_json::json!({"content":[redacted.clone()]}),
        });
        let replay = serde_json::to_value(convert_messages(&[message])).unwrap();
        assert_eq!(replay[0]["content"][0], redacted);
    }

    #[test]
    fn streamed_tool_json_is_strict_and_message_stop_is_terminal() {
        let (tx, _rx) = tokio::sync::mpsc::channel(koteli_core::chat::CHAT_STREAM_CHANNEL_CAPACITY);
        let mut malformed = AnthropicStreamAccumulator::default();
        malformed
            .apply(
                r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"call-1","name":"read","input":{}}}"#,
                &tx,
            )
            .unwrap();
        malformed
            .apply(
                r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{"}}"#,
                &tx,
            )
            .unwrap();
        assert!(
            malformed
                .apply(r#"{"type":"content_block_stop","index":0}"#, &tx)
                .is_err()
        );

        let mut complete = AnthropicStreamAccumulator::default();
        complete.apply(r#"{"type":"message_stop"}"#, &tx).unwrap();
        assert!(complete.terminal);
    }

    #[test]
    fn tolerates_explicit_null_content() {
        let nulled: AnthropicResponse =
            serde_json::from_value(serde_json::json!({"content": null})).unwrap();
        assert!(nulled.content.is_empty());

        let missing: AnthropicResponse = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(missing.content.is_empty());
    }
}
