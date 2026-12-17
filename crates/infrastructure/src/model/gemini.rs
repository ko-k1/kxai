//! Gemini sampling adapter and private wire representation.

use async_trait::async_trait;
use koteli_core::model::{ChatStreamDelta, ProviderState};
use koteli_core::tool::ToolCall;
use koteli_shared::context::LlmUsage;
use koteli_shared::error::LLMError;
use koteli_shared::reasoning::ReasoningEffort;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::SystemTime;
use tokio::sync::mpsc::Sender;

use super::http::{
    ClassifiedProviderError, RESPONSE_HEADER_TIMEOUT, RetryPolicy, STREAM_IDLE_TIMEOUT,
    classify_llm_error, classify_stream_error, parse_retry_after, provider_client,
    read_response_body_with_idle_timeout, request_id, run_with_retries, send_once,
};
use super::secret::SecretString;
use super::stream::{
    SseAccumulator, StreamApplyError, StreamAttempt, StreamStep, drive_sse_stream,
    estimated_output_usage, provider_response_error,
};
use super::usage::ExactUsage;
use super::{Conversation, MessageRole, Response, SamplingBackend, stream_parse_snippet};

pub(crate) struct GeminiConfig {
    pub(crate) base_url: String,
    pub(crate) api_key: String,
    pub(crate) model: String,
    pub(crate) max_tokens: u64,
    pub(crate) temperature: Option<f64>,
}

pub(crate) struct GeminiBackend {
    client: Client,
    base_url: String,
    api_key: SecretString,
    model: String,
    max_tokens: u64,
    temperature: Option<f64>,
    retries: RetryPolicy,
}

