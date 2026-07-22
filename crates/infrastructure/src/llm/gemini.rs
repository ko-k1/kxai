use async_trait::async_trait;
use futures::StreamExt;
use kxai_core::tool::ToolCall;
use kxai_shared::context::{LlmUsage, LlmUsageStatus};
use kxai_shared::error::LLMError;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;

use super::http::{classify_reqwest_error, send_with_retries};
use super::{Conversation, MessageRole, Response, SamplingBackend, SseDecoder};

pub struct GeminiConfig {
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    pub max_tokens: u64,
    pub temperature: f64,
}

pub struct GeminiBackend {
    client: Client,
    base_url: String,
    api_key: String,
    model: String,
    max_tokens: u64,
    temperature: f64,
}

impl GeminiBackend {
    pub fn new(config: GeminiConfig) -> Result<Self, anyhow::Error> {
        let client = Client::builder()
            .timeout(Duration::from_secs(120))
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

    fn request(&self, conversation: Conversation) -> GeminiRequest {
        let system_instruction = conversation
            .system_prompt
            .map(|text| GeminiSystemInstruction {
                parts: vec![GeminiPart::Text {
                    text,
                    thought_signature: None,
                }],
            });
        let contents = conversation
            .messages
            .into_iter()
            .map(|message| {
                let (role, parts) = match message.role {
                    MessageRole::User => (
                        "user",
                        vec![GeminiPart::Text {
                            text: message.content,
                            thought_signature: None,
                        }],
                    ),
                    MessageRole::Assistant => {
                        let mut parts = Vec::new();
                        if !message.content.is_empty() {
                            parts.push(GeminiPart::Text {
                                text: message.content,
                                thought_signature: None,
                            });
                        }
                        for (index, call) in message.tool_calls.into_iter().enumerate() {
                            parts.push(GeminiPart::FunctionCall {
                                function_call: GeminiFunctionCall {
                                    name: call.name,
                                    args: call.args,
                                },
                                thought_signature: (index == 0)
                                    .then(|| message.reasoning_signature.clone())
                                    .flatten(),
                            });
                        }
                        ("model", parts)
                    }
                    MessageRole::Tool => (
                        "user",
                        vec![GeminiPart::FunctionResponse {
                            function_response: GeminiFunctionResponse {
                                name: message
                                    .tool_call_id
                                    .as_deref()
                                    .and_then(|id| id.strip_prefix("fc_"))
                                    .unwrap_or("unknown")
                                    .to_string(),
                                response: serde_json::json!({ "content": message.content }),
                            },
                        }],
                    ),
                };
                GeminiContent {
                    role: Some(role.into()),
                    parts,
                }
            })
            .collect();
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
        let model = self.model.to_ascii_lowercase();
        let thinking_config =
            (model.contains("2.5") || model.contains("gemini-3") || model.contains("thinking"))
                .then_some(GeminiThinkingConfig {
                    include_thoughts: true,
                });
        GeminiRequest {
            contents,
            system_instruction,
            generation_config: GeminiGenerationConfig {
                max_output_tokens,
                temperature: self.temperature,
                thinking_config,
            },
            tools,
        }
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
    parts: Vec<GeminiPart>,
}

#[derive(Serialize)]
#[serde(untagged)]
#[allow(dead_code)]
enum GeminiPart {
    Text {
        text: String,
        #[serde(rename = "thoughtSignature", skip_serializing_if = "Option::is_none")]
        thought_signature: Option<String>,
    },
    FunctionCall {
        #[serde(rename = "functionCall")]
        function_call: GeminiFunctionCall,
        #[serde(rename = "thoughtSignature", skip_serializing_if = "Option::is_none")]
        thought_signature: Option<String>,
    },
    FunctionResponse {
        #[serde(rename = "functionResponse")]
        function_response: GeminiFunctionResponse,
    },
}

#[derive(Serialize)]
struct GeminiFunctionCall {
    name: String,
    args: serde_json::Value,
}

#[derive(Serialize)]
struct GeminiFunctionResponse {
    name: String,
    response: serde_json::Value,
}

#[derive(Serialize)]
struct GeminiSystemInstruction {
    parts: Vec<GeminiPart>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GeminiGenerationConfig {
    max_output_tokens: u64,
    temperature: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    thinking_config: Option<GeminiThinkingConfig>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GeminiThinkingConfig {
    include_thoughts: bool,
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
    candidates: Vec<GeminiCandidate>,
    #[serde(default, rename = "usageMetadata")]
    usage_metadata: Option<GeminiUsageMetadata>,
}

#[derive(Deserialize)]
struct GeminiCandidate {
    content: GeminiContentResponse,
}

#[derive(Deserialize)]
struct GeminiContentResponse {
    parts: Vec<GeminiPartResponse>,
}

#[derive(Deserialize)]
struct GeminiPartResponse {
    text: Option<String>,
    #[serde(default)]
    thought: bool,
    #[serde(default, rename = "thoughtSignature")]
    thought_signature: Option<String>,
    #[serde(default)]
    function_call: Option<GeminiFunctionCallResponse>,
}

#[derive(Deserialize)]
struct GeminiFunctionCallResponse {
    name: String,
    #[serde(default)]
    args: serde_json::Value,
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
        LlmUsage {
            status: LlmUsageStatus::Exact,
            input_tokens: self.prompt_token_count,
            output_tokens: self.candidates_token_count,
            cached_input_tokens: self.cached_content_token_count,
            cache_write_tokens: None,
            reasoning_tokens: self.thoughts_token_count,
            total_tokens: self.total_token_count,
        }
    }
}

#[async_trait]
impl SamplingBackend for GeminiBackend {
    async fn think(&self, conversation: Conversation) -> Result<Response, LLMError> {
        let url = format!(
            "{}/v1beta/models/{}:generateContent",
            self.base_url, self.model
        );

        let body = self.request(conversation);

        let resp = send_with_retries("gemini", &self.model, Duration::from_secs(120), || {
            self.client
                .post(&url)
                .header("x-goog-api-key", &self.api_key)
                .json(&body)
        })
        .await?;

        let api_resp: GeminiResponse =
            resp.json().await.map_err(|e| LLMError::InvalidResponse {
                reason: format!("failed to parse Gemini response: {e}"),
            })?;

        let candidate =
            api_resp
                .candidates
                .into_iter()
                .next()
                .ok_or_else(|| LLMError::InvalidResponse {
                    reason: "no candidates returned from Gemini API".into(),
                })?;

        let mut content = String::new();
        let mut reasoning = String::new();
        let mut reasoning_signature = None;
        let mut tool_calls = Vec::new();

        for part in candidate.content.parts {
            let GeminiPartResponse {
                text,
                thought,
                thought_signature,
                function_call,
            } = part;
            if thought_signature.is_some() {
                reasoning_signature = thought_signature;
            }
            if let Some(text) = text
                && !text.is_empty()
            {
                if thought {
                    reasoning.push_str(&text);
                } else {
                    content.push_str(&text);
                }
            }
            if let Some(fc) = function_call {
                let args = if fc.args.is_null() {
                    serde_json::json!({})
                } else {
                    fc.args.clone()
                };
                tool_calls.push(ToolCall {
                    id: format!("fc_{}", fc.name),
                    name: fc.name,
                    args,
                });
            }
        }

        let usage = api_resp
            .usage_metadata
            .map(GeminiUsageMetadata::normalized)
            .unwrap_or_else(|| {
                LlmUsage::estimated(0, (content.len() + reasoning.len()).div_ceil(4) as u64)
            });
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
        let url = format!(
            "{}/v1beta/models/{}:streamGenerateContent?alt=sse",
            self.base_url, self.model
        );
        let body = self.request(conversation);
        let resp = send_with_retries("gemini", &self.model, Duration::from_secs(120), || {
            self.client
                .post(&url)
                .header("x-goog-api-key", &self.api_key)
                .json(&body)
        })
        .await?;

        let mut content = String::new();
        let mut reasoning = String::new();
        let mut reasoning_signature = None;
        let mut tool_calls = Vec::new();
        let mut usage = None;
        let mut decoder = SseDecoder::default();
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|error| {
                classify_reqwest_error("gemini", &self.model, Duration::from_secs(120), &error)
                    .error
            })?;
            for data in decoder.push(&chunk) {
                let Ok(response) = serde_json::from_str::<GeminiResponse>(&data) else {
                    continue;
                };
                if response.usage_metadata.is_some() {
                    usage = response.usage_metadata;
                }
                for candidate in response.candidates {
                    for part in candidate.content.parts {
                        if part.thought_signature.is_some() {
                            reasoning_signature = part.thought_signature;
                        }
                        if let Some(text) = part.text {
                            if part.thought {
                                reasoning.push_str(&text);
                                if !text.is_empty() {
                                    let _ = token_tx.send(text);
                                }
                            } else {
                                content.push_str(&text);
                            }
                        }
                        if let Some(call) = part.function_call {
                            tool_calls.push(ToolCall {
                                id: format!("fc_{}", call.name),
                                name: call.name,
                                args: if call.args.is_null() {
                                    serde_json::json!({})
                                } else {
                                    call.args
                                },
                            });
                        }
                    }
                }
            }
        }

        let usage = usage
            .map(GeminiUsageMetadata::normalized)
            .unwrap_or_else(|| {
                LlmUsage::estimated(0, (content.len() + reasoning.len()).div_ceil(4) as u64)
            });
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
    fn request_uses_stream_compatible_camel_case_thought_summaries() {
        let backend = GeminiBackend::new(GeminiConfig {
            base_url: "http://localhost".into(),
            api_key: "test".into(),
            model: "gemini-2.5-flash".into(),
            max_tokens: 4000,
            temperature: 0.7,
        })
        .unwrap();
        let body = serde_json::to_value(backend.request(Conversation::new(
            Some("system".into()),
            vec![crate::llm::Message::user("hello")],
            0,
        )))
        .unwrap();

        assert_eq!(
            body["generationConfig"]["thinkingConfig"]["includeThoughts"],
            true
        );
        assert_eq!(body["systemInstruction"]["parts"][0]["text"], "system");
        assert_eq!(body["contents"][0]["role"], "user");
        assert!(body.get("generation_config").is_none());
    }
}
