//! The models a provider serves, read from its own model list.
//!
//! Each API family koteli speaks has a list endpoint: OpenAI-compatible
//! servers `GET {base}/models`, Anthropic `GET {base}/v1/models`, Gemini
//! `GET {base}/v1beta/models`. A failure is reported as a short reason with
//! no URL or key in it, so it can cross the protocol boundary.

use std::collections::HashMap;
use std::time::Duration;

use serde::Deserialize;

use super::presets::provider_default_base_url;
use crate::model::http::provider_client;

/// How long one provider's list may take before it counts as unreachable.
pub const MODEL_LIST_TIMEOUT: Duration = Duration::from_secs(10);

/// Upper bound on the models kept from one provider, so a huge catalog
/// cannot grow a response without limit.
pub const MAX_MODELS_PER_PROVIDER: usize = 2_000;

/// Where and how to ask one provider for its models.
#[derive(Clone)]
pub struct ModelListRequest {
    pub provider: String,
    pub base_url: Option<String>,
    pub api_key: Option<String>,
}

impl std::fmt::Debug for ModelListRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModelListRequest")
            .field("provider", &self.provider)
            .field("base_url", &self.base_url)
            .field("api_key", &self.api_key.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

/// Why a provider's models could not be listed. Its text never holds a URL
/// or a key.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ModelListError {
    #[error("no base URL is known for this provider")]
    NoBaseUrl,
    #[error("the server could not be reached")]
    Unreachable,
    #[error("the server did not answer within {} s", MODEL_LIST_TIMEOUT.as_secs())]
    TimedOut,
    #[error("the server refused the key (HTTP {0})")]
    Unauthorized(u16),
    #[error("the server answered HTTP {0}")]
    Status(u16),
    #[error("the server's answer is not a model list")]
    InvalidAnswer,
}

/// The model ids `request.provider` serves, sorted and de-duplicated.
pub async fn list_models(request: &ModelListRequest) -> Result<Vec<String>, ModelListError> {
    let body = model_list(request, &base_url(request)?).await?;
    let mut ids: Vec<String> = body
        .entries()
        .map(|(id, _)| id)
        .filter(|id| !id.is_empty() && answers_chat(id))
        .collect();
    ids.sort();
    ids.dedup();
    ids.truncate(MAX_MODELS_PER_PROVIDER);
    Ok(ids)
}

/// The context window, in tokens, of each model whose size
/// `request.provider` says. LM Studio says it of loaded models only, in a
/// list of its own.
pub async fn list_context_windows(
    request: &ModelListRequest,
) -> Result<HashMap<String, u64>, ModelListError> {
    let base_url = base_url(request)?;
    let body = if request.provider == "lm-studio" {
        // WHY not `/v1/models`: it names the models and nothing else.
        let server = base_url.strip_suffix("/v1").unwrap_or(&base_url);
        model_list(request, &format!("{server}/api/v0")).await?
    } else {
        model_list(request, &base_url).await?
    };
    Ok(body
        .entries()
        .filter_map(|(id, window)| Some((id, window?)))
        .take(MAX_MODELS_PER_PROVIDER)
        .collect())
}

fn base_url(request: &ModelListRequest) -> Result<String, ModelListError> {
    request
        .base_url
        .as_deref()
        .or_else(|| provider_default_base_url(&request.provider))
        .map(|url| url.trim_end_matches('/').to_owned())
        .filter(|url| !url.is_empty())
        .ok_or(ModelListError::NoBaseUrl)
}