impl GeminiBackend {
    pub(crate) fn new(config: GeminiConfig) -> Result<Self, anyhow::Error> {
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

    fn request(&self, conversation: Conversation) -> Result<GeminiRequest, LLMError> {
        let system_instruction = conversation
            .system_prompt
            .map(|text| GeminiSystemInstruction {
                parts: vec![serde_json::json!({ "text": text })],
            });
        let mut contents = Vec::new();
        let mut call_names = HashMap::new();
        for message in conversation.messages {
            let (role, parts) = match message.role {
                MessageRole::User => {
                    let mut parts = Vec::new();
                    if !message.content.is_empty() {
                        parts.push(serde_json::json!({ "text": message.content }));
                    }
                    parts.extend(message.images.iter().map(|image| {
                        serde_json::json!({
                            "inlineData": { "mimeType": image.media_type, "data": image.data },
                        })
                    }));
                    ("user", parts)
                }
                MessageRole::Assistant => {
                    for call in &message.tool_calls {
                        call_names.insert(call.id.clone(), call.name.clone());
                    }
                    let replay = message
                        .provider_state
                        .as_ref()
                        .filter(|state| state.provider == "gemini")
                        .and_then(|state| state.data.get("parts"))
                        .and_then(serde_json::Value::as_array)
                        .cloned();
                    if let Some(parts) = replay {
                        ("model", parts)
                    } else {
                        let mut parts = Vec::new();
                        if !message.content.is_empty() {
                            parts.push(serde_json::json!({ "text": message.content }));
                        }
                        for (index, call) in message.tool_calls.into_iter().enumerate() {
                            let mut part = serde_json::json!({
                                "functionCall": {
                                    "id": call.id,
                                    "name": call.name,
                                    "args": call.args,
                                }
                            });
                            if index == 0
                                && let Some(signature) = &message.reasoning_signature
                            {
                                part["thoughtSignature"] = serde_json::json!(signature);
                            }
                            parts.push(part);
                        }
                        ("model", parts)
                    }
                }
                MessageRole::Tool => {
                    let id = message
                        .tool_call_id
                        .as_deref()
                        .filter(|id| !id.is_empty())
                        .ok_or_else(|| LLMError::InvalidResponse {
                            reason: "Gemini tool result is missing a function-call id".into(),
                        })?;
                    let name = call_names
                        .get(id)
                        .ok_or_else(|| LLMError::InvalidResponse {
                            reason: format!("Gemini tool result references unknown call id '{id}'"),
                        })?;
                    (
                        "user",
                        vec![serde_json::json!({
                            "functionResponse": {
                                "id": id,
                                "name": name,
                                "response": { "content": message.content },
                            }
                        })],
                    )
                }
            };
            // WHY: Gemini refuses a content with no parts; an empty user
            // message or a model turn with nothing to replay has none.
            if parts.is_empty() {
                continue;
            }
            contents.push(GeminiContent {
                role: Some(role.into()),
                parts,
            });
        }
        let tools = (!conversation.tools.is_empty()).then(|| {
            vec![GeminiToolDecl {
                function_declarations: conversation
                    .tools
                    .into_iter()
                    .map(|tool| GeminiFunctionDecl {
                        name: tool.name,
                        description: tool.description,
                        parameters: tool.input_schema,
                    })
                    .collect(),
            }]
        });
        let max_output_tokens = if conversation.max_tokens > 0 {
            conversation.max_tokens
        } else {
            self.max_tokens
        };
        let thinking_config = super::requested_effort(conversation.reasoning_effort)
            .map(|level| thinking_config(&self.model, level));
        // WHY with the tools still declared: see `Conversation::text_only`.
        let tool_config = (conversation.text_only && tools.is_some()).then_some(GeminiToolConfig {
            function_calling_config: GeminiFunctionCallingConfig { mode: "NONE" },
        });
        Ok(GeminiRequest {
            contents,
            system_instruction,
            generation_config: GeminiGenerationConfig {
                max_output_tokens,
                temperature: self.temperature,
                thinking_config,
            },
            tools,
            tool_config,
        })
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GeminiRequest {
    contents: Vec<GeminiContent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    system_instruction: Option<GeminiSystemInstruction>,
    generation_config: GeminiGenerationConfig,
    #[serde(skip_serializing_if = "Option::is_none")]
    tools: Option<Vec<GeminiToolDecl>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_config: Option<GeminiToolConfig>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GeminiToolConfig {
    function_calling_config: GeminiFunctionCallingConfig,
}

#[derive(Serialize)]
struct GeminiFunctionCallingConfig {
    mode: &'static str,
}

#[derive(Serialize)]
struct GeminiContent {
    #[serde(skip_serializing_if = "Option::is_none")]
    role: Option<String>,
    parts: Vec<serde_json::Value>,
}

#[derive(Serialize)]
struct GeminiSystemInstruction {
    parts: Vec<serde_json::Value>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GeminiGenerationConfig {
    max_output_tokens: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    thinking_config: Option<GeminiThinkingConfig>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GeminiThinkingConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    thinking_level: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    thinking_budget: Option<u32>,
}

/// Gemini's thinking setting for `level` on `model`.
///
/// WHY two shapes: Gemini 2.5 models take only a token `thinkingBudget`,
/// while later models take `thinkingLevel` and accept a budget only for
/// compatibility, with worse results. The budgets lie inside every 2.5
/// model's documented range (Flash 0–24,576, Pro 128–32,768, Flash-Lite
/// 512–24,576).
fn thinking_config(model: &str, level: ReasoningEffort) -> GeminiThinkingConfig {
    let model = model.rsplit('/').next().unwrap_or(model);
    if model.starts_with("gemini-2.") {
        let budget = match level {
            ReasoningEffort::Off | ReasoningEffort::Low => 1_024,
            ReasoningEffort::Medium => 8_192,
            ReasoningEffort::High => 24_576,
        };
        GeminiThinkingConfig {
            thinking_level: None,
            thinking_budget: Some(budget),
        }
    } else {
        GeminiThinkingConfig {
            thinking_level: Some(level.as_str()),
            thinking_budget: None,
        }
    }
}

#[derive(Serialize)]
struct GeminiToolDecl {
    function_declarations: Vec<GeminiFunctionDecl>,
}

#[derive(Serialize)]
struct GeminiFunctionDecl {
    name: String,
    description: String,
    parameters: serde_json::Value,
}

#[derive(Deserialize)]
struct GeminiResponse {
    #[serde(default, deserialize_with = "super::deserialize_null_default")]
    candidates: Vec<GeminiCandidate>,
    #[serde(default, rename = "usageMetadata")]
    usage_metadata: Option<GeminiUsageMetadata>,
    #[serde(default, rename = "promptFeedback")]
    prompt_feedback: Option<serde_json::Value>,
    #[serde(default)]
    error: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct GeminiCandidate {
    #[serde(default, deserialize_with = "super::deserialize_null_default")]
    content: GeminiContentResponse,
    #[serde(default, rename = "finishReason")]
    finish_reason: Option<String>,
}

#[derive(Default, Deserialize)]
struct GeminiContentResponse {
    #[serde(default, deserialize_with = "super::deserialize_null_default")]
    parts: Vec<serde_json::Value>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GeminiUsageMetadata {
    #[serde(default)]
    prompt_token_count: Option<u64>,
    #[serde(default)]
    candidates_token_count: Option<u64>,
    #[serde(default)]
    thoughts_token_count: Option<u64>,
    #[serde(default)]
    cached_content_token_count: Option<u64>,
    #[serde(default)]
    total_token_count: Option<u64>,
}

impl GeminiUsageMetadata {
    fn normalized(self) -> LlmUsage {
        ExactUsage {
            input_tokens: self.prompt_token_count,
            output_tokens: self.candidates_token_count,
            cached_input_tokens: self.cached_content_token_count,
            cache_write_tokens: None,
            reasoning_tokens: self.thoughts_token_count,
            total_tokens: self.total_token_count,
        }
        .finish()
    }
}

#[derive(Default)]
struct GeminiParts {
    content: String,
    reasoning: String,
    reasoning_signature: Option<String>,
    tool_calls: Vec<ToolCall>,
    raw: Vec<serde_json::Value>,
}

impl GeminiParts {
    fn push(
        &mut self,
        part: serde_json::Value,
        mut deltas: Option<&mut Vec<ChatStreamDelta>>,
    ) -> Result<(), String> {
        if let Some(signature) = part["thoughtSignature"].as_str() {
            self.reasoning_signature = Some(signature.to_string());
        }
        if let Some(text) = part["text"].as_str().filter(|text| !text.is_empty()) {
            if part["thought"].as_bool().unwrap_or(false) {
                self.reasoning.push_str(text);
                if let Some(deltas) = deltas.as_mut() {
                    deltas.push(ChatStreamDelta::reasoning(text));
                }
            } else {
                self.content.push_str(text);
                if let Some(deltas) = deltas.as_mut() {
                    deltas.push(ChatStreamDelta::content(text));
                }
            }
        }
        if let Some(call) = part.get("functionCall") {
            let id = call["id"]
                .as_str()
                .filter(|id| !id.is_empty())
                .ok_or_else(|| "Gemini functionCall is missing an id".to_string())?;
            let name = call["name"]
                .as_str()
                .filter(|name| !name.is_empty())
                .ok_or_else(|| format!("Gemini functionCall '{id}' is missing a name"))?;
            let args = match call.get("args") {
                None | Some(serde_json::Value::Null) => serde_json::json!({}),
                Some(args) if args.is_object() => args.clone(),
                Some(_) => {
                    return Err(format!(
                        "Gemini functionCall '{id}' has non-object arguments"
                    ));
                }
            };
            self.tool_calls.push(ToolCall {
                id: id.to_string(),
                name: name.to_string(),
                args,
            });
        }
        self.raw.push(part);
        Ok(())
    }
}

fn validate_finish_reason(reason: Option<&str>) -> Result<(), String> {
    match reason {
        None | Some("FINISH_REASON_UNSPECIFIED") => {
            Err("Gemini response did not include a terminal finish reason".into())
        }
        Some("MAX_TOKENS") => Err("Gemini truncated the response at max tokens".into()),
        Some(
            "SAFETY" | "RECITATION" | "BLOCKLIST" | "PROHIBITED_CONTENT" | "SPII" | "IMAGE_SAFETY",
        ) => Err("Gemini blocked the response for safety".into()),
        Some("MALFORMED_FUNCTION_CALL") => Err("Gemini returned a malformed function call".into()),
        Some(_) => Ok(()),
    }
}

fn prompt_block(response: &GeminiResponse) -> Option<String> {
    response
        .prompt_feedback
        .as_ref()
        .and_then(|feedback| feedback["blockReason"].as_str())
        .map(|reason| format!("Gemini blocked the prompt: {reason}"))
}

/// Streaming state: the parts seen so far, the latest usage, and whether a
/// candidate has reported its finish reason.
#[derive(Default)]
struct GeminiStreamAccumulator {
    parts: GeminiParts,
    usage: Option<GeminiUsageMetadata>,
    terminal: bool,
}

impl SseAccumulator for GeminiStreamAccumulator {
    fn apply(
        &mut self,
        data: &str,
        deltas: &mut Vec<ChatStreamDelta>,
    ) -> Result<StreamStep, StreamApplyError> {
        let response = serde_json::from_str::<GeminiResponse>(data).map_err(|error| {
            tracing::debug!(
                provider_chunk = data.chars().take(2000).collect::<String>().as_str(),
                "Gemini stream chunk failed to parse"
            );
            StreamApplyError::Protocol(format!(
                "malformed JSON in Gemini stream: {error}; chunk: {}",
                stream_parse_snippet(data)
            ))
        })?;
        apply_stream_response(
            response,
            &mut self.parts,
            &mut self.usage,
            &mut self.terminal,
            deltas,
        )?;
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

fn apply_stream_response(
    response: GeminiResponse,
    parts: &mut GeminiParts,
    usage: &mut Option<GeminiUsageMetadata>,
    terminal: &mut bool,
    deltas: &mut Vec<ChatStreamDelta>,
) -> Result<(), StreamApplyError> {
    if let Some(error) = &response.error {
        return Err(StreamApplyError::Provider(error.clone()));
    }
    if let Some(reason) = prompt_block(&response) {
        return Err(reason.into());
    }
    if response.usage_metadata.is_some() {
        *usage = response.usage_metadata;
    }
    for candidate in response.candidates {
        if let Some(reason) = candidate.finish_reason.as_deref() {
            validate_finish_reason(Some(reason))?;
            *terminal = true;
        }
        for part in candidate.content.parts {
            parts.push(part, Some(&mut *deltas))?;
        }
    }
    Ok(())
}

#[async_trait]
impl SamplingBackend for GeminiBackend {
    async fn think(&self, conversation: Conversation) -> Result<Response, LLMError> {
        let url = format!(
            "{}/v1beta/models/{}:generateContent",
            self.base_url, self.model
        );

        let body = self.request(conversation)?;

        run_with_retries(
            "gemini",
            &self.model,
            self.retries,
            None,
            |attempt, _attempt_tx| {
                let body = &body;
                let url = &url;
                async move {
                    let resp = send_once(
                        "gemini",
                        &self.model,
                        RESPONSE_HEADER_TIMEOUT,
                        attempt,
                        self.client
                            .post(url)
                            .header("x-goog-api-key", self.api_key.expose())
                            .json(body),
                    )
                    .await?;
                    let response_request_id = request_id(resp.headers());
                    let response_retry_after = parse_retry_after(resp.headers(), SystemTime::now());
                    let response_body = read_response_body_with_idle_timeout(
                        resp,
                        "gemini",
                        &self.model,
                        STREAM_IDLE_TIMEOUT,
                    )
                    .await
                    .map_err(classify_llm_error)?;
                    let api_resp: GeminiResponse =
                        serde_json::from_slice(&response_body).map_err(|error| {
                            ClassifiedProviderError::terminal(provider_response_error(
                                "gemini",
                                &self.model,
                                response_request_id.clone(),
                                attempt,
                                format!("failed to parse Gemini response: {error}"),
                            ))
                        })?;
                    if let Some(error) = &api_resp.error {
                        return Err(classify_stream_error(
                            "gemini",
                            &self.model,
                            response_request_id,
                            attempt,
                            response_retry_after,
                            error,
                        ));
                    }
                    if let Some(reason) = prompt_block(&api_resp) {
                        return Err(ClassifiedProviderError::terminal(provider_response_error(
                            "gemini",
                            &self.model,
                            response_request_id,
                            attempt,
                            reason,
                        )));
                    }
                    let candidate = api_resp.candidates.into_iter().next().ok_or_else(|| {
                        ClassifiedProviderError::terminal(provider_response_error(
                            "gemini",
                            &self.model,
                            response_request_id.clone(),
                            attempt,
                            "no candidates returned from Gemini API",
                        ))
                    })?;
                    validate_finish_reason(candidate.finish_reason.as_deref()).map_err(
                        |reason| {
                            ClassifiedProviderError::terminal(provider_response_error(
                                "gemini",
                                &self.model,
                                response_request_id.clone(),
                                attempt,
                                reason,
                            ))
                        },
                    )?;
                    let mut parts = GeminiParts::default();
                    for part in candidate.content.parts {
                        parts.push(part, None).map_err(|reason| {
                            ClassifiedProviderError::terminal(provider_response_error(
                                "gemini",
                                &self.model,
                                None,
                                attempt,
                                reason,
                            ))
                        })?;
                    }
                    if parts.content.is_empty()
                        && parts.reasoning.is_empty()
                        && parts.tool_calls.is_empty()
                    {
                        return Err(ClassifiedProviderError::terminal(provider_response_error(
                            "gemini",
                            &self.model,
                            response_request_id,
                            attempt,
                            "Gemini returned a terminal response with no output",
                        )));
                    }
                    let usage = api_resp
                        .usage_metadata
                        .map(GeminiUsageMetadata::normalized)
                        .unwrap_or_else(|| {
                            estimated_output_usage(
                                &parts.content,
                                &parts.reasoning,
                                &parts.tool_calls,
                            )
                        });
                    let provider_state = Some(ProviderState {
                        provider: "gemini".into(),
                        data: serde_json::json!({ "parts": parts.raw }),
                    });
                    Ok(Response {
                        content: parts.content,
                        reasoning: parts.reasoning,
                        reasoning_signature: parts.reasoning_signature,
                        provider_state,
                        token_usage: usage.legacy_total(),
                        usage,
                        tool_calls: parts.tool_calls,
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
        let url = format!(
            "{}/v1beta/models/{}:streamGenerateContent?alt=sse",
            self.base_url, self.model
        );
        let body = self.request(conversation)?;
        run_with_retries(
            "gemini",
            &self.model,
            self.retries,
            Some(&stream_tx),
            |attempt, attempt_tx| {
                let body = &body;
                let url = &url;
                async move {
                    let resp = send_once(
                        "gemini",
                        &self.model,
                        RESPONSE_HEADER_TIMEOUT,
                        attempt,
                        self.client
                            .post(url)
                            .header("x-goog-api-key", self.api_key.expose())
                            .json(body),
                    )
                    .await?;
                    let stream =
                        StreamAttempt::new("gemini", "Gemini", &self.model, attempt, &resp);
                    let mut accumulator = GeminiStreamAccumulator::default();
                    drive_sse_stream(
                        resp,
                        &stream,
                        &mut accumulator,
                        &attempt_tx,
                        "Gemini stream ended before a terminal finishReason",
                    )
                    .await?;
                    let GeminiStreamAccumulator { parts, usage, .. } = accumulator;
                    stream.require_output(
                        &parts.content,
                        &parts.reasoning,
                        !parts.tool_calls.is_empty(),
                    )?;
                    let usage = usage
                        .map(GeminiUsageMetadata::normalized)
                        .unwrap_or_else(|| {
                            estimated_output_usage(
                                &parts.content,
                                &parts.reasoning,
                                &parts.tool_calls,
                            )
                        });
                    let provider_state = Some(ProviderState {
                        provider: "gemini".into(),
                        data: serde_json::json!({ "parts": parts.raw }),
                    });
                    Ok(Response {
                        content: parts.content,
                        reasoning: parts.reasoning,
                        reasoning_signature: parts.reasoning_signature,
                        provider_state,
                        token_usage: usage.legacy_total(),
                        usage,
                        tool_calls: parts.tool_calls,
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
    fn normalizes_gemini_usage_metadata() {
        let response: GeminiResponse = serde_json::from_value(serde_json::json!({
            "candidates": [{ "content": { "parts": [] } }],
            "usageMetadata": {
                "promptTokenCount": 20,
                "candidatesTokenCount": 6,
                "thoughtsTokenCount": 2,
                "cachedContentTokenCount": 10,
                "totalTokenCount": 28
            }
        }))
        .unwrap();
        let usage = response.usage_metadata.unwrap().normalized();
        assert_eq!(usage.status, LlmUsageStatus::Exact);
        assert_eq!(usage.input_tokens, Some(20));
        assert_eq!(usage.output_tokens, Some(6));
        assert_eq!(usage.reasoning_tokens, Some(2));
        assert_eq!(usage.cached_input_tokens, Some(10));
        assert_eq!(usage.total_tokens, Some(28));
    }

    #[test]
    fn request_uses_camel_case_without_guessed_thinking() {
        let backend = GeminiBackend::new(GeminiConfig {
            base_url: "http://localhost".into(),
            api_key: "test".into(),
            model: "gemini-2.5-flash".into(),
            max_tokens: 4000,
            temperature: Some(0.7),
        })
        .unwrap();
        let body = serde_json::to_value(
            backend
                .request(Conversation::new(
                    Some("system".into()),
                    vec![crate::model::Message::user("hello")],
                    0,
                ))
                .unwrap(),
        )
        .unwrap();

        assert!(body["generationConfig"].get("thinkingConfig").is_none());
        assert_eq!(body["generationConfig"]["temperature"], 0.7);
        assert_eq!(body["systemInstruction"]["parts"][0]["text"], "system");
        assert_eq!(body["contents"][0]["role"], "user");
        assert!(body.get("generation_config").is_none());
    }

    /// I-100 S1: a turn's last allowed call keeps its tools declared and
    /// asks for no function call.
    #[test]
    fn a_text_only_request_declares_its_tools_and_asks_for_no_call() {
        let backend = GeminiBackend::new(GeminiConfig {
            base_url: "http://localhost".into(),
            api_key: "test".into(),
            model: "gemini-3-pro-preview".into(),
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
            serde_json::to_value(backend.request(conversation).unwrap()).unwrap()
        };

        let (auto, text_only) = (body(false), body(true));

        assert!(auto.get("toolConfig").is_none(), "{auto}");
        assert_eq!(
            text_only["toolConfig"],
            serde_json::json!({"functionCallingConfig": {"mode": "NONE"}}),
            "{text_only}"
        );
        assert_eq!(text_only["tools"], auto["tools"], "the tools stay declared");
    }

    fn body_with_effort(model: &str, effort: Option<ReasoningEffort>) -> serde_json::Value {
        let backend = GeminiBackend::new(GeminiConfig {
            base_url: "http://localhost".into(),
            api_key: "test".into(),
            model: model.into(),
            max_tokens: 4000,
            temperature: Some(0.7),
        })
        .unwrap();
        let mut conversation =
            Conversation::new(None, vec![crate::model::Message::user("hello")], 0);
        conversation.reasoning_effort = effort;
        serde_json::to_value(backend.request(conversation).unwrap()).unwrap()
    }

    #[test]
    fn a_reasoning_level_becomes_the_models_thinking_setting() {
        for (level, name, budget) in [
            (ReasoningEffort::Low, "low", 1_024),
            (ReasoningEffort::Medium, "medium", 8_192),
            (ReasoningEffort::High, "high", 24_576),
        ] {
            let later = body_with_effort("gemini-3-pro-preview", Some(level));
            assert_eq!(
                later["generationConfig"]["thinkingConfig"],
                serde_json::json!({ "thinkingLevel": name }),
                "{name}"
            );
            let older = body_with_effort("models/gemini-2.5-flash", Some(level));
            assert_eq!(
                older["generationConfig"]["thinkingConfig"],
                serde_json::json!({ "thinkingBudget": budget }),
                "{name}"
            );
            assert_eq!(later["generationConfig"]["temperature"], 0.7);
        }
        for effort in [None, Some(ReasoningEffort::Off)] {
            let body = body_with_effort("gemini-3-pro-preview", effort);
            assert!(
                body["generationConfig"].get("thinkingConfig").is_none(),
                "{effort:?}: {body}"
            );
        }
    }

    /// Gemini refuses a content with no parts and an empty text part. A
    /// model turn with no replay state and nothing to say, such as one
    /// another provider answered with reasoning only, had no parts.
    #[test]
    fn empty_turns_and_empty_texts_are_left_out() {
        let backend = GeminiBackend::new(GeminiConfig {
            base_url: "http://localhost".into(),
            api_key: "test".into(),
            model: "gemini-2.5-flash".into(),
            max_tokens: 4000,
            temperature: None,
        })
        .unwrap();
        let image = crate::model::ImageInput {
            media_type: "image/png".into(),
            data: "AAAA".into(),
        };
        let mut reasoning_only = crate::model::Message::assistant("");
        reasoning_only.reasoning = "thinking".into();
        let body = serde_json::to_value(
            backend
                .request(Conversation::new(
                    None,
                    vec![
                        crate::model::Message::user("hi"),
                        reasoning_only,
                        crate::model::Message::user(""),
                        crate::model::Message::user("").with_images(vec![image]),
                    ],
                    0,
                ))
                .unwrap(),
        )
        .unwrap();

        let contents = body["contents"].as_array().unwrap();
        assert_eq!(contents.len(), 2, "{body}");
        assert_eq!(contents[0]["parts"], serde_json::json!([{"text": "hi"}]));
        assert_eq!(
            contents[1]["parts"],
            serde_json::json!([{"inlineData": {"mimeType": "image/png", "data": "AAAA"}}])
        );
    }

    #[test]
    fn user_images_follow_the_text_as_inline_data() {
        let backend = GeminiBackend::new(GeminiConfig {
            base_url: "http://localhost".into(),
            api_key: "test".into(),
            model: "gemini-2.5-flash".into(),
            max_tokens: 4000,
            temperature: None,
        })
        .unwrap();
        let image = crate::model::ImageInput {
            media_type: "image/png".into(),
            data: "AAAA".into(),
        };
        let body = serde_json::to_value(
            backend
                .request(Conversation::new(
                    None,
                    vec![crate::model::Message::user("what is this?").with_images(vec![image])],
                    0,
                ))
                .unwrap(),
        )
        .unwrap();

        let parts = &body["contents"][0]["parts"];
        assert_eq!(parts[0]["text"], "what is this?");
        assert_eq!(
            parts[1],
            serde_json::json!({"inlineData": {"mimeType": "image/png", "data": "AAAA"}})
        );
        assert_eq!(parts.as_array().unwrap().len(), 2);
    }

    #[test]
    fn preserves_part_order_signatures_and_function_call_ids() {
        let backend = GeminiBackend::new(GeminiConfig {
            base_url: "http://localhost".into(),
            api_key: "test".into(),
            model: "gemini-test".into(),
            max_tokens: 4000,
            temperature: None,
        })
        .unwrap();
        let thought = serde_json::json!({
            "thought": true,
            "text": "checking",
            "thoughtSignature": "opaque-signature"
        });
        let call = serde_json::json!({
            "functionCall": {"id":"call-7","name":"read","args":{"path":"a.rs"}}
        });
        let mut assistant = crate::model::Message::assistant("");
        assistant.tool_calls = vec![ToolCall {
            id: "call-7".into(),
            name: "read".into(),
            args: serde_json::json!({"path":"a.rs"}),
        }];
        assistant.provider_state = Some(ProviderState {
            provider: "gemini".into(),
            data: serde_json::json!({"parts":[thought.clone(), call.clone()]}),
        });
        let body = serde_json::to_value(
            backend
                .request(Conversation::new(
                    None,
                    vec![assistant, crate::model::Message::tool("call-7", "contents")],
                    0,
                ))
                .unwrap(),
        )
        .unwrap();

        assert_eq!(
            body["contents"][0]["parts"],
            serde_json::json!([thought, call])
        );
        assert_eq!(
            body["contents"][1]["parts"][0]["functionResponse"]["id"],
            "call-7"
        );
        assert_eq!(
            body["contents"][1]["parts"][0]["functionResponse"]["name"],
            "read"
        );
        assert!(validate_finish_reason(Some("SAFETY")).is_err());
        assert!(validate_finish_reason(None).is_err());
        assert!(validate_finish_reason(Some("STOP")).is_ok());
        let blocked: GeminiResponse = serde_json::from_value(serde_json::json!({
            "candidates": [{"finishReason":"SAFETY"}]
        }))
        .unwrap();
        assert_eq!(
            blocked.candidates[0].finish_reason.as_deref(),
            Some("SAFETY")
        );
    }

    #[test]
    fn tolerates_explicit_null_candidates_content_and_parts() {
        let nulled: GeminiResponse = serde_json::from_value(serde_json::json!({
            "candidates": null,
            "usageMetadata": null
        }))
        .unwrap();
        assert!(nulled.candidates.is_empty());

        let null_content: GeminiResponse = serde_json::from_value(serde_json::json!({
            "candidates": [{"content": null}]
        }))
        .unwrap();
        assert!(null_content.candidates[0].content.parts.is_empty());

        let null_parts: GeminiResponse = serde_json::from_value(serde_json::json!({
            "candidates": [{"content": {"parts": null}}]
        }))
        .unwrap();
        assert!(null_parts.candidates[0].content.parts.is_empty());
    }
}
