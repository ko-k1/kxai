//! Image generators behind the core [`ImageGenerator`] port, and the
//! `[image]` section of `koteli.toml` that selects one.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use koteli_core::model::image::{ImageGenerator, ImageRequest};
use koteli_shared::error::{LLMError, ProviderErrorKind};
use serde::{Deserialize, Serialize};

use super::http::{classify_http_error, classify_reqwest_error, provider_client};
use super::secret::SecretString;

const PROVIDER: &str = "image";
const DEFAULT_OPENAI_BASE_URL: &str = "https://api.openai.com/v1";
/// How long one generation may take.
///
/// WHY longer than a chat call's header timeout: an image endpoint answers
/// only when the whole image is done, which commonly takes a minute.
const GENERATION_TIMEOUT: Duration = Duration::from_secs(300);
/// The largest image accepted from an endpoint.
const MAX_IMAGE_BYTES: usize = 20 * 1024 * 1024;
const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

/// The fixed image the offline generator returns: one opaque blue pixel.
const OFFLINE_PNG: &[u8] = b"\x89\x50\x4e\x47\x0d\x0a\x1a\x0a\x00\x00\x00\x0d\x49\x48\x44\x52\x00\x00\x00\x01\x00\x00\x00\x01\x08\x06\x00\x00\x00\x1f\x15\xc4\x89\x00\x00\x00\x0d\x49\x44\x41\x54\x78\x9c\x63\x88\xee\x7d\xff\x1f\x00\x05\xf5\x02\xd7\xfc\x76\xd7\xf8\x00\x00\x00\x00\x49\x45\x4e\x44\xae\x42\x60\x82";

/// Which image endpoint `[image]` selects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageProvider {
    /// An OpenAI-compatible `POST {base_url}/images/generations`.
    OpenaiCompat,
    /// The deterministic offline generator.
    Mock,
}

/// The `[image]` section of `koteli.toml`.
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ImageGenerationConfig {
    pub provider: ImageProvider,
    /// Endpoint root; defaults to OpenAI's for `openai_compat`.
    pub base_url: Option<String>,
    /// Model name; required for `openai_compat`.
    pub model: Option<String>,
    /// A `$env:NAME` reference to the key, never the key itself.
    pub api_key: Option<String>,
}