async fn model_list(
    request: &ModelListRequest,
    base_url: &str,
) -> Result<ModelListBody, ModelListError> {
    let client = provider_client().map_err(|_| ModelListError::Unreachable)?;
    let key = request.api_key.as_deref().filter(|key| !key.is_empty());
    let builder = match request.provider.as_str() {
        "anthropic" => {
            let builder = client
                .get(format!("{base_url}/v1/models?limit=1000"))
                .header("anthropic-version", "2023-06-01");
            match key {
                Some(key) => builder.header("x-api-key", key),
                None => builder,
            }
        }
        "gemini" => {
            let builder = client.get(format!("{base_url}/v1beta/models?pageSize=1000"));
            match key {
                Some(key) => builder.header("x-goog-api-key", key),
                None => builder,
            }
        }
        _ => {
            let builder = client.get(format!("{base_url}/models"));
            match key {
                Some(key) => builder.bearer_auth(key),
                None => builder,
            }
        }
    };
    let response = builder
        .timeout(MODEL_LIST_TIMEOUT)
        .send()
        .await
        .map_err(|error| {
            if error.is_timeout() {
                ModelListError::TimedOut
            } else {
                ModelListError::Unreachable
            }
        })?;
    let status = response.status().as_u16();
    if status == 401 || status == 403 {
        return Err(ModelListError::Unauthorized(status));
    }
    if !response.status().is_success() {
        return Err(ModelListError::Status(status));
    }
    response
        .json()
        .await
        .map_err(|_| ModelListError::InvalidAnswer)
}

/// Whether `id` names a model a chat turn can run on, by its name: an
/// OpenAI-compatible list says nothing of what a model does.
///
/// WHY: LM Studio and OpenAI list embedding, speech, image, and moderation
/// models beside chat ones; offered for a turn, one fails every call
/// (I-082 F24).
fn answers_chat(id: &str) -> bool {
    const NOT_CHAT: [&str; 7] = [
        "embed",
        "whisper",
        "tts",
        "dall-e",
        "moderation",
        "rerank",
        "transcribe",
    ];
    let id = id.to_ascii_lowercase();
    !NOT_CHAT.iter().any(|kind| id.contains(kind))
}

/// The two list shapes: `{"data":[{"id"}]}` (OpenAI-compatible, Anthropic)
/// and `{"models":[{"name"}]}` (Gemini).
#[derive(Deserialize)]
struct ModelListBody {
    #[serde(default)]
    data: Option<Vec<IdEntry>>,
    #[serde(default)]
    models: Option<Vec<NameEntry>>,
}

impl ModelListBody {
    /// Each model's id and, where the list says it, its context window.
    fn entries(self) -> impl Iterator<Item = (String, Option<u64>)> {
        let listed = self.data.into_iter().flatten().map(|model| {
            let window = model.window();
            (model.id, window)
        });
        let named = self.models.into_iter().flatten().map(|model| {
            // Gemini names a model `models/<id>`; the id is what a call takes.
            let id = model
                .name
                .strip_prefix("models/")
                .map(str::to_owned)
                .unwrap_or(model.name);
            (id, tokens(&model.input_token_limit))
        });
        listed
            .chain(named)
            .map(|(id, window)| (id.trim().to_owned(), window))
    }
}

/// WHY untyped sizes: a server that writes one as something else than a
/// number must still have its models listed.
#[derive(Deserialize)]
struct IdEntry {
    id: String,
    /// LM Studio: the window the model is loaded with.
    #[serde(default)]
    loaded_context_length: serde_json::Value,
    /// OpenRouter and its kind.
    #[serde(default)]
    context_length: serde_json::Value,
    /// vLLM.
    #[serde(default)]
    max_model_len: serde_json::Value,
    /// Anthropic.
    #[serde(default)]
    max_input_tokens: serde_json::Value,
}

impl IdEntry {
    fn window(&self) -> Option<u64> {
        [
            &self.loaded_context_length,
            &self.context_length,
            &self.max_model_len,
            &self.max_input_tokens,
        ]
        .into_iter()
        .find_map(tokens)
    }
}

#[derive(Deserialize)]
struct NameEntry {
    name: String,
    #[serde(default, rename = "inputTokenLimit")]
    input_token_limit: serde_json::Value,
}

