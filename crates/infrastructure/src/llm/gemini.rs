use async_trait::async_trait;
use kxai_core::tool::ToolCall;
use kxai_shared::context::{LlmUsage, LlmUsageStatus};
use kxai_shared::error::LLMError;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::time::Duration;

use super::http::send_with_retries;
use super::{Conversation, Response, SamplingBackend};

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
}

#[derive(Serialize)]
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
    parts: Vec<GeminiPart>,
}

#[derive(Serialize)]
#[serde(untagged)]
#[allow(dead_code)]
enum GeminiPart {
    Text {
        text: String,
    },
    FunctionCall {
        function_call: GeminiFunctionCall,
    },
    FunctionResponse {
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
struct GeminiGenerationConfig {
    max_output_tokens: u64,
    temperature: f64,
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
    function_call: Option<GeminiFunctionCallResponse>,
}

#[derive(Deserialize)]
struct GeminiFunctionCallResponse {
    name: String,
    #[serde(default)]
    args: serde_json::Value,
}

#[derive(Deserialize)]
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

        let system_instruction = conversation
            .system_prompt
            .map(|sys| GeminiSystemInstruction {
                parts: vec![GeminiPart::Text { text: sys }],
            });

        let mut contents: Vec<GeminiContent> = Vec::new();
        for m in &conversation.messages {
            let parts = match m.role {
                super::MessageRole::Tool => {
                    let name = m.tool_call_id.as_deref().unwrap_or("unknown");
                    vec![GeminiPart::FunctionResponse {
                        function_response: GeminiFunctionResponse {
                            name: name.to_string(),
                            response: serde_json::json!({ "content": m.content }),
                        },
                    }]
                }
                _ => vec![GeminiPart::Text {
                    text: m.content.clone(),
                }],
            };
            contents.push(GeminiContent { parts });
        }

        let tools = if conversation.tools.is_empty() {
            None
        } else {
            Some(vec![GeminiToolDecl {
                function_declarations: conversation
                    .tools
                    .iter()
                    .map(|t| GeminiFunctionDecl {
                        name: t.name.clone(),
                        description: t.description.clone(),
                        parameters: t.input_schema.clone(),
                    })
                    .collect(),
            }])
        };

        let max_tokens = if conversation.max_tokens > 0 {
            conversation.max_tokens
        } else {
            self.max_tokens
        };

        let body = GeminiRequest {
            contents,
            system_instruction,
            generation_config: GeminiGenerationConfig {
                max_output_tokens: max_tokens,
                temperature: self.temperature,
            },
            tools,
        };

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
        let mut tool_calls = Vec::new();

        for part in candidate.content.parts {
            if let Some(text) = part.text
                && !text.is_empty()
            {
                if !content.is_empty() {
                    content.push('\n');
                }
                content.push_str(&text);
            }
            if let Some(fc) = part.function_call {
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
            .unwrap_or_else(|| LlmUsage::estimated(0, content.len().div_ceil(4) as u64));
        let token_usage = usage.legacy_total();

        Ok(Response {
            content,
            token_usage,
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
}
