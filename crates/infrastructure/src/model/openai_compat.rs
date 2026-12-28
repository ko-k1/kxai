//! OpenAI-compatible sampling adapter and private wire representation.

use async_trait::async_trait;
use koteli_core::model::{ChatRetryStatus, ChatStreamDelta, ProviderState};
use koteli_core::tool::ToolCall;
use koteli_shared::context::LlmUsage;
use koteli_shared::error::{LLMError, ProviderErrorKind};
use koteli_shared::reasoning::{ReasoningEffort, thinking_can_be_turned_off};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use tokio::sync::mpsc::Sender;
use uuid::Uuid;

use super::http::{
    ClassifiedProviderError, FirstAnswer, RetryPolicy, STREAM_IDLE_TIMEOUT, classify_llm_error,
    classify_stream_error, provider_client, read_response_body_with_idle_timeout, request_id,
    run_with_retries, send_once,
};
use super::secret::SecretString;
use super::stream::{
    SseAccumulator, StreamApplyError, StreamAttempt, StreamStep, drive_sse_stream,
    estimated_output_usage, provider_response_error,
};
use super::usage::ExactUsage;
use super::{Conversation, MessageRole, Response, SamplingBackend, stream_parse_snippet};

/// The most output tokens a request asks for when its conversation sets no
/// limit of its own (I-103 S8).
///
/// WHY: on LM Studio's `qwen4-35b-a3b` a request with no limit now and then
/// reasoned for 3,000–13,000 tokens where one with this limit stayed under
/// 2,000: replaying P12's planning call ten times each, 8 of 20 calls without
/// a limit reasoned past 2,000 tokens and none of 20 with it, at 251 s a
/// call against 95 s. The parity runs set pi's limit to the same.
///
/// A server may refuse a request for it, and is then asked again without it
/// ([`Answer::DefaultLimitRefused`]).
const DEFAULT_OUTPUT_LIMIT: u64 = 8_192;

/// How a request bounds its output when its conversation sets no limit.
#[derive(Clone, Copy, PartialEq, Eq)]
enum OutputLimit {
    /// [`DEFAULT_OUTPUT_LIMIT`].
    Default,
    /// None: the request asked again after the default cut its answer, or
    /// the server refused it with the default.
    None,
}

/// What became of one request.
enum Answer {
    Whole(Response),
    /// [`DEFAULT_OUTPUT_LIMIT`] cut it, after it spent these tokens.
    CutAtDefaultLimit(LlmUsage),
    /// The server refused a request that carried [`DEFAULT_OUTPUT_LIMIT`],
    /// before any of an answer.
    ///
    /// WHY its own case (I-103 S13): the limit alone can be why. vLLM and
    /// OpenRouter add it to the prompt and refuse what passes the context
    /// window, though the prompt fits, and a server refuses more than its
    /// model's output cap (4,096 tokens on some). pi fits its limit into the
    /// window first; this adapter is not told the window.
    DefaultLimitRefused,
}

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
    retries: RetryPolicy,
    first_answer: FirstAnswer,
}

impl OpenAiCompatibleBackend {
    pub(crate) fn new(config: OpenAiCompatConfig) -> Result<Self, anyhow::Error> {
        config.validate()?;
        let client = provider_client()?;
        let first_answer = FirstAnswer::of(&config.provider_name, &config.base_url);
        Ok(Self {
            client,
            first_answer,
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
            retries: RetryPolicy::default(),
        })
    }

    /// The same backend, retrying its calls under `retries`.
    pub(crate) fn with_retries(mut self, retries: RetryPolicy) -> Self {
        self.retries = retries;
        self
    }

    /// Attach OpenCode gateway routing headers. Scoped to the `opencode*`
    /// provider family: other gateways must never see client-specific
    /// headers they did not ask for.
    /// The chat-completions request for `conversation`.
    ///
    /// WHY one builder: the streaming and non-streaming paths each built the
    /// body (one typed, one with `json!`) and drifted — only one limited
    /// `tool_call_id` to tool messages, as the API requires.
    fn chat_request(&self, conversation: &Conversation, stream: bool) -> ChatRequest {
        self.limited_request(conversation, stream, OutputLimit::Default)
    }

