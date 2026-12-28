//! Anthropic sampling adapter and private wire representation.

use async_trait::async_trait;
use koteli_core::model::{ChatStreamDelta, ProviderState};
use koteli_core::tool::ToolCall;
use koteli_shared::context::LlmUsage;
use koteli_shared::error::LLMError;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::Duration;
use tokio::sync::mpsc::Sender;

use super::http::{
    ClassifiedProviderError, RetryPolicy, STREAM_IDLE_TIMEOUT, classify_llm_error, provider_client,
    read_response_body_with_idle_timeout, request_id, run_with_retries, send_once,
};
use super::secret::SecretString;
use super::stream::{
    SseAccumulator, StreamApplyError, StreamAttempt, StreamStep, drive_sse_stream,
    estimated_output_usage, provider_response_error,
};
use super::usage::ExactUsage;
use super::{Conversation, MessageRole, Response, SamplingBackend, stream_parse_snippet};

/// How long Anthropic may take to send response headers.
///
/// WHY longer than [`super::http::RESPONSE_HEADER_TIMEOUT`]: kept at the value
/// this adapter has always used; extended thinking can delay the first byte.
const ANTHROPIC_RESPONSE_HEADER_TIMEOUT: Duration = Duration::from_secs(180);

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
    retries: RetryPolicy,
}

impl AnthropicBackend {
    pub(crate) fn new(config: AnthropicConfig) -> Result<Self, anyhow::Error> {
        config.validate()?;
        let client = provider_client()?;
        Ok(Self {
            client,
            base_url: config.base_url.trim_end_matches('/').to_string(),
            api_key: config.api_key.into(),
            model: config.model,
            max_tokens: config.max_tokens,
            temperature: config.temperature,
            retries: RetryPolicy::default(),
        })
    }