impl fmt::Debug for ImageGenerationConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ImageGenerationConfig")
            .field("provider", &self.provider)
            .field("base_url", &self.base_url)
            .field("model", &self.model)
            .field("api_key", &self.api_key.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

/// Build the generator `config` selects, or say why it cannot be built.
///
/// WHY a reference only: every call costs money, and a literal key in a TOML
/// file is one copy away from a commit. The daemon loads its `.env` before
/// this runs, so `$env:` covers that file too.
pub fn image_generator(config: &ImageGenerationConfig) -> Result<Arc<dyn ImageGenerator>, String> {
    match config.provider {
        ImageProvider::Mock => Ok(Arc::new(OfflineImageGenerator)),
        ImageProvider::OpenaiCompat => {
            let model = config
                .model
                .as_deref()
                .map(str::trim)
                .filter(|model| !model.is_empty())
                .ok_or("[image].model is required for provider = \"openai_compat\"")?;
            let reference = config.api_key.as_deref().map(str::trim).unwrap_or_default();
            let Some(variable) = reference.strip_prefix("$env:").map(str::trim) else {
                return Err(
                    "[image].api_key must name an environment variable as \"$env:NAME\"".into(),
                );
            };
            let api_key = std::env::var(variable)
                .ok()
                .filter(|key| !key.trim().is_empty())
                .ok_or_else(|| format!("[image].api_key names {variable}, which is not set"))?;
            let base_url = config
                .base_url
                .as_deref()
                .map(str::trim)
                .filter(|url| !url.is_empty())
                .unwrap_or(DEFAULT_OPENAI_BASE_URL)
                .trim_end_matches('/')
                .to_owned();
            let client = provider_client().map_err(|error| error.to_string())?;
            Ok(Arc::new(OpenAiImageGenerator {
                client,
                base_url,
                model: model.to_owned(),
                api_key: api_key.into(),
            }))
        }
    }
}

/// Returns [`OFFLINE_PNG`] for every request.
pub struct OfflineImageGenerator;

#[async_trait]
impl ImageGenerator for OfflineImageGenerator {
    async fn generate(&self, _request: ImageRequest) -> Result<Vec<u8>, LLMError> {
        Ok(OFFLINE_PNG.to_vec())
    }
}

/// Generates through an OpenAI-compatible images endpoint.
struct OpenAiImageGenerator {
    client: reqwest::Client,
    base_url: String,
    model: String,
    api_key: SecretString,
}

#[derive(Deserialize)]
struct GenerationResponse {
    #[serde(default)]
    data: Vec<GeneratedImage>,
}

#[derive(Deserialize)]
struct GeneratedImage {
    b64_json: Option<String>,
    url: Option<String>,
}

fn invalid_response(message: impl Into<String>) -> LLMError {
    LLMError::provider_error(
        PROVIDER,
        ProviderErrorKind::InvalidResponse,
        None,
        None,
        message.into(),
    )
}

impl OpenAiImageGenerator {
    /// Send `request` and return the body of a successful answer.
    async fn send(&self, request: reqwest::RequestBuilder) -> Result<Vec<u8>, LLMError> {
        let transport = |error: reqwest::Error| {
            classify_reqwest_error(PROVIDER, &self.model, GENERATION_TIMEOUT, &error).error
        };
        let response = request
            .timeout(GENERATION_TIMEOUT)
            .send()
            .await
            .map_err(transport)?;
        // WHY: base64 grows an image by a third, so twice the image bound
        // admits any acceptable answer and refuses a runaway one unread.
        if response
            .content_length()
            .is_some_and(|length| length > (MAX_IMAGE_BYTES * 2) as u64)
        {
            return Err(invalid_response("the image endpoint's answer is too large"));
        }
        let status = response.status();
        let headers = response.headers().clone();
        let body = response.bytes().await.map_err(transport)?;
        if !status.is_success() {
            let text = String::from_utf8_lossy(&body);
            return Err(classify_http_error(PROVIDER, status, &headers, &text).error);
        }
        Ok(body.to_vec())
    }
}

#[async_trait]
impl ImageGenerator for OpenAiImageGenerator {
    async fn generate(&self, request: ImageRequest) -> Result<Vec<u8>, LLMError> {
        // WHY no `response_format`: GPT image models refuse the field and
        // always answer in base64; older models answer with a URL, which is
        // fetched below.
        let mut body = serde_json::json!({
            "model": self.model,
            "prompt": request.prompt,
            "n": 1,
        });
        if let Some(size) = request.size {
            body["size"] = size.into();
        }
        let answer = self
            .send(
                self.client
                    .post(format!("{}/images/generations", self.base_url))
                    .bearer_auth(self.api_key.expose())
                    .json(&body),
            )
            .await?;
        let parsed: GenerationResponse = serde_json::from_slice(&answer)
            .map_err(|error| invalid_response(format!("unreadable answer: {error}")))?;
        let image = parsed
            .data
            .into_iter()
            .next()
            .ok_or_else(|| invalid_response("the answer holds no image"))?;
        let bytes = match (image.b64_json, image.url) {
            (Some(data), _) => base64::engine::general_purpose::STANDARD
                .decode(data.trim())
                .map_err(|error| invalid_response(format!("bad base64 image: {error}")))?,
            (None, Some(url)) if url.starts_with("https://") || url.starts_with("http://") => {
                // WHY no key: the endpoint pre-signs the URL, and the key
                // must not travel to whatever host it names.
                self.send(self.client.get(url)).await?
            }
            _ => return Err(invalid_response("the answer holds no image data")),
        };
        if bytes.len() > MAX_IMAGE_BYTES {
            return Err(invalid_response(format!(
                "the image is {} bytes, over the {MAX_IMAGE_BYTES}-byte limit",
                bytes.len()
            )));
        }
        if !bytes.starts_with(PNG_SIGNATURE) {
            return Err(invalid_response("the endpoint did not return a PNG"));
        }
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    const OFFLINE_PNG_BASE64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGOI7n3/HwAF9QLX/HbX+AAAAABJRU5ErkJggg==";

    /// Answers each connection with the next `(status, body)` and returns
    /// the requests it read.
    async fn endpoint(
        answers: Vec<(u16, Vec<u8>)>,
    ) -> (String, tokio::task::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let mut requests = Vec::new();
            for (status, body) in answers {
                let (mut socket, _) = listener.accept().await.unwrap();
                requests.push(read_request(&mut socket).await);
                let head = format!(
                    "HTTP/1.1 {status} test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                socket.write_all(head.as_bytes()).await.unwrap();
                socket.write_all(&body).await.unwrap();
            }
            requests
        });
        (format!("http://{address}/v1"), server)
    }

    /// Read one request through its declared body.
    async fn read_request(socket: &mut tokio::net::TcpStream) -> String {
        let mut request = Vec::new();
        let mut buffer = [0_u8; 4096];
        loop {
            let read = socket.read(&mut buffer).await.unwrap();
            request.extend_from_slice(&buffer[..read]);
            let text = String::from_utf8_lossy(&request).into_owned();
            let Some(end) = text.find("\r\n\r\n") else {
                continue;
            };
            let length = text[..end]
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())?
                })
                .unwrap_or(0);
            if read == 0 || request.len() >= end + 4 + length {
                return text;
            }
        }
    }

    fn generator(base_url: &str) -> OpenAiImageGenerator {
        OpenAiImageGenerator {
            client: provider_client().unwrap(),
            base_url: base_url.into(),
            model: "test-image".into(),
            api_key: String::from("test-key").into(),
        }
    }

    fn request() -> ImageRequest {
        ImageRequest {
            prompt: "a blue pixel".into(),
            size: Some("1024x1024".into()),
        }
    }

    fn has_key(request: &str) -> bool {
        request
            .to_ascii_lowercase()
            .contains("authorization: bearer test-key")
    }

    #[tokio::test]
    async fn returns_the_base64_png_and_sends_model_prompt_and_size() {
        let body = format!(r#"{{"data":[{{"b64_json":"{OFFLINE_PNG_BASE64}"}}]}}"#);
        let (url, server) = endpoint(vec![(200, body.into_bytes())]).await;

        let image = generator(&url).generate(request()).await.unwrap();

        assert_eq!(image, OFFLINE_PNG);
        let sent = server.await.unwrap().remove(0);
        assert!(sent.starts_with("POST /v1/images/generations "), "{sent}");
        assert!(has_key(&sent), "{sent}");
        let json: serde_json::Value =
            serde_json::from_str(sent.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"model": "test-image", "prompt": "a blue pixel", "n": 1, "size": "1024x1024"})
        );
    }

    #[tokio::test]
    async fn fetches_an_image_answered_by_url_without_the_key() {
        let (image_host, image_server) = endpoint(vec![(200, OFFLINE_PNG.to_vec())]).await;
        let body = format!(r#"{{"data":[{{"url":"{image_host}/img.png"}}]}}"#);
        let (url, server) = endpoint(vec![(200, body.into_bytes())]).await;

        let image = generator(&url).generate(request()).await.unwrap();

        assert_eq!(image, OFFLINE_PNG);
        assert!(has_key(&server.await.unwrap()[0]));
        let fetched = image_server.await.unwrap().remove(0);
        assert!(fetched.starts_with("GET /v1/img.png "), "{fetched}");
        assert!(!has_key(&fetched), "the key stays with the endpoint");
    }

    #[tokio::test]
    async fn reports_provider_errors_and_unusable_answers() {
        let cases = [
            (401, r#"{"error":{"message":"bad key"}}"#, "bad key"),
            (200, r#"{"data":[]}"#, "no image"),
            (
                200,
                r#"{"data":[{"url":"file:///etc/passwd"}]}"#,
                "no image data",
            ),
            (200, r#"{"data":[{"b64_json":"!!"}]}"#, "bad base64"),
            (
                200,
                r#"{"data":[{"b64_json":"aGVsbG8="}]}"#,
                "not return a PNG",
            ),
            (200, "not json", "unreadable"),
        ];
        for (status, body, expected) in cases {
            let (url, _server) = endpoint(vec![(status, body.as_bytes().to_vec())]).await;
            let error = generator(&url).generate(request()).await.unwrap_err();
            assert!(error.to_string().contains(expected), "{expected}: {error}");
        }
    }

    #[tokio::test]
    async fn the_offline_generator_returns_a_png() {
        let image = OfflineImageGenerator.generate(request()).await.unwrap();
        assert!(image.starts_with(PNG_SIGNATURE));
        assert_eq!(
            base64::engine::general_purpose::STANDARD.encode(&image),
            OFFLINE_PNG_BASE64
        );
    }

    #[test]
    fn config_needs_a_model_and_a_key_reference() {
        let config = |model: Option<&str>, api_key: Option<&str>| ImageGenerationConfig {
            provider: ImageProvider::OpenaiCompat,
            base_url: None,
            model: model.map(str::to_owned),
            api_key: api_key.map(str::to_owned),
        };
        let reason = |config| image_generator(&config).err().unwrap_or_default();

        assert!(reason(config(None, Some("$env:PATH"))).contains("model is required"));
        assert!(reason(config(Some("m"), Some("sk-literal"))).contains("$env:NAME"));
        assert!(reason(config(Some("m"), None)).contains("$env:NAME"));
        assert!(
            reason(config(Some("m"), Some("$env:KOTELI_TEST_UNSET_IMAGE_KEY"))).contains("not set")
        );
        assert!(image_generator(&config(Some("m"), Some("$env:PATH"))).is_ok());
        let mock = ImageGenerationConfig {
            provider: ImageProvider::Mock,
            ..config(None, None)
        };
        assert!(image_generator(&mock).is_ok());
    }

    #[test]
    fn the_section_parses_strictly_and_debug_hides_the_key_reference() {
        let config: ImageGenerationConfig = toml::from_str(
            "provider = \"openai_compat\"\nmodel = \"m\"\napi_key = \"$env:SECRET_NAME\"",
        )
        .unwrap();
        let debug = format!("{config:?}");
        assert!(!debug.contains("SECRET_NAME"), "{debug}");
        assert!(toml::from_str::<ImageGenerationConfig>("provider = \"dalle\"").is_err());
        assert!(toml::from_str::<ImageGenerationConfig>("provider = \"mock\"\nextra = 1").is_err());
    }
}
