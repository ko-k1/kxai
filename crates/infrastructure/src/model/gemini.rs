//! Gemini sampling adapter and private wire representation.

use async_trait::async_trait;
use koteli_core::model::{ChatStreamDelta, ProviderState};
use koteli_core::tool::ToolCall;
use koteli_shared::context::LlmUsage;
use koteli_shared::error::{LLMError, ProviderErrorKind};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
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
}

impl GeminiBackend {
    pub(crate) fn new(config: GeminiConfig) -> Result<Self, anyhow::Error> {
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
                MessageRole::User => ("user", vec![serde_json::json!({ "text": message.content })]),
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
        Ok(GeminiRequest {
            contents,
            system_instruction,
            generation_config: GeminiGenerationConfig {
                max_output_tokens,
                temperature: self.temperature,
            },
            tools,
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
    size: StreamSizeBudget,
}

impl GeminiParts {
    fn push(
        &mut self,
        part: serde_json::Value,
        stream_tx: Option<&Sender<ChatStreamDelta>>,
    ) -> Result<(), String> {
        let retained_bytes = serde_json::to_vec(&part)
            .map_err(|error| format!("failed to measure Gemini stream part: {error}"))?
            .len();
        self.size.charge(retained_bytes)?;
        if let Some(signature) = part["thoughtSignature"].as_str() {
            self.reasoning_signature = Some(signature.to_string());
        }
        if let Some(text) = part["text"].as_str().filter(|text| !text.is_empty()) {
            if part["thought"].as_bool().unwrap_or(false) {
                self.reasoning.push_str(text);
                if let Some(tx) = stream_tx {
                    koteli_core::chat::try_send_stream_delta(tx, ChatStreamDelta::reasoning(text))
                        .map_err(|error| error.to_string())?;
                }
            } else {
                self.content.push_str(text);
                if let Some(tx) = stream_tx {
                    koteli_core::chat::try_send_stream_delta(tx, ChatStreamDelta::content(text))
                        .map_err(|error| error.to_string())?;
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

fn gemini_response_error(
    model: &str,
    request_id: Option<String>,
    attempt_count: usize,
    reason: impl Into<String>,
) -> LLMError {
    LLMError::provider_error(
        "gemini",
        ProviderErrorKind::InvalidResponse,
        None,
        None,
        reason,
    )
    .with_provider_context(model, request_id, attempt_count)
}

fn prompt_block(response: &GeminiResponse) -> Option<String> {
    response
        .prompt_feedback
        .as_ref()
        .and_then(|feedback| feedback["blockReason"].as_str())
        .map(|reason| format!("Gemini blocked the prompt: {reason}"))
}

#[derive(Debug)]
enum GeminiStreamError {
    Protocol(String),
    Provider(serde_json::Value),
}

impl From<String> for GeminiStreamError {
    fn from(reason: String) -> Self {
        Self::Protocol(reason)
    }
}

fn apply_stream_response(
    response: GeminiResponse,
    parts: &mut GeminiParts,
    usage: &mut Option<GeminiUsageMetadata>,
    terminal: &mut bool,
    stream_tx: &Sender<ChatStreamDelta>,
) -> Result<(), GeminiStreamError> {
    if let Some(error) = &response.error {
        return Err(GeminiStreamError::Provider(error.clone()));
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
            parts.push(part, Some(stream_tx))?;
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

        run_with_retries("gemini", &self.model, None, |attempt, _attempt_tx| {
            let body = &body;
            let url = &url;
            async move {
                let resp = send_once(
                    "gemini",
                    &self.model,
                    Duration::from_secs(120),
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
                        ClassifiedProviderError::terminal(gemini_response_error(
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
                    return Err(ClassifiedProviderError::terminal(gemini_response_error(
                        &self.model,
                        response_request_id,
                        attempt,
                        reason,
                    )));
                }
                let candidate = api_resp.candidates.into_iter().next().ok_or_else(|| {
                    ClassifiedProviderError::terminal(gemini_response_error(
                        &self.model,
                        response_request_id.clone(),
                        attempt,
                        "no candidates returned from Gemini API",
                    ))
                })?;
                validate_finish_reason(candidate.finish_reason.as_deref()).map_err(|reason| {
                    ClassifiedProviderError::terminal(gemini_response_error(
                        &self.model,
                        response_request_id.clone(),
                        attempt,
                        reason,
                    ))
                })?;
                let mut parts = GeminiParts::default();
                for part in candidate.content.parts {
                    parts.push(part, None).map_err(|reason| {
                        ClassifiedProviderError::terminal(gemini_response_error(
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
                    return Err(ClassifiedProviderError::terminal(gemini_response_error(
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
                        LlmUsage::estimated(
                            0,
                            (parts.content.len() + parts.reasoning.len()).div_ceil(4) as u64,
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
        })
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
            Some(&stream_tx),
            |attempt, attempt_tx| {
                let body = &body;
                let url = &url;
                async move {
                    let resp = send_once(
                        "gemini",
                        &self.model,
                        Duration::from_secs(120),
                        attempt,
                        self.client
                            .post(url)
                            .header("x-goog-api-key", self.api_key.expose())
                            .json(body),
                    )
                    .await?;
                    let response_request_id = request_id(resp.headers());
                    let response_retry_after = parse_retry_after(resp.headers(), SystemTime::now());
                    let mut parts = GeminiParts::default();
                    let mut usage = None;
                    let mut terminal = false;
                    let mut decoder = SseDecoder::default();
                    let mut stream = resp.bytes_stream();

                    'stream: loop {
                        let next = next_with_idle_timeout(&mut stream, STREAM_IDLE_TIMEOUT)
                            .await
                            .map_err(|_| {
                                ClassifiedProviderError::retryable(
                                    LLMError::provider_error(
                                        "gemini",
                                        ProviderErrorKind::Timeout,
                                        None,
                                        None,
                                        format!(
                                            "Gemini stream was idle for {STREAM_IDLE_TIMEOUT:?}"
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
                                "gemini",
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
                            ClassifiedProviderError::terminal(gemini_response_error(
                                &self.model,
                                response_request_id.clone(),
                                attempt,
                                error.to_string(),
                            ))
                        })? {
                            let response =
                                serde_json::from_str::<GeminiResponse>(&data).map_err(|error| {
                                    tracing::debug!(
                                        provider_chunk =
                                            data.chars().take(2000).collect::<String>().as_str(),
                                        "Gemini stream chunk failed to parse"
                                    );
                                    ClassifiedProviderError::terminal(gemini_response_error(
                                        &self.model,
                                        response_request_id.clone(),
                                        attempt,
                                        format!(
                                            "malformed JSON in Gemini stream: {error}; chunk: {}",
                                            stream_parse_snippet(&data)
                                        ),
                                    ))
                                })?;
                            apply_stream_response(
                                response,
                                &mut parts,
                                &mut usage,
                                &mut terminal,
                                &attempt_tx,
                            )
                            .map_err(|error| match error {
                                GeminiStreamError::Provider(value) => classify_stream_error(
                                    "gemini",
                                    &self.model,
                                    response_request_id.clone(),
                                    attempt,
                                    response_retry_after,
                                    &value,
                                ),
                                GeminiStreamError::Protocol(reason) => {
                                    ClassifiedProviderError::terminal(gemini_response_error(
                                        &self.model,
                                        response_request_id.clone(),
                                        attempt,
                                        reason,
                                    ))
                                }
                            })?;
                            if terminal {
                                break 'stream;
                            }
                        }
                    }
                    if !terminal {
                        for data in decoder.finish().map_err(|error| {
                            ClassifiedProviderError::terminal(gemini_response_error(
                                &self.model,
                                response_request_id.clone(),
                                attempt,
                                error.to_string(),
                            ))
                        })? {
                            let response =
                                serde_json::from_str::<GeminiResponse>(&data).map_err(|error| {
                                    tracing::debug!(
                                        provider_chunk =
                                            data.chars().take(2000).collect::<String>().as_str(),
                                        "Gemini stream chunk failed to parse"
                                    );
                                    ClassifiedProviderError::terminal(gemini_response_error(
                                        &self.model,
                                        response_request_id.clone(),
                                        attempt,
                                        format!(
                                            "malformed JSON in Gemini stream: {error}; chunk: {}",
                                            stream_parse_snippet(&data)
                                        ),
                                    ))
                                })?;
                            apply_stream_response(
                                response,
                                &mut parts,
                                &mut usage,
                                &mut terminal,
                                &attempt_tx,
                            )
                            .map_err(|error| match error {
                                GeminiStreamError::Provider(value) => classify_stream_error(
                                    "gemini",
                                    &self.model,
                                    response_request_id.clone(),
                                    attempt,
                                    response_retry_after,
                                    &value,
                                ),
                                GeminiStreamError::Protocol(reason) => {
                                    ClassifiedProviderError::terminal(gemini_response_error(
                                        &self.model,
                                        response_request_id.clone(),
                                        attempt,
                                        reason,
                                    ))
                                }
                            })?;
                        }
                    }
                    if !terminal {
                        return Err(ClassifiedProviderError::retryable(
                            LLMError::provider_error(
                                "gemini",
                                ProviderErrorKind::Network,
                                None,
                                None,
                                "Gemini stream ended before a terminal finishReason",
                            )
                            .with_provider_context(
                                &self.model,
                                response_request_id,
                                attempt,
                            ),
                        ));
                    }
                    if parts.content.is_empty()
                        && parts.reasoning.is_empty()
                        && parts.tool_calls.is_empty()
                    {
                        return Err(ClassifiedProviderError::terminal(gemini_response_error(
                            &self.model,
                            response_request_id,
                            attempt,
                            "Gemini returned a terminal stream with no output",
                        )));
                    }
                    let usage = usage
                        .map(GeminiUsageMetadata::normalized)
                        .unwrap_or_else(|| {
                            LlmUsage::estimated(
                                0,
                                (parts.content.len() + parts.reasoning.len()).div_ceil(4) as u64,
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