fn tokens(value: &serde_json::Value) -> Option<u64> {
    value.as_u64().filter(|tokens| *tokens > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::http::{MockResponse, spawn_status_server};

    fn request(provider: &str, base_url: String) -> ModelListRequest {
        ModelListRequest {
            provider: provider.into(),
            base_url: Some(base_url),
            api_key: Some("sk-test".into()),
        }
    }

    #[tokio::test]
    async fn an_openai_compatible_list_is_sorted_and_deduplicated() {
        let (url, _) = spawn_status_server(vec![MockResponse::new(
            200,
            "Content-Type: application/json\r\n",
            r#"{"object":"list","data":[{"id":"b"},{"id":"a"},{"id":"b"},{"id":" "}]}"#,
        )])
        .await;
        assert_eq!(
            list_models(&request("groq", url)).await.unwrap(),
            vec!["a".to_string(), "b".to_string()]
        );
    }

    /// F24: a model no chat turn can run on is not offered.
    #[tokio::test]
    async fn embedding_and_other_non_chat_models_are_left_out() {
        let (url, _) = spawn_status_server(vec![MockResponse::new(
            200,
            "Content-Type: application/json\r\n",
            r#"{"object":"list","data":[{"id":"qwen3.6-35b"},{"id":"text-embedding-nomic-embed-text-v1.5"},{"id":"whisper-1"},{"id":"tts-1"},{"id":"gpt-4o"},{"id":"omni-moderation-latest"}]}"#,
        )])
        .await;
        assert_eq!(
            list_models(&request("lm-studio", url)).await.unwrap(),
            vec!["gpt-4o".to_string(), "qwen3.6-35b".to_string()]
        );
    }

    #[tokio::test]
    async fn a_gemini_list_drops_the_models_prefix() {
        let (url, _) = spawn_status_server(vec![MockResponse::new(
            200,
            "Content-Type: application/json\r\n",
            r#"{"models":[{"name":"models/gemini-pro"}]}"#,
        )])
        .await;
        assert_eq!(
            list_models(&request("gemini", url)).await.unwrap(),
            vec!["gemini-pro".to_string()]
        );
    }

    /// T-506: the size each provider gives its models, in its own words.
    #[tokio::test]
    async fn a_list_that_says_context_windows_gives_them_by_model() {
        for (provider, list, model, window) in [
            (
                "lm-studio",
                r#"{"data":[{"id":"qwen","state":"loaded","max_context_length":262144,"loaded_context_length":65536},{"id":"idle","state":"not-loaded","max_context_length":32768}]}"#,
                "qwen",
                65_536,
            ),
            (
                "kilo",
                r#"{"data":[{"id":"a/b:free","context_length":1000000},{"id":"idle","context_length":"big"}]}"#,
                "a/b:free",
                1_000_000,
            ),
            (
                "vllm",
                r#"{"data":[{"id":"m","max_model_len":8192},{"id":"idle"}]}"#,
                "m",
                8_192,
            ),
            (
                "anthropic",
                r#"{"data":[{"id":"claude","max_input_tokens":200000},{"id":"idle","max_input_tokens":0}]}"#,
                "claude",
                200_000,
            ),
            (
                "gemini",
                r#"{"models":[{"name":"models/pro","inputTokenLimit":1048576},{"name":"models/idle"}]}"#,
                "pro",
                1_048_576,
            ),
        ] {
            let (url, _) = spawn_status_server(vec![MockResponse::new(
                200,
                "Content-Type: application/json\r\n",
                list,
            )])
            .await;
            let windows = list_context_windows(&request(provider, url)).await.unwrap();
            assert_eq!(
                windows,
                HashMap::from([(model.to_owned(), window)]),
                "{provider}"
            );
        }
    }

    #[tokio::test]
    async fn a_refused_key_and_a_bad_answer_are_named_without_the_url() {
        let (url, _) = spawn_status_server(vec![MockResponse::new(401, "", "{}")]).await;
        let refused = list_models(&request("openai", url.clone()))
            .await
            .unwrap_err();
        assert_eq!(refused, ModelListError::Unauthorized(401));
        assert!(!refused.to_string().contains(&url));

        let (url, _) = spawn_status_server(vec![MockResponse::new(
            200,
            "Content-Type: text/html\r\n",
            "<html>",
        )])
        .await;
        assert_eq!(
            list_models(&request("openai", url)).await.unwrap_err(),
            ModelListError::InvalidAnswer
        );
    }

    #[tokio::test]
    async fn an_unknown_provider_without_a_base_url_is_refused_before_any_call() {
        let request = ModelListRequest {
            provider: "koteli-catalog-test".into(),
            base_url: None,
            api_key: None,
        };
        assert_eq!(
            list_models(&request).await.unwrap_err(),
            ModelListError::NoBaseUrl
        );
    }
}