    fn limited_request(
        &self,
        conversation: &Conversation,
        stream: bool,
        limit: OutputLimit,
    ) -> ChatRequest {
        let own_limit = (conversation.max_tokens > 0).then_some(conversation.max_tokens);
        let default_limit =
            (own_limit.is_none() && limit == OutputLimit::Default).then_some(DEFAULT_OUTPUT_LIMIT);
        let openai = self.provider_name == "openai";
        let mut messages = Vec::new();
        // WHY no empty texts: Cohere behind Kilo refused an empty text
        // ("'text' field must not be empty"); such a message says nothing.
        if let Some(system) = conversation
            .system_prompt
            .as_ref()
            .filter(|text| !text.is_empty())
        {
            messages.push(Message {
                role: "system".into(),
                content: system.clone().into(),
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
            let is_assistant = msg.role == MessageRole::Assistant;
            // WHY left out: a turn that answered with reasoning only carries
            // nothing a provider accepts; Cohere behind Kilo refused it
            // replayed with empty content, with or without its reasoning
            // (T-146). The Anthropic adapter leaves it out too.
            if is_assistant && msg.content.is_empty() && msg.tool_calls.is_empty() {
                continue;
            }
            if msg.role == MessageRole::User && msg.content.is_empty() && msg.images.is_empty() {
                continue;
            }
            let tool_calls = if is_assistant {
                msg.tool_calls
                    .iter()
                    .map(|tc| OpenAiToolCallRequest {
                        id: tc.id.clone(),
                        r#type: "function".into(),
                        function: OpenAiFunctionCallRequest {
                            name: tc.name.clone(),
                            arguments: tc.args.to_string(),
                        },
                    })
                    .collect()
            } else {
                Vec::new()
            };
            // WHY a placeholder: a tool call needs its result, and Cohere
            // refused an empty one ("all elements in tool_results must have
            // the 'outputs' property specified").
            let content = if msg.role == MessageRole::Tool && msg.content.is_empty() {
                EMPTY_TOOL_RESULT.into()
            } else {
                openai_content(msg)
            };
            messages.push(Message {
                role: role.to_string(),
                content,
                reasoning_content: (is_assistant
                    && !msg.tool_calls.is_empty()
                    && !msg.reasoning.is_empty())
                .then(|| msg.reasoning.clone()),
                reasoning_details: is_assistant
                    .then(|| {
                        msg.provider_state
                            .as_ref()
                            .filter(|state| state.provider == self.provider_name)
                            .and_then(|state| state.data.get("reasoning_details"))
                            .cloned()
                    })
                    .flatten(),
                tool_call_id: (msg.role == MessageRole::Tool)
                    .then(|| msg.tool_call_id.clone())
                    .flatten(),
                tool_calls,
            });
        }

        let tools = (!conversation.tools.is_empty()).then(|| {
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
                .collect()
        });

        ChatRequest {
            model: self.model.clone(),
            messages,
            max_tokens: own_limit.or(default_limit.filter(|_| !openai)),
            max_completion_tokens: default_limit.filter(|_| openai),
            default_limit: default_limit.is_some(),
            temperature: self.temperature,
            // WHY the top-level Chat Completions field: it is the one OpenAI
            // documents, and `low`/`medium`/`high` are the values every
            // reasoning model there accepts.
            reasoning_effort: match conversation.reasoning_effort {
                Some(ReasoningEffort::Off) if thinking_can_be_turned_off(&self.provider_name) => {
                    Some("none")
                }
                effort => super::requested_effort(effort).map(ReasoningEffort::as_str),
            },
            // WHY with the tools still declared: see `Conversation::text_only`.
            tool_choice: (conversation.text_only && tools.is_some()).then_some("none"),
            tools,
            stream,
            // WHY: without it a stream carries no usage, and every streamed
            // turn fell back to an estimate (seen live on inferx).
            stream_options: stream.then_some(StreamOptions {
                include_usage: true,
            }),
        }
    }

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
    /// WHY a second field, for OpenAI's own API only: its reasoning models
    /// refuse `max_tokens`, while a strict server elsewhere (Mistral's)
    /// refuses a field it does not know; every OpenAI-compatible server knows
    /// `max_tokens`.
    #[serde(skip_serializing_if = "Option::is_none")]
    max_completion_tokens: Option<u64>,
    /// The request carries [`DEFAULT_OUTPUT_LIMIT`], not a limit of the
    /// conversation's own.
    #[serde(skip)]
    default_limit: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_effort: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tools: Option<Vec<OpenAiToolDef>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_choice: Option<&'static str>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream_options: Option<StreamOptions>,
}

#[derive(Serialize)]
struct StreamOptions {
    include_usage: bool,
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

/// A message's `content`: a plain string, or text and image parts when the
/// message carries images.
///
/// WHY: a text-only message keeps the plain string, so every request without
/// images is byte-identical to before and providers without vision never see
/// the array form.
/// What an empty tool result is sent as.
const EMPTY_TOOL_RESULT: &str = "(no output)";

fn openai_content(message: &super::Message) -> serde_json::Value {
    if message.images.is_empty() {
        return message.content.clone().into();
    }
    let mut parts = Vec::new();
    if !message.content.is_empty() {
        parts.push(serde_json::json!({ "type": "text", "text": message.content }));
    }
    parts.extend(message.images.iter().map(|image| {
        serde_json::json!({
            "type": "image_url",
            "image_url": { "url": format!("data:{};base64,{}", image.media_type, image.data) },
        })
    }));
    serde_json::Value::Array(parts)
}

#[derive(Serialize)]
struct Message {
    role: String,
    content: serde_json::Value,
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
    /// Groq streams its totals here instead of in `usage`.
    #[serde(default)]
    x_groq: Option<GroqExtension>,
    #[serde(default)]
    error: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct GroqExtension {
    #[serde(default)]
    usage: Option<Usage>,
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
    /// The stream ended at its output limit.
    truncated: bool,
}

impl SseAccumulator for OpenAiStreamAccumulator {
    fn apply(
        &mut self,
        data: &str,
        deltas: &mut Vec<ChatStreamDelta>,
    ) -> Result<StreamStep, StreamApplyError> {
        Ok(if self.apply_event(data, deltas)? {
            StreamStep::Stop
        } else {
            StreamStep::Continue
        })
    }

    fn is_terminal(&self) -> bool {
        self.terminal
    }
}

impl OpenAiStreamAccumulator {
    /// Apply one event; `true` once the `[DONE]` sentinel ends the stream.
    fn apply_event(
        &mut self,
        data: &str,
        deltas: &mut Vec<ChatStreamDelta>,
    ) -> Result<bool, StreamApplyError> {
        if data == "[DONE]" {
            self.terminal = true;
            return Ok(true);
        }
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
        if let Some(usage) = chunk
            .usage
            .or_else(|| chunk.x_groq.and_then(|groq| groq.usage))
        {
            self.usage = Some(usage);
        }
        for choice in chunk.choices {
            if let Some(reason) = choice.finish_reason.as_deref() {
                // WHY not refused here: the caller knows whether the limit
                // was its own or the default, which is asked for again.
                if is_truncation(reason) {
                    self.truncated = true;
                } else {
                    validate_finish_reason(Some(reason))?;
                }
                self.terminal = true;
            }
            if let Some(content) = choice.delta.content {
                self.content.push_str(&content);
                deltas.push(ChatStreamDelta::content(content));
            }
            if let Some(delta) = choice
                .delta
                .reasoning_content
                .or(choice.delta.reasoning)
                .filter(|text| !text.is_empty())
            {
                self.reasoning.push_str(&delta);
                deltas.push(ChatStreamDelta::reasoning(delta));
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
        // WHY not stop at `finish_reason`: the usage chunk follows it (see
        // `TRAILING_EVENT_GRACE`); only `[DONE]` ends the stream here.
        Ok(false)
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
        let reasoning_tokens = self
            .completion_tokens_details
            .and_then(|details| details.reasoning_tokens);
        // WHY subtracted: `completion_tokens` includes the reasoning tokens,
        // while `LlmUsage` keeps them apart (as Gemini reports them), and
        // every sum adds the two.
        let output_tokens = self
            .completion_tokens
            .map(|completion| completion.saturating_sub(reasoning_tokens.unwrap_or_default()));
        ExactUsage {
            input_tokens: self.prompt_tokens,
            output_tokens,
            cached_input_tokens: self
                .prompt_tokens_details
                .and_then(|details| details.cached_tokens),
            cache_write_tokens: None,
            reasoning_tokens,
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
    // WHY: a call to a tool without parameters may come with no arguments
    // at all, which means none, not malformed JSON.
    let args = if arguments.trim().is_empty() {
        serde_json::json!({})
    } else {
        serde_json::from_str(arguments)
            .map_err(|error| format!("tool call '{id}' has invalid JSON arguments: {error}"))?
    };
    Ok(ToolCall { id, name, args })
}

const TRUNCATED: &str = "provider truncated the response";

fn is_truncation(reason: &str) -> bool {
    matches!(reason, "length" | "max_tokens")
}

fn validate_finish_reason(reason: Option<&str>) -> Result<(), String> {
    match reason {
        None => Err("response did not include a terminal finish reason".into()),
        Some(reason) if is_truncation(reason) => Err(TRUNCATED.into()),
        Some("content_filter" | "safety") => Err("provider blocked the response for safety".into()),
        Some(_) => Ok(()),
    }
}

#[async_trait]
impl SamplingBackend for OpenAiCompatibleBackend {
    async fn think(&self, conversation: Conversation) -> Result<Response, LLMError> {
        let body = self.chat_request(&conversation, false);
        let spent = match self.answer(&body).await? {
            Answer::Whole(response) => return Ok(response),
            Answer::CutAtDefaultLimit(spent) => {
                self.log_cut();
                spent
            }
            Answer::DefaultLimitRefused => LlmUsage::default(),
        };
        let body = self.limited_request(&conversation, false, OutputLimit::None);
        self.without_limit(self.answer(&body).await?, &spent)
    }

    async fn think_stream(
        &self,
        conversation: Conversation,
        stream_tx: Sender<ChatStreamDelta>,
    ) -> Result<Response, LLMError> {
        let body = self.chat_request(&conversation, true);
        let spent = match self.stream_answer(&body, &stream_tx).await? {
            Answer::Whole(response) => return Ok(response),
            // WHY no notice: the reader was sent nothing yet.
            Answer::DefaultLimitRefused => LlmUsage::default(),
            Answer::CutAtDefaultLimit(spent) => {
                self.log_cut();
                // WHY reset: the reader holds the cut answer, which the
                // answer asked for again replaces, as after a provider retry.
                let notice = ChatStreamDelta::retry(ChatRetryStatus {
                    attempt: 2,
                    max_attempts: 2,
                    delay_ms: 0,
                    kind: ProviderErrorKind::InvalidResponse,
                    message: format!(
                        "the answer reached the {DEFAULT_OUTPUT_LIMIT}-token output limit; asking again without it"
                    ),
                    reset_partial: true,
                });
                if stream_tx.send(notice).await.is_err() {
                    tracing::debug!("model stream reader left before the retry was announced");
                }
                spent
            }
        };
        let body = self.limited_request(&conversation, true, OutputLimit::None);
        self.without_limit(self.stream_answer(&body, &stream_tx).await?, &spent)
    }
}

impl OpenAiCompatibleBackend {
    /// `body`'s answer, not streamed.
    async fn answer(&self, body: &ChatRequest) -> Result<Answer, LLMError> {
        let url = format!("{}/chat/completions", self.base_url.trim_end_matches('/'));

        run_with_retries(
            &self.provider_name,
            &self.model,
            self.retries,
            None,
            |attempt, _attempt_tx| {
                let url = &url;
                async move {
                    let mut request = self.client.post(url).json(body);
                    if !self.api_key.is_empty() {
                        request = request
                            .header("Authorization", format!("Bearer {}", self.api_key.expose()));
                    }
                    request = self.with_routing_headers(request);
                    let sent = send_once(
                        &self.provider_name,
                        &self.model,
                        self.first_answer,
                        attempt,
                        request,
                    )
                    .await;
                    let resp = match sent {
                        Err(error) if self.may_refuse_the_limit(body, &error) => {
                            return Ok(Answer::DefaultLimitRefused);
                        }
                        sent => sent?,
                    };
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
                        // WHY: a local server may answer 200 and put its
                        // refusal in the body, as LM Studio's streams do.
                        if let Ok(body) =
                            serde_json::from_slice::<serde_json::Value>(&response_body)
                            && body.get("error").is_some_and(|error| !error.is_null())
                        {
                            return classify_stream_error(
                                &self.provider_name,
                                &self.model,
                                response_request_id.clone(),
                                attempt,
                                None,
                                &body,
                            );
                        }
                        ClassifiedProviderError::terminal(provider_response_error(
                            &self.provider_name,
                            &self.model,
                            response_request_id.clone(),
                            attempt,
                            "no choices in response",
                        ))
                    })?;
                    if body.default_limit
                        && choice.finish_reason.as_deref().is_some_and(is_truncation)
                    {
                        let text = choice.message.content.unwrap_or_default();
                        return Ok(Answer::CutAtDefaultLimit(chat_resp.usage.map_or_else(
                            || estimated_output_usage(&text, "", &[]),
                            Usage::normalized,
                        )));
                    }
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
                        || estimated_output_usage(&content, &reasoning, &tool_calls),
                        Usage::normalized,
                    );
                    Ok(Answer::Whole(Response {
                        content,
                        reasoning,
                        reasoning_signature: None,
                        provider_state,
                        token_usage: usage.legacy_total(),
                        usage,
                        tool_calls,
                    }))
                }
            },
        )
        .await
    }

    /// `body`'s answer, streamed to `stream_tx`.
    async fn stream_answer(
        &self,
        body: &ChatRequest,
        stream_tx: &Sender<ChatStreamDelta>,
    ) -> Result<Answer, LLMError> {
        let url = format!("{}/chat/completions", self.base_url.trim_end_matches('/'));

        run_with_retries(
            &self.provider_name,
            &self.model,
            self.retries,
            Some(stream_tx),
            |attempt, attempt_tx| {
                let url = &url;
                async move {
                    let mut request = self.client.post(url).json(body);
                    if !self.api_key.is_empty() {
                        request = request
                            .header("Authorization", format!("Bearer {}", self.api_key.expose()));
                    }
                    request = self.with_routing_headers(request);
                    let sent = send_once(
                        &self.provider_name,
                        &self.model,
                        self.first_answer,
                        attempt,
                        request,
                    )
                    .await;
                    let resp = match sent {
                        Err(error) if self.may_refuse_the_limit(body, &error) => {
                            return Ok(Answer::DefaultLimitRefused);
                        }
                        sent => sent?,
                    };
                    let stream = StreamAttempt::new(
                        &self.provider_name,
                        "provider",
                        &self.model,
                        attempt,
                        &resp,
                    )
                    .waiting(self.first_answer);
                    let mut accumulator = OpenAiStreamAccumulator::default();
                    drive_sse_stream(
                        resp,
                        &stream,
                        &mut accumulator,
                        &attempt_tx,
                        "provider stream ended before a terminal event",
                    )
                    .await?;
                    if accumulator.truncated {
                        // WHY only the default: a limit the conversation set
                        // is the caller's, and its cut answer fails as before.
                        if !body.default_limit {
                            return Err(stream.invalid_response(TRUNCATED));
                        }
                        return Ok(Answer::CutAtDefaultLimit(accumulator.usage.map_or_else(
                            || {
                                estimated_output_usage(
                                    &accumulator.content,
                                    &accumulator.reasoning,
                                    &[],
                                )
                            },
                            Usage::normalized,
                        )));
                    }
                    let tool_calls = accumulator
                        .tool_calls
                        .into_values()
                        .map(|call| parse_tool_call(call.id, call.name, &call.arguments))
                        .collect::<Result<Vec<_>, _>>()
                        .map_err(|reason| stream.invalid_response(reason))?;
                    stream.require_output(
                        &accumulator.content,
                        &accumulator.reasoning,
                        !tool_calls.is_empty(),
                    )?;
                    let usage = accumulator.usage.map_or_else(
                        || {
                            estimated_output_usage(
                                &accumulator.content,
                                &accumulator.reasoning,
                                &tool_calls,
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
                    Ok(Answer::Whole(Response {
                        content: accumulator.content,
                        reasoning: accumulator.reasoning,
                        reasoning_signature: None,
                        provider_state,
                        token_usage: usage.legacy_total(),
                        usage,
                        tool_calls,
                    }))
                }
            },
        )
        .await
    }
}

impl OpenAiCompatibleBackend {
    fn log_cut(&self) {
        tracing::info!(
            provider = %self.provider_name,
            model = %self.model,
            limit = DEFAULT_OUTPUT_LIMIT,
            "model answer reached the default output limit; asking again without it"
        );
    }

    /// Whether the server may have refused `body` for the default limit it
    /// carries: it said the request itself is wrong, not the key, the quota,
    /// or the server's state.
    fn may_refuse_the_limit(&self, body: &ChatRequest, refused: &ClassifiedProviderError) -> bool {
        let may = body.default_limit
            && refused.error.provider_kind() == ProviderErrorKind::InvalidRequest;
        if may {
            tracing::info!(
                provider = %self.provider_name,
                model = %self.model,
                limit = DEFAULT_OUTPUT_LIMIT,
                status = refused.error.status_code(),
                "provider refused a request with the default output limit; asking again without it"
            );
        }
        may
    }

    /// The answer asked for again without the default limit, with the tokens
    /// a cut one `spent` counted in.
    fn without_limit(&self, answer: Answer, spent: &LlmUsage) -> Result<Response, LLMError> {
        match answer {
            Answer::Whole(mut response) => {
                add_usage(&mut response.usage, spent);
                response.token_usage = response.usage.legacy_total();
                Ok(response)
            }
            // WHY: a request without the default limit is neither cut nor
            // refused for it.
            Answer::CutAtDefaultLimit(_) | Answer::DefaultLimitRefused => Err(
                provider_response_error(&self.provider_name, &self.model, None, 2, TRUNCATED),
            ),
        }
    }
}

/// `spent` added into `usage`, field by field.
fn add_usage(usage: &mut LlmUsage, spent: &LlmUsage) {
    fn sum(into: &mut Option<u64>, more: Option<u64>) {
        if let Some(more) = more {
            *into = Some(into.unwrap_or_default().saturating_add(more));
        }
    }
    sum(&mut usage.input_tokens, spent.input_tokens);
    sum(&mut usage.output_tokens, spent.output_tokens);
    sum(&mut usage.cached_input_tokens, spent.cached_input_tokens);
    sum(&mut usage.cache_write_tokens, spent.cache_write_tokens);
    sum(&mut usage.reasoning_tokens, spent.reasoning_tokens);
    sum(&mut usage.total_tokens, spent.total_tokens);
}

#[cfg(test)]
mod usage_tests {
    use super::*;
    use koteli_shared::context::LlmUsageStatus;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    /// Read one request whole and return its body.
    async fn read_request(stream: &mut tokio::net::TcpStream) -> serde_json::Value {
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
                return serde_json::from_slice(&request[headers + 4..]).unwrap_or_default();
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
        assert_eq!(normalized.output_tokens, Some(15), "reasoning kept apart");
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

        let mut tx = Vec::new();
        let mut accumulator = OpenAiStreamAccumulator::default();
        // A finish is terminal, but the usage chunk after it is still read.
        assert!(
            !accumulator
                .apply_event(
                    r#"{"choices":[{"delta":{"content":"done"},"finish_reason":"stop"}]}"#,
                    &mut tx,
                )
                .unwrap()
        );
        assert!(accumulator.terminal);
        assert!(
            !accumulator
                .apply_event(
                    r#"{"choices":[],"usage":{"prompt_tokens":41,"completion_tokens":40,"total_tokens":81,"completion_tokens_details":{"reasoning_tokens":28}}}"#,
                    &mut tx,
                )
                .unwrap()
        );
        assert!(accumulator.apply_event("[DONE]", &mut tx).unwrap());
        let usage = accumulator.usage.take().unwrap().normalized();
        assert_eq!(
            (usage.output_tokens, usage.reasoning_tokens),
            (Some(12), Some(28))
        );

        // Groq streams its totals under `x_groq`.
        let mut groq = OpenAiStreamAccumulator::default();
        groq.apply_event(
            r#"{"choices":[],"x_groq":{"usage":{"prompt_tokens":5,"completion_tokens":7}}}"#,
            &mut tx,
        )
        .unwrap();
        assert_eq!(
            groq.usage.take().unwrap().normalized().output_tokens,
            Some(7)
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

        let mut tx = Vec::new();
        let mut accumulator = OpenAiStreamAccumulator::default();
        assert!(accumulator.apply_event("not json", &mut tx).is_err());
        assert!(
            accumulator
                .apply_event(r#"{"error":{"message":"failed in band"}}"#, &mut tx)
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
        let mut tx = Vec::new();
        let mut accumulator = OpenAiStreamAccumulator::default();
        let zen_like = r#"{"id":"chatcmpl-zen-1-abcdef1234567890","object":"chat.completion.chunk","created":1750000000,"model":"big-pickle","system_fingerprint":"fp_zen_big_pickle_1234567890","choices":[{"index":0,"delta":{"role":"assistant","content":"answer-part","reasoning_content":"reason-part","tool_calls":null},"finish_reason":null}]}"#;
        assert!(zen_like.len() > 265, "repro chunk should cover col 265");
        assert!(!accumulator.apply_event(zen_like, &mut tx).unwrap());
        assert_eq!(accumulator.content, "answer-part");
        assert_eq!(accumulator.reasoning, "reason-part");
        assert!(accumulator.tool_calls.is_empty());
        let mut saw_content = false;
        let mut saw_reasoning = false;
        for delta in tx.drain(..) {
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
        let err = accumulator.apply_event("not json", &mut tx).unwrap_err();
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

    /// A gateway that buffers its stream and flushes more events in one read
    /// than the delta channel holds (seen live on Kilo, I-028) must not fail
    /// the call while its consumer drains.
    #[tokio::test]
    async fn a_burst_larger_than_the_delta_channel_streams_every_delta() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let burst = koteli_core::chat::CHAT_STREAM_CHANNEL_CAPACITY * 3;
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            read_request(&mut stream).await;
            let mut body: String = (0..burst)
                .map(|index| {
                    let event =
                        serde_json::json!({"choices":[{"delta":{"content":format!("{index} ")}}]});
                    format!("data: {event}\n\n")
                })
                .collect();
            body.push_str("data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n");
            body.push_str("data: [DONE]\n\n");
            write_response(&mut stream, 200, &body).await;
        });
        let backend = OpenAiCompatibleBackend::new(OpenAiCompatConfig {
            base_url: format!("http://{address}"),
            api_key: String::new(),
            model: "bursty-model".into(),
            provider_name: "test".into(),
            temperature: None,
        })
        .unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::channel::<ChatStreamDelta>(
            koteli_core::chat::CHAT_STREAM_CHANNEL_CAPACITY,
        );
        let consumer = async move {
            let mut streamed = String::new();
            while let Some(delta) = rx.recv().await {
                streamed.push_str(&delta.content);
            }
            streamed
        };

        let (response, streamed) = tokio::join!(
            backend.think_stream(
                Conversation::new(None, vec![crate::model::Message::user("count")], 0),
                tx,
            ),
            consumer
        );

        let response = response.expect("a burst must not fail the call");
        let expected: String = (0..burst).map(|index| format!("{index} ")).collect();
        assert_eq!(response.content, expected);
        assert_eq!(streamed, expected, "every delta reaches the consumer");
        server.await.unwrap();
    }

    fn limit_backend(address: std::net::SocketAddr) -> OpenAiCompatibleBackend {
        OpenAiCompatibleBackend::new(OpenAiCompatConfig {
            base_url: format!("http://{address}"),
            api_key: String::new(),
            model: "test-model".into(),
            provider_name: "test".into(),
            temperature: None,
        })
        .unwrap()
    }

    /// I-103 S8: a request the conversation sets no limit for asks for at
    /// most 8,192 tokens, as pi's do, in the field OpenAI's own API wants
    /// there; a limit the conversation sets is sent as before.
    #[test]
    fn a_request_with_no_limit_of_its_own_asks_for_at_most_8192_tokens() {
        let backend = limit_backend("127.0.0.1:1".parse().unwrap());
        let open = Conversation::new(None, vec![crate::model::Message::user("hi")], 0);
        let body = serde_json::to_value(backend.chat_request(&open, true)).unwrap();
        assert_eq!(body["max_tokens"], 8192, "{body}");
        assert!(body.get("max_completion_tokens").is_none(), "{body}");
        assert!(body.get("default_limit").is_none(), "{body}");

        let openai = OpenAiCompatibleBackend::new(OpenAiCompatConfig {
            base_url: "http://127.0.0.1:1".into(),
            api_key: String::new(),
            model: "gpt".into(),
            provider_name: "openai".into(),
            temperature: None,
        })
        .unwrap();
        let body = serde_json::to_value(openai.chat_request(&open, true)).unwrap();
        assert_eq!(body["max_completion_tokens"], 8192, "{body}");
        assert!(body.get("max_tokens").is_none(), "{body}");

        let set = Conversation::new(None, vec![crate::model::Message::user("hi")], 500);
        let body = serde_json::to_value(backend.chat_request(&set, true)).unwrap();
        assert_eq!(body["max_tokens"], 500, "{body}");
        assert!(body.get("max_completion_tokens").is_none(), "{body}");
    }

    /// I-103 S8: an answer cut at the default limit is asked for again
    /// without it, the reader told to drop the cut part, and both attempts'
    /// tokens counted.
    #[tokio::test]
    async fn a_stream_cut_at_the_default_limit_is_asked_again_without_it() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let mut bodies = Vec::new();
            for attempt in 0..2 {
                let (mut stream, _) = listener.accept().await.unwrap();
                bodies.push(read_request(&mut stream).await);
                let body = if attempt == 0 {
                    concat!(
                        "data: {\"choices\":[{\"delta\":{\"content\":\"cut\"},\"finish_reason\":\"length\"}]}\n\n",
                        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":8192}}\n\n",
                        "data: [DONE]\n\n"
                    )
                } else {
                    concat!(
                        "data: {\"choices\":[{\"delta\":{\"content\":\"whole\"},\"finish_reason\":\"stop\"}]}\n\n",
                        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":5}}\n\n",
                        "data: [DONE]\n\n"
                    )
                };
                write_response(&mut stream, 200, body).await;
            }
            bodies
        });
        let (tx, mut rx) =
            tokio::sync::mpsc::channel(koteli_core::chat::CHAT_STREAM_CHANNEL_CAPACITY);

        let response = limit_backend(address)
            .think_stream(
                Conversation::new(None, vec![crate::model::Message::user("hello")], 0),
                tx,
            )
            .await
            .unwrap();

        assert_eq!(response.content, "whole");
        assert_eq!(response.usage.input_tokens, Some(20));
        assert_eq!(response.usage.output_tokens, Some(8197));
        assert_eq!(rx.recv().await, Some(ChatStreamDelta::content("cut")));
        let retry = rx.recv().await.unwrap().retry.unwrap();
        assert!(retry.reset_partial, "the reader drops the cut answer");
        assert_eq!(rx.recv().await, Some(ChatStreamDelta::content("whole")));
        let bodies = server.await.unwrap();
        assert_eq!(bodies[0]["max_tokens"], 8192);
        assert!(bodies[1].get("max_tokens").is_none(), "{}", bodies[1]);
    }

    /// A limit the conversation set is the caller's: an answer cut there
    /// fails as before, and is not asked for again.
    #[tokio::test]
    async fn a_stream_cut_at_the_conversations_own_limit_fails() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let attempts = Arc::new(AtomicUsize::new(0));
        let server_attempts = attempts.clone();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            server_attempts.fetch_add(1, Ordering::SeqCst);
            read_request(&mut stream).await;
            let body = concat!(
                "data: {\"choices\":[{\"delta\":{\"content\":\"cut\"},\"finish_reason\":\"length\"}]}\n\n",
                "data: [DONE]\n\n"
            );
            write_response(&mut stream, 200, body).await;
        });
        let (tx, _rx) = tokio::sync::mpsc::channel(koteli_core::chat::CHAT_STREAM_CHANNEL_CAPACITY);

        let Err(error) = limit_backend(address)
            .think_stream(
                Conversation::new(None, vec![crate::model::Message::user("hello")], 100),
                tx,
            )
            .await
        else {
            panic!("an answer cut at the conversation's limit must fail");
        };

        assert!(error.to_string().contains("truncated"), "{error}");
        server.await.unwrap();
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
    }

    /// The same for an answer that is not streamed.
    #[tokio::test]
    async fn an_answer_cut_at_the_default_limit_is_asked_again_without_it() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let mut bodies = Vec::new();
            for attempt in 0..2 {
                let (mut stream, _) = listener.accept().await.unwrap();
                bodies.push(read_request(&mut stream).await);
                let (content, finish) = if attempt == 0 {
                    ("cut", "length")
                } else {
                    ("whole", "stop")
                };
                let body = serde_json::json!({
                    "choices": [{"message": {"role": "assistant", "content": content}, "finish_reason": finish}],
                    "usage": {"prompt_tokens": 10, "completion_tokens": 7}
                })
                .to_string();
                write_response(&mut stream, 200, &body).await;
            }
            bodies
        });

        let response = limit_backend(address)
            .think(Conversation::new(
                None,
                vec![crate::model::Message::user("hello")],
                0,
            ))
            .await
            .unwrap();

        assert_eq!(response.content, "whole");
        assert_eq!(response.usage.output_tokens, Some(14));
        let bodies = server.await.unwrap();
        assert_eq!(bodies[0]["max_tokens"], 8192);
        assert!(bodies[1].get("max_tokens").is_none(), "{}", bodies[1]);
    }

    /// Whether a request carries an output limit, whichever field names it.
    fn limited(body: &serde_json::Value) -> bool {
        body.get("max_tokens").is_some() || body.get("max_completion_tokens").is_some()
    }

    /// What `backend` answers a conversation with `own_limit` (0: none),
    /// streamed or not, from a server that answers each request with what
    /// `answer` makes of its body; the text the reader was sent; and the
    /// bodies the server got.
    async fn ask_server(
        answer: fn(&serde_json::Value) -> (u16, String),
        own_limit: u64,
        streamed: bool,
    ) -> (
        Result<Response, LLMError>,
        Vec<String>,
        Vec<serde_json::Value>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let bodies = Arc::new(std::sync::Mutex::new(Vec::new()));
        let got = bodies.clone();
        let server = tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let body = read_request(&mut stream).await;
                let (status, text) = answer(&body);
                got.lock().unwrap().push(body);
                write_response(&mut stream, status, &text).await;
            }
        });
        let asked = Conversation::new(None, vec![crate::model::Message::user("hi")], own_limit);
        let (tx, mut rx) =
            tokio::sync::mpsc::channel(koteli_core::chat::CHAT_STREAM_CHANNEL_CAPACITY);
        let result = if streamed {
            limit_backend(address).think_stream(asked, tx).await
        } else {
            drop(tx);
            limit_backend(address).think(asked).await
        };
        server.abort();
        let mut read = Vec::new();
        while let Some(delta) = rx.recv().await {
            assert!(delta.retry.is_none(), "nothing was shown to take back");
            read.push(delta.content);
        }
        let bodies = bodies.lock().unwrap().clone();
        (result, read, bodies)
    }

    /// "whole", as a server answers `body`: a stream when it asks for one.
    fn whole(body: &serde_json::Value) -> (u16, String) {
        let text = if body["stream"] == true {
            concat!(
                "data: {\"choices\":[{\"delta\":{\"content\":\"whole\"},\"finish_reason\":\"stop\"}]}\n\n",
                "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":5}}\n\n",
                "data: [DONE]\n\n"
            )
        } else {
            r#"{"choices":[{"message":{"role":"assistant","content":"whole"},"finish_reason":"stop"}],"usage":{"prompt_tokens":10,"completion_tokens":5}}"#
        };
        (200, text.into())
    }

    /// I-103 S13: a server may refuse a request for koteli's own limit
    /// alone. One counts it against the context window, as vLLM and
    /// OpenRouter do, so a long prompt that fits is refused; one caps the
    /// model's output lower. The request is asked again without it.
    #[tokio::test]
    async fn a_request_refused_with_the_default_limit_is_asked_again_without_it() {
        let over_the_window: fn(&serde_json::Value) -> (u16, String) = |body| {
            match limited(body) {
            true => (400, r#"{"object":"error","message":"This model's maximum context length is 32768 tokens. However, you requested 33192 tokens (25000 in the messages, 8192 in the completion).","type":"BadRequestError","code":400}"#.into()),
            false => whole(body),
        }
        };
        let over_the_window_by_code: fn(&serde_json::Value) -> (u16, String) =
            |body| match limited(body) {
                true => (
                    400,
                    r#"{"error":{"message":"too long","code":"context_length_exceeded"}}"#.into(),
                ),
                false => whole(body),
            };
        for server in [over_the_window, over_the_window_by_code] {
            for streamed in [true, false] {
                let (answer, read, bodies) = ask_server(server, 0, streamed).await;
                let answer = answer.unwrap_or_else(|error| panic!("streamed {streamed}: {error}"));
                assert_eq!(answer.content, "whole", "streamed {streamed}");
                assert_eq!(answer.usage.output_tokens, Some(5), "streamed {streamed}");
                assert_eq!(read, vec!["whole".to_owned(); usize::from(streamed)]);
                let limits: Vec<bool> = bodies.iter().map(limited).collect();
                assert_eq!(limits, [true, false], "streamed {streamed}");
            }
        }
    }

    /// T-506: LM Studio answers 200 and says in the body that the request is
    /// too long.
    #[tokio::test]
    async fn a_refusal_in_a_successful_answer_is_the_calls_error() {
        let full: fn(&serde_json::Value) -> (u16, String) = |body| {
            let refusal = r#"{"error":{"message":"request (90 tokens) exceeds the available context size (60 tokens), try increasing it"}}"#;
            match body["stream"] == true {
                true => (200, format!("event: error\ndata: {refusal}\n\n")),
                false => (200, refusal.into()),
            }
        };
        for streamed in [true, false] {
            let (answer, _, _) = ask_server(full, 100, streamed).await;
            let refused = answer.err();
            assert!(
                matches!(refused, Some(LLMError::ContextOverflow { .. })),
                "streamed {streamed}: {refused:?}"
            );
        }
    }

    /// What the server refuses for another reason fails as before: a request
    /// it refuses without the default limit too, with what it says of that
    /// one; one that carries the conversation's own limit; and one it turns
    /// away whatever it asks.
    #[tokio::test]
    async fn a_refusal_the_default_limit_does_not_explain_fails() {
        let refuses_any: fn(&serde_json::Value) -> (u16, String) = |body| {
            let which = if limited(body) { "with" } else { "without" };
            let error = serde_json::json!({"error": {"message": format!("refused {which} it")}});
            (400, error.to_string())
        };
        let locked: fn(&serde_json::Value) -> (u16, String) =
            |_| (401, r#"{"error":{"message":"no key"}}"#.into());
        for (server, own_limit, limits, why) in [
            (refuses_any, 0, vec![true, false], "refused without it"),
            (refuses_any, 100, vec![true], "refused with it"),
            (locked, 0, vec![true], "no key"),
        ] {
            for streamed in [true, false] {
                let (answer, _, bodies) = ask_server(server, own_limit, streamed).await;
                let Err(error) = answer else {
                    panic!("{why}, streamed {streamed}: answered");
                };
                assert!(error.to_string().contains(why), "{why}: {error}");
                let got: Vec<bool> = bodies.iter().map(limited).collect();
                assert_eq!(got, limits, "{why}, streamed {streamed}");
            }
        }
    }

    /// T-522, live: a local server that read a long conversation for more than
    /// two minutes was given up on and asked anew, up to six times.
    #[tokio::test]
    async fn a_silent_server_on_the_own_network_is_waited_for_once() {
        for (first_answer, asked) in [(FirstAnswer::OWN_NETWORK, 1), (FirstAnswer::PROVIDER, 2)] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base_url = format!("http://{}/v1", listener.local_addr().unwrap());
            let requests = Arc::new(AtomicUsize::new(0));
            let count = requests.clone();
            let server = tokio::spawn(async move {
                let mut open = Vec::new();
                while let Ok((socket, _)) = listener.accept().await {
                    count.fetch_add(1, Ordering::SeqCst);
                    open.push(socket);
                }
            });
            let mut backend = OpenAiCompatibleBackend::new(OpenAiCompatConfig {
                base_url,
                api_key: String::new(),
                model: "m".into(),
                provider_name: "vllm".into(),
                temperature: None,
            })
            .unwrap()
            .with_retries(RetryPolicy {
                max_attempts: 2,
                ..RetryPolicy::default()
            });
            assert_eq!(backend.first_answer, FirstAnswer::OWN_NETWORK);
            backend.first_answer = FirstAnswer {
                limit: std::time::Duration::from_millis(100),
                ..first_answer
            };
            let (tx, _rx) = tokio::sync::mpsc::channel(64);

            let error = backend
                .think_stream(
                    Conversation::new(None, vec![crate::model::Message::user("hi")], 0),
                    tx,
                )
                .await
                .err()
                .expect("nothing was answered");

            assert_eq!(error.provider_kind(), ProviderErrorKind::Timeout);
            assert_eq!(requests.load(Ordering::SeqCst), asked, "{first_answer:?}");
            server.abort();
        }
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

    /// I-100 S1: a turn's last allowed call keeps its tools declared and
    /// asks for no tool call.
    #[test]
    fn a_text_only_request_declares_its_tools_and_asks_for_no_call() {
        let backend = zen_backend(&"127.0.0.1:1".parse().unwrap(), "openai");
        let mut conversation = Conversation::new(None, vec![crate::model::Message::user("hi")], 0);
        conversation.tools = vec![koteli_core::model::ToolDef {
            name: "read_file".into(),
            description: "reads".into(),
            input_schema: serde_json::json!({"type": "object"}),
            is_destructive: false,
        }];
        let auto = serde_json::to_value(backend.chat_request(&conversation, false)).unwrap();
        conversation.text_only = true;

        let text_only = serde_json::to_value(backend.chat_request(&conversation, false)).unwrap();

        assert!(auto.get("tool_choice").is_none(), "{auto}");
        assert_eq!(text_only["tool_choice"], "none", "{text_only}");
        assert_eq!(text_only["tools"], auto["tools"], "the tools stay declared");
    }

    /// I-103 S18: a model is shown a tool's arguments in the order its
    /// definition gives them, and its own call as it wrote it. Sorted by
    /// name, `path` came last in both, and a model that writes it first
    /// ended its call there, without the `offset` it had just settled on.
    #[test]
    fn a_request_keeps_the_order_of_a_tools_arguments() {
        let backend = zen_backend(&"127.0.0.1:1".parse().unwrap(), "openai");
        let written = r#"{"path":"a.rs","offset":401,"limit":80}"#;
        let call = parse_tool_call("call_1".into(), "read_file".into(), written).unwrap();
        let mut conversation = Conversation::new(
            None,
            vec![
                crate::model::Message::user("hi"),
                crate::model::Message::assistant_with_tool_calls("", vec![call]),
                crate::model::Message::tool("call_1", "the lines"),
            ],
            0,
        );
        conversation.tools = vec![koteli_core::model::ToolDef {
            name: "read_file".into(),
            description: "reads".into(),
            input_schema: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string"},
                    "offset": {"type": "integer"},
                    "limit": {"type": "integer"},
                },
                "required": ["path"],
            }),
            is_destructive: false,
        }];

        let sent = serde_json::to_string(&backend.chat_request(&conversation, false)).unwrap();

        let sent_back = serde_json::to_string(written).unwrap();
        assert!(
            sent.contains(&format!("\"arguments\":{sent_back}")),
            "{sent}"
        );
        assert!(
            sent.contains(
                r#""properties":{"path":{"type":"string"},"offset":{"type":"integer"},"limit":{"type":"integer"}}"#
            ),
            "{sent}"
        );
    }

    #[test]
    fn requests_carry_tool_call_ids_only_on_tool_messages() {
        let backend = zen_backend(&"127.0.0.1:1".parse().unwrap(), "openai");
        let mut user = crate::model::Message::user("hi");
        user.tool_call_id = Some("stray".into());
        let conversation = Conversation::new(
            None,
            vec![user, crate::model::Message::tool("call_1", "result")],
            0,
        );

        let body = serde_json::to_value(backend.chat_request(&conversation, false)).unwrap();

        assert!(body["messages"][0].get("tool_call_id").is_none(), "{body}");
        assert_eq!(body["messages"][1]["tool_call_id"], "call_1");
        assert!(body.get("stream").is_none(), "{body}");
    }

    #[test]
    fn user_images_become_data_url_parts_and_text_stays_a_string() {
        let backend = zen_backend(&"127.0.0.1:1".parse().unwrap(), "openai");
        let image = crate::model::ImageInput {
            media_type: "image/png".into(),
            data: "AAAA".into(),
        };
        let conversation = Conversation::new(
            Some("system".into()),
            vec![
                crate::model::Message::user("what is this?").with_images(vec![image]),
                crate::model::Message::user("plain"),
            ],
            0,
        );

        let body = serde_json::to_value(backend.chat_request(&conversation, false)).unwrap();

        assert_eq!(body["messages"][0]["content"], "system");
        let parts = &body["messages"][1]["content"];
        assert_eq!(
            parts[0],
            serde_json::json!({"type": "text", "text": "what is this?"})
        );
        assert_eq!(parts[1]["type"], "image_url");
        assert_eq!(parts[1]["image_url"]["url"], "data:image/png;base64,AAAA");
        assert_eq!(body["messages"][2]["content"], "plain");
    }

    /// An assistant turn that answered with reasoning only, as one a worker
    /// is then pushed back on.
    fn reasoning_only_answer(provider: &str, text: &str) -> crate::model::Message {
        let mut answer = crate::model::Message::assistant(text);
        answer.reasoning = "I would change the file.".into();
        answer.provider_state = Some(koteli_core::model::ProviderState {
            provider: provider.into(),
            data: serde_json::json!({ "reasoning_details": [
                { "type": "reasoning.text", "text": "I would change the file." }
            ] }),
        });
        answer
    }

    /// Cohere behind Kilo refused such a turn replayed with empty content:
    /// with its reasoning, "content items of type 'thinking' must be
    /// followed by content items of type 'text' for messages with empty
    /// 'tool_calls'"; without, "must have non-empty content or tool calls".
    #[test]
    fn an_assistant_turn_with_no_text_and_no_tool_calls_is_left_out() {
        let backend = zen_backend(&"127.0.0.1:1".parse().unwrap(), "kilo");
        let conversation = Conversation::new(
            None,
            vec![
                crate::model::Message::user("change it"),
                reasoning_only_answer("kilo", ""),
                crate::model::Message::user("you wrote no file; write it now"),
            ],
            0,
        );

        let body = serde_json::to_value(backend.chat_request(&conversation, false)).unwrap();

        let roles: Vec<&str> = body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|message| message["role"].as_str().unwrap())
            .collect();
        assert_eq!(roles, ["user", "user"], "{body}");
    }

    #[test]
    fn an_assistant_turn_with_text_keeps_its_reasoning_details() {
        let backend = zen_backend(&"127.0.0.1:1".parse().unwrap(), "kilo");
        let conversation = Conversation::new(
            None,
            vec![
                crate::model::Message::user("change it"),
                reasoning_only_answer("kilo", "I would change the file."),
                crate::model::Message::user("you wrote no file; write it now"),
            ],
            0,
        );

        let body = serde_json::to_value(backend.chat_request(&conversation, false)).unwrap();

        let answer = &body["messages"][1];
        assert_eq!(answer["role"], "assistant", "{body}");
        assert_eq!(answer["content"], "I would change the file.");
        assert_eq!(answer["reasoning_details"][0]["type"], "reasoning.text");
    }

    /// Cohere behind Kilo refused each of these as sent: an empty user or
    /// system text ("'text' field must not be empty"), and an empty tool
    /// result ("all elements in tool_results must have the 'outputs'
    /// property specified").
    #[test]
    fn empty_texts_are_left_out_and_an_empty_tool_result_says_so() {
        let backend = zen_backend(&"127.0.0.1:1".parse().unwrap(), "kilo");
        let image = crate::model::ImageInput {
            media_type: "image/png".into(),
            data: "AAAA".into(),
        };
        let mut call = crate::model::Message::assistant("");
        call.tool_calls = vec![ToolCall {
            id: "call_1".into(),
            name: "read_file".into(),
            args: serde_json::json!({"path": "empty.txt"}),
        }];
        let conversation = Conversation::new(
            Some(String::new()),
            vec![
                crate::model::Message::user("read it"),
                call,
                crate::model::Message::tool("call_1", ""),
                crate::model::Message::user(""),
                crate::model::Message::user("").with_images(vec![image]),
            ],
            0,
        );

        let body = serde_json::to_value(backend.chat_request(&conversation, false)).unwrap();

        let messages = body["messages"].as_array().unwrap();
        let roles: Vec<&str> = messages
            .iter()
            .map(|message| message["role"].as_str().unwrap())
            .collect();
        assert_eq!(roles, ["user", "assistant", "tool", "user"], "{body}");
        assert_eq!(messages[2]["content"], "(no output)");
        assert_eq!(
            messages[3]["content"],
            serde_json::json!([{"type": "image_url", "image_url": {"url": "data:image/png;base64,AAAA"}}])
        );
    }

    #[test]
    fn non_empty_texts_and_tool_results_are_sent_as_they_are() {
        let backend = zen_backend(&"127.0.0.1:1".parse().unwrap(), "kilo");
        let conversation = Conversation::new(
            Some("system".into()),
            vec![
                crate::model::Message::user("hi"),
                crate::model::Message::tool("call_1", "result"),
            ],
            0,
        );

        let body = serde_json::to_value(backend.chat_request(&conversation, false)).unwrap();

        assert_eq!(body["messages"][0]["content"], "system");
        assert_eq!(body["messages"][1]["content"], "hi");
        assert_eq!(body["messages"][2]["content"], "result");
    }

    #[test]
    fn blank_tool_arguments_are_an_empty_object() {
        for blank in ["", "  "] {
            let call = parse_tool_call("call_1".into(), "list".into(), blank).unwrap();
            assert_eq!(call.args, serde_json::json!({}), "{blank:?}");
        }
        assert!(parse_tool_call("call_1".into(), "list".into(), "{").is_err());
    }

    #[test]
    fn streaming_requests_ask_for_a_stream() {
        let backend = zen_backend(&"127.0.0.1:1".parse().unwrap(), "openai");
        let conversation = Conversation::new(None, vec![crate::model::Message::user("hi")], 0);

        let body = serde_json::to_value(backend.chat_request(&conversation, true)).unwrap();

        assert_eq!(body["stream"], true);
        assert_eq!(body["stream_options"]["include_usage"], true);
        assert!(body.get("max_tokens").is_none(), "{body}");

        let once = serde_json::to_value(backend.chat_request(&conversation, false)).unwrap();
        assert!(once.get("stream_options").is_none(), "{once}");
    }

    #[test]
    fn a_reasoning_level_is_sent_as_reasoning_effort() {
        use koteli_shared::reasoning::ReasoningEffort;

        let backend = zen_backend(&"127.0.0.1:1".parse().unwrap(), "openai");
        let body = |effort| {
            let mut conversation =
                Conversation::new(None, vec![crate::model::Message::user("hi")], 0);
            conversation.reasoning_effort = effort;
            serde_json::to_value(backend.chat_request(&conversation, true)).unwrap()
        };

        for (level, name) in [
            (ReasoningEffort::Low, "low"),
            (ReasoningEffort::Medium, "medium"),
            (ReasoningEffort::High, "high"),
        ] {
            assert_eq!(body(Some(level))["reasoning_effort"], name);
        }
        for effort in [None, Some(ReasoningEffort::Off)] {
            let sent = body(effort);
            assert!(sent.get("reasoning_effort").is_none(), "{effort:?}: {sent}");
        }
    }

    /// T-500, live: with thinking "off" a local model went on thinking, up to
    /// minutes a turn, for the server was never told.
    #[test]
    fn thinking_off_is_asked_of_the_providers_that_take_it() {
        use koteli_shared::reasoning::ReasoningEffort;

        let sent = |provider, effort| {
            let mut conversation =
                Conversation::new(None, vec![crate::model::Message::user("hi")], 0);
            conversation.reasoning_effort = effort;
            let backend = zen_backend(&"127.0.0.1:1".parse().unwrap(), provider);
            let body = serde_json::to_value(backend.chat_request(&conversation, true)).unwrap();
            body.get("reasoning_effort").cloned()
        };

        for provider in ["lm-studio", "ollama"] {
            assert_eq!(
                sent(provider, Some(ReasoningEffort::Off)),
                Some("none".into()),
                "{provider}"
            );
            assert_eq!(
                sent(provider, None),
                None,
                "{provider}: the model's default"
            );
            assert_eq!(
                sent(provider, Some(ReasoningEffort::Low)),
                Some("low".into())
            );
        }
        for provider in ["openai", "openrouter", "kilo", "my-gateway"] {
            assert_eq!(
                sent(provider, Some(ReasoningEffort::Off)),
                None,
                "{provider}"
            );
        }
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