    /// The same backend, retrying its calls under `retries`.
    pub(crate) fn with_retries(mut self, retries: RetryPolicy) -> Self {
        self.retries = retries;
        self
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
        let effort = super::requested_effort(conversation.reasoning_effort);
        // WHY with the tools still declared: see `Conversation::text_only`;
        // `none` is a choice the API allows while the model thinks.
        let tool_choice = (conversation.text_only && !conversation.tools.is_empty())
            .then_some(AnthropicToolChoice { r#type: "none" });
        // WHY only with tools: a write to the cache costs a quarter more than
        // plain input, which pays off when the next call repeats it. An
        // agent's calls do; a compaction or another single question does not.
        let repeated = !conversation.tools.is_empty();
        let mut messages = convert_messages(&conversation.messages);
        // WHY not with `text_only`: another `tool_choice` starts the messages'
        // cache anew, and no later request has this one.
        if repeated && !conversation.text_only {
            mark_last_block(&mut messages);
        }
        AnthropicRequest {
            model: self.model.clone(),
            max_tokens,
            messages,
            // WHY a mark of its own: tools and prompt are the same in another
            // session, a subagent, or after the messages changed.
            system: conversation
                .system_prompt
                .filter(|prompt| !prompt.trim().is_empty())
                .map(|text| {
                    [AnthropicSystemBlock {
                        r#type: "text",
                        text,
                        cache_control: repeated.then_some(CacheControl::EPHEMERAL),
                    }]
                }),
            // WHY dropped with a level: the API refuses non-default sampling
            // while the model thinks.
            temperature: self.temperature.filter(|_| effort.is_none()),
            // WHY adaptive thinking with `output_config.effort`, not a token
            // budget: current models refuse `budget_tokens` with a 400, and
            // some run without thinking unless it is turned on explicitly.
            thinking: effort.map(|_| AnthropicThinking { r#type: "adaptive" }),
            output_config: effort.map(|level| AnthropicOutputConfig {
                effort: level.as_str(),
            }),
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
            tool_choice,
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
    system: Option<[AnthropicSystemBlock; 1]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    thinking: Option<AnthropicThinking>,
    #[serde(skip_serializing_if = "Option::is_none")]
    output_config: Option<AnthropicOutputConfig>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tools: Option<Vec<AnthropicToolDef>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_choice: Option<AnthropicToolChoice>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    stream: bool,
}

#[derive(Serialize)]
struct AnthropicSystemBlock {
    r#type: &'static str,
    text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    cache_control: Option<CacheControl>,
}

/// Marks a block up to which the API keeps the request, for five minutes, so
/// a request that starts the same reads that part at a fraction of its price
/// (T-519).
///
/// WHY on blocks, not once at the top level: a server that only speaks this
/// API may refuse a field it does not know there, as Amazon Bedrock does.
#[derive(Serialize)]
struct CacheControl {
    r#type: &'static str,
}

impl CacheControl {
    const EPHEMERAL: Self = Self {
        r#type: "ephemeral",
    };
}

#[derive(Serialize)]
struct AnthropicToolChoice {
    r#type: &'static str,
}

#[derive(Serialize)]
struct AnthropicThinking {
    r#type: &'static str,
}

#[derive(Serialize)]
struct AnthropicOutputConfig {
    effort: &'static str,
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
        // WHY added: this API's `input_tokens` is only what its cache neither
        // held nor took, while `LlmUsage` counts all of the input there.
        let input_tokens = self.input_tokens.map(|uncached| {
            uncached
                .saturating_add(self.cache_creation_input_tokens.unwrap_or_default())
                .saturating_add(self.cache_read_input_tokens.unwrap_or_default())
        });
        let total_tokens = input_tokens
            .zip(self.output_tokens)
            .map(|(input, output)| input.saturating_add(output));
        ExactUsage {
            input_tokens,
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
}

impl SseAccumulator for AnthropicStreamAccumulator {
    fn apply(
        &mut self,
        data: &str,
        deltas: &mut Vec<ChatStreamDelta>,
    ) -> Result<StreamStep, StreamApplyError> {
        self.apply_event(data, deltas)?;
        Ok(if self.terminal {
            StreamStep::Stop
        } else {
            StreamStep::Continue
        })
    }

    fn is_terminal(&self) -> bool {
        self.terminal
    }
}

impl AnthropicStreamAccumulator {
    fn apply_event(
        &mut self,
        data: &str,
        deltas: &mut Vec<ChatStreamDelta>,
    ) -> Result<(), StreamApplyError> {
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
                            deltas.push(ChatStreamDelta::content(text));
                        }
                    }
                    "thinking" => {
                        let text = block["thinking"].as_str().unwrap_or_default();
                        self.reasoning.push_str(text);
                        if !text.is_empty() {
                            deltas.push(ChatStreamDelta::reasoning(text));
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
                            deltas.push(ChatStreamDelta::content(text));
                        }
                    }
                    "thinking_delta" => {
                        let text = delta["thinking"].as_str().unwrap_or_default();
                        self.reasoning.push_str(text);
                        append_json_string(block, "thinking", text);
                        if !text.is_empty() {
                            deltas.push(ChatStreamDelta::reasoning(text));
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
                // WHY: Anthropic reads an image best when it comes before
                // the question about it.
                let mut content: Vec<serde_json::Value> = m
                    .images
                    .iter()
                    .map(|image| {
                        serde_json::json!({
                            "type": "image",
                            "source": {
                                "type": "base64",
                                "media_type": image.media_type,
                                "data": image.data,
                            },
                        })
                    })
                    .collect();
                // WHY: Anthropic refuses an empty or whitespace-only text
                // block, and a message with no block at all.
                if !m.content.trim().is_empty() {
                    content.push(serde_json::json!({
                        "type": "text",
                        "text": m.content,
                    }));
                }
                if !content.is_empty() {
                    result.push(AnthropicMessage {
                        role: "user".into(),
                        content,
                    });
                }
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

/// Mark the last block the API can keep the conversation up to.
fn mark_last_block(messages: &mut [AnthropicMessage]) {
    let keepable = |block: &&mut serde_json::Value| {
        let kind = block.get("type").and_then(serde_json::Value::as_str);
        let empty = block
            .get("text")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|text| text.trim().is_empty());
        // WHY: neither thinking nor empty text can hold a mark.
        !matches!(kind, Some("thinking" | "redacted_thinking")) && !empty
    };
    let last = (messages.iter_mut().rev())
        .flat_map(|message| message.content.iter_mut().rev())
        .find(keepable);
    if let Some(block) = last {
        block["cache_control"] = serde_json::json!(CacheControl::EPHEMERAL);
    }
}

fn validate_stop_reason(reason: Option<&str>) -> Result<(), String> {
    match reason {
        None => Err("Anthropic response did not include a stop reason".into()),
        Some("max_tokens") => Err("Anthropic truncated the response at max_tokens".into()),
        Some("refusal") => Err("Anthropic blocked the response for safety".into()),
        Some(_) => Ok(()),
    }
}

#[async_trait]
impl SamplingBackend for AnthropicBackend {
    async fn think(&self, conversation: Conversation) -> Result<Response, LLMError> {
        let url = format!("{}/v1/messages", self.base_url);
        let body = self.request(conversation, false);

        run_with_retries(
            "anthropic",
            &self.model,
            self.retries,
            None,
            |attempt, _attempt_tx| {
                let body = &body;
                let url = &url;
                async move {
                    let resp = send_once(
                        "anthropic",
                        &self.model,
                        ANTHROPIC_RESPONSE_HEADER_TIMEOUT,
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
                    let api_resp: AnthropicResponse = serde_json::from_slice(&response_body)
                        .map_err(|error| {
                            ClassifiedProviderError::terminal(provider_response_error(
                                "anthropic",
                                &self.model,
                                response_request_id.clone(),
                                attempt,
                                format!("failed to parse Anthropic response: {error}"),
                            ))
                        })?;
                    validate_stop_reason(api_resp.stop_reason.as_deref()).map_err(|reason| {
                        ClassifiedProviderError::terminal(provider_response_error(
                            "anthropic",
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
                                        ClassifiedProviderError::terminal(provider_response_error(
                                            "anthropic",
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
                                    ClassifiedProviderError::terminal(provider_response_error(
                                        "anthropic",
                                        &self.model,
                                        response_request_id.clone(),
                                        attempt,
                                        format!("Anthropic tool_use '{id}' is missing a name"),
                                    ))
                                })?;
                                let args = block.get("input").cloned().ok_or_else(|| {
                                    ClassifiedProviderError::terminal(provider_response_error(
                                        "anthropic",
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
                        return Err(ClassifiedProviderError::terminal(provider_response_error(
                            "anthropic",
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
                        .unwrap_or_else(|| {
                            estimated_output_usage(&content, &reasoning, &tool_calls)
                        });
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
            },
        )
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
            self.retries,
            Some(&stream_tx),
            |attempt, attempt_tx| {
                let body = &body;
                let url = &url;
                async move {
                    let resp = send_once(
                        "anthropic",
                        &self.model,
                        ANTHROPIC_RESPONSE_HEADER_TIMEOUT,
                        attempt,
                        self.client
                            .post(url)
                            .header("x-api-key", self.api_key.expose())
                            .header("anthropic-version", "2023-06-01")
                            .json(body),
                    )
                    .await?;
                    let stream =
                        StreamAttempt::new("anthropic", "Anthropic", &self.model, attempt, &resp);
                    let mut accumulator = AnthropicStreamAccumulator::default();
                    drive_sse_stream(
                        resp,
                        &stream,
                        &mut accumulator,
                        &attempt_tx,
                        "Anthropic stream ended before message_stop",
                    )
                    .await?;

                    let mut tool_calls = Vec::with_capacity(accumulator.tools.len());
                    for tool in accumulator.tools.into_values() {
                        let args = serde_json::from_str(&tool.input).map_err(|error| {
                            stream.invalid_response(format!(
                                "Anthropic tool_use '{}' has invalid streamed JSON: {error}",
                                tool.id
                            ))
                        })?;
                        tool_calls.push(ToolCall {
                            id: tool.id,
                            name: tool.name,
                            args,
                        });
                    }
                    stream.require_output(
                        &accumulator.content,
                        &accumulator.reasoning,
                        !tool_calls.is_empty(),
                    )?;
                    let usage = if accumulator.usage.input_tokens.is_some()
                        || accumulator.usage.output_tokens.is_some()
                    {
                        accumulator.usage.normalized()
                    } else {
                        estimated_output_usage(
                            &accumulator.content,
                            &accumulator.reasoning,
                            &tool_calls,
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
        // T-517: all of the input, as the other providers count it. Only the
        // 4 made the cost of a cached call a fraction of the real one, and
        // the cache's share of it 100%.
        assert_eq!(usage.input_tokens, Some(16));
    }

    #[test]
    fn usage_without_a_cache_is_taken_as_it_is() {
        let usage = AnthropicUsage {
            input_tokens: Some(4),
            output_tokens: Some(3),
            ..AnthropicUsage::default()
        }
        .normalized();
        assert_eq!(usage.input_tokens, Some(4));
        assert_eq!(usage.cached_input_tokens, None);
        assert_eq!(usage.total_tokens, Some(7));

        // An input that was not reported stays unknown.
        let partial = AnthropicUsage {
            cache_read_input_tokens: Some(7),
            ..AnthropicUsage::default()
        }
        .normalized();
        assert_eq!((partial.input_tokens, partial.total_tokens), (None, None));
    }

    /// T-519: every call of a turn paid the full price for the conversation
    /// it repeats.
    #[test]
    fn a_turn_s_request_marks_what_the_next_one_repeats() {
        use koteli_core::model::{Message, ToolDef};

        let backend = AnthropicBackend::new(AnthropicConfig {
            base_url: "http://localhost".into(),
            api_key: "test".into(),
            model: "claude-opus-5-6".into(),
            max_tokens: 4000,
            temperature: None,
        })
        .unwrap();
        let body = |messages: &[Message], tools: bool, text_only: bool| {
            let mut conversation = Conversation::new(Some("Be brief.".into()), messages.into(), 0);
            if tools {
                conversation.tools = vec![ToolDef {
                    name: "read_file".into(),
                    description: "reads".into(),
                    input_schema: serde_json::json!({"type": "object"}),
                    is_destructive: false,
                }];
            }
            conversation.text_only = text_only;
            serde_json::to_value(backend.request(conversation, false)).unwrap()
        };
        let marked = |body: &serde_json::Value| {
            let text = body.to_string();
            (
                body["system"][0]["cache_control"]["type"] == "ephemeral",
                text.matches("cache_control").count(),
            )
        };
        let mut messages = vec![Message::user("first"), Message::assistant("second")];
        messages.push(Message::user("third"));

        let turn = body(&messages, true, false);
        assert_eq!(marked(&turn), (true, 2), "{turn}");
        assert_eq!(turn["system"][0]["text"], "Be brief.");
        let last = &turn["messages"][2]["content"][0];
        assert_eq!(last["text"], "third");
        assert_eq!(last["cache_control"]["type"], "ephemeral");

        // The turn's last allowed call forbids tools, which no later request
        // repeats: only the prompt before it is read again.
        assert_eq!(marked(&body(&messages, true, true)), (true, 1));
        // A compaction or another single question is never repeated.
        assert_eq!(marked(&body(&messages, false, false)), (false, 0));

        // A block of thinking cannot hold a mark.
        let mut thinking = Message::assistant("");
        thinking.reasoning = "hm".into();
        thinking.reasoning_signature = Some("sig".into());
        let ends_thinking = body(&[Message::user("first"), thinking], true, false);
        assert_eq!(marked(&ends_thinking), (true, 2), "{ends_thinking}");
        assert_eq!(
            ends_thinking["messages"][0]["content"][0]["cache_control"]["type"],
            "ephemeral"
        );
    }

    /// I-100 S1: a turn's last allowed call keeps its tools declared and
    /// asks for no tool call.
    #[test]
    fn a_text_only_request_declares_its_tools_and_asks_for_no_call() {
        let backend = AnthropicBackend::new(AnthropicConfig {
            base_url: "http://localhost".into(),
            api_key: "test".into(),
            model: "claude-opus-5-5".into(),
            max_tokens: 4000,
            temperature: None,
        })
        .unwrap();
        let body = |text_only| {
            let mut conversation =
                Conversation::new(None, vec![crate::model::Message::user("hi")], 0);
            conversation.tools = vec![koteli_core::model::ToolDef {
                name: "read_file".into(),
                description: "reads".into(),
                input_schema: serde_json::json!({"type": "object"}),
                is_destructive: false,
            }];
            conversation.text_only = text_only;
            serde_json::to_value(backend.request(conversation, false)).unwrap()
        };

        let (auto, text_only) = (body(false), body(true));

        assert!(auto.get("tool_choice").is_none(), "{auto}");
        assert_eq!(
            text_only["tool_choice"],
            serde_json::json!({"type": "none"}),
            "{text_only}"
        );
        assert_eq!(text_only["tools"], auto["tools"], "the tools stay declared");
    }

    #[test]
    fn a_reasoning_level_turns_on_adaptive_thinking_at_that_effort() {
        use koteli_shared::reasoning::ReasoningEffort;

        let backend = AnthropicBackend::new(AnthropicConfig {
            base_url: "http://localhost".into(),
            api_key: "test".into(),
            model: "claude-opus-5-5".into(),
            max_tokens: 4000,
            temperature: Some(0.7),
        })
        .unwrap();
        let body = |effort| {
            let mut conversation = Conversation::new(None, Vec::new(), 0);
            conversation.reasoning_effort = effort;
            serde_json::to_value(backend.request(conversation, false)).unwrap()
        };

        for (level, name) in [
            (ReasoningEffort::Low, "low"),
            (ReasoningEffort::Medium, "medium"),
            (ReasoningEffort::High, "high"),
        ] {
            let sent = body(Some(level));
            assert_eq!(sent["thinking"], serde_json::json!({ "type": "adaptive" }));
            assert_eq!(sent["output_config"], serde_json::json!({ "effort": name }));
            assert!(
                sent.get("temperature").is_none(),
                "sampling is refused while thinking: {sent}"
            );
            assert!(
                sent.get("budget_tokens").is_none()
                    && sent["thinking"].get("budget_tokens").is_none()
            );
        }
        for effort in [None, Some(ReasoningEffort::Off)] {
            let sent = body(effort);
            assert!(sent.get("thinking").is_none(), "{effort:?}: {sent}");
            assert!(sent.get("output_config").is_none(), "{effort:?}: {sent}");
            assert_eq!(sent["temperature"], 0.7, "{effort:?}");
        }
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

    /// Anthropic refuses an empty or whitespace-only text block.
    #[test]
    fn an_empty_user_text_is_left_out() {
        let image = crate::model::ImageInput {
            media_type: "image/png".into(),
            data: "AAAA".into(),
        };
        let messages = serde_json::to_value(convert_messages(&[
            crate::model::Message::user("hi"),
            crate::model::Message::user(" \n"),
            crate::model::Message::user("").with_images(vec![image]),
        ]))
        .unwrap();

        let messages = messages.as_array().unwrap();
        assert_eq!(messages.len(), 2, "{messages:?}");
        assert_eq!(messages[0]["content"][0]["text"], "hi");
        let content = messages[1]["content"].as_array().unwrap();
        assert_eq!(content.len(), 1, "{content:?}");
        assert_eq!(content[0]["type"], "image");
    }

    #[test]
    fn user_images_come_before_the_text_as_base64_blocks() {
        let image = crate::model::ImageInput {
            media_type: "image/png".into(),
            data: "AAAA".into(),
        };
        let messages = serde_json::to_value(convert_messages(&[
            crate::model::Message::user("what is this?").with_images(vec![image]),
            crate::model::Message::user("plain"),
        ]))
        .unwrap();

        let content = &messages[0]["content"];
        assert_eq!(
            content[0],
            serde_json::json!({
                "type": "image",
                "source": {"type": "base64", "media_type": "image/png", "data": "AAAA"}
            })
        );
        assert_eq!(content[1]["text"], "what is this?");
        assert_eq!(messages[1]["content"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn streamed_tool_json_is_strict_and_message_stop_is_terminal() {
        let mut tx = Vec::new();
        let mut malformed = AnthropicStreamAccumulator::default();
        malformed
            .apply(
                r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"call-1","name":"read","input":{}}}"#,
                &mut tx,
            )
            .unwrap();
        malformed
            .apply(
                r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{"}}"#,
                &mut tx,
            )
            .unwrap();
        assert!(
            malformed
                .apply(r#"{"type":"content_block_stop","index":0}"#, &mut tx)
                .is_err()
        );

        let mut complete = AnthropicStreamAccumulator::default();
        complete
            .apply(r#"{"type":"message_stop"}"#, &mut tx)
            .unwrap();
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
