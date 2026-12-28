//! Shared model-provider HTTP execution, retries, limits, and error mapping.

mod error;
mod first_answer;

use std::future::Future;
use std::time::{Duration, SystemTime};

use futures::{Stream, StreamExt};
use koteli_core::model::{ChatRetryStatus, ChatStreamDelta};
use koteli_shared::error::{LLMError, ProviderErrorKind};
use reqwest::header::HeaderMap;
use reqwest::{RequestBuilder, Response};
use tokio::sync::mpsc::{Sender, channel};

pub use first_answer::FirstAnswer;

pub use error::{
    ClassifiedProviderError, classify_http_error, classify_llm_error, classify_reqwest_error,
    classify_stream_error,
};

pub const MAX_ATTEMPTS: usize = 6;
/// How long a provider may take to send response headers.
pub const RESPONSE_HEADER_TIMEOUT: Duration = Duration::from_secs(120);
/// How long connecting to a provider may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
pub const STREAM_IDLE_TIMEOUT: Duration = Duration::from_secs(120);

const RETRY_SLEEP_BUDGET: Duration = Duration::from_secs(120);
/// Maximum bytes retained for one non-streaming provider response body.
pub const MAX_RESPONSE_BODY_BYTES: usize = 32 * 1024 * 1024;
const BACKOFFS: [Duration; MAX_ATTEMPTS - 1] = [
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
    Duration::from_secs(16),
    Duration::from_secs(30),
];

#[derive(Default)]
struct ResponseBodyBudget {
    used: usize,
}

impl ResponseBodyBudget {
    fn charge(&mut self, bytes: usize) -> bool {
        let Some(used) = self.used.checked_add(bytes) else {
            return false;
        };
        if used > MAX_RESPONSE_BODY_BYTES {
            return false;
        }
        self.used = used;
        true
    }
}

/// How many attempts a provider call gets, and how long its retries may
/// sleep in all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RetryPolicy {
    /// Attempts, the first included; held to `1..=MAX_ATTEMPTS`.
    pub max_attempts: usize,
    /// Past this, a retry that would sleep longer gives up instead.
    pub sleep_budget: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: MAX_ATTEMPTS,
            sleep_budget: RETRY_SLEEP_BUDGET,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct AttemptMetadata {
    pub count: usize,
}

pub async fn run_with_retries<T, F, Fut>(
    provider: &str,
    model: &str,
    retries: RetryPolicy,
    stream_tx: Option<&Sender<ChatStreamDelta>>,
    operation: F,
) -> Result<T, LLMError>
where
    F: FnMut(usize, Sender<ChatStreamDelta>) -> Fut,
    Fut: Future<Output = Result<T, ClassifiedProviderError>>,
{
    run_with_retries_and_sleep(
        provider,
        model,
        retries,
        stream_tx,
        operation,
        tokio::time::sleep,
    )
    .await
}

async fn run_with_retries_and_sleep<T, F, Fut, S, Sleep>(
    provider: &str,
    model: &str,
    retries: RetryPolicy,
    stream_tx: Option<&Sender<ChatStreamDelta>>,
    mut operation: F,
    mut sleep: S,
) -> Result<T, LLMError>
where
    F: FnMut(usize, Sender<ChatStreamDelta>) -> Fut,
    Fut: Future<Output = Result<T, ClassifiedProviderError>>,
    S: FnMut(Duration) -> Sleep,
    Sleep: Future<Output = ()>,
{
    let max_attempts = retries.max_attempts.clamp(1, MAX_ATTEMPTS);
    let mut slept = Duration::ZERO;
    for attempt in 1..=max_attempts {
        let (attempt_tx, mut attempt_rx) = channel(koteli_core::chat::CHAT_STREAM_CHANNEL_CAPACITY);
        let request = operation(attempt, attempt_tx);
        tokio::pin!(request);
        let mut emitted_partial = false;
        let result = loop {
            tokio::select! {
                result = &mut request => {
                    while let Ok(delta) = attempt_rx.try_recv() {
                        emitted_partial |= !delta.reasoning.is_empty() || !delta.content.is_empty();
                        if let Some(stream_tx) = stream_tx {
                            let _ = stream_tx.send(delta).await;
                        }
                    }
                    break result;
                }
                Some(delta) = attempt_rx.recv() => {
                    emitted_partial |= !delta.reasoning.is_empty() || !delta.content.is_empty();
                    if let Some(stream_tx) = stream_tx {
                        let _ = stream_tx.send(delta).await;
                    }
                }
            }
        };

        let mut classified = match result {
            Ok(value) => return Ok(value),
            Err(classified) => classified,
        };
        let request_id = classified.error.request_id().map(str::to_owned);
        classified.error = classified
            .error
            .with_provider_context(model, request_id, attempt);
        if !classified.retryable || attempt == max_attempts {
            return Err(classified.error);
        }

        let delay = retry_delay(attempt - 1, classified.retry_after(), jitter_fraction());
        if slept.saturating_add(delay) > retries.sleep_budget {
            return Err(classified.error);
        }
        slept += delay;
        let status = ChatRetryStatus {
            attempt: attempt + 1,
            max_attempts,
            delay_ms: delay.as_millis().try_into().unwrap_or(u64::MAX),
            kind: classified.error.provider_kind(),
            message: retry_message(&classified.error),
            reset_partial: emitted_partial,
        };
        tracing::warn!(
            provider,
            model,
            attempt,
            request_id = classified.error.request_id(),
            retry_ms = status.delay_ms,
            "retrying complete provider attempt"
        );
        if let Some(stream_tx) = stream_tx {
            let _ = stream_tx.send(ChatStreamDelta::retry(status)).await;
        }
        sleep(delay).await;
    }

    unreachable!("retry loop returns on success or the final attempt")
}

pub async fn send_once(
    provider: &str,
    model: &str,
    first_answer: impl Into<FirstAnswer>,
    attempt: usize,
    request: RequestBuilder,
) -> Result<Response, ClassifiedProviderError> {
    let first_answer = first_answer.into();
    let timeout = first_answer.limit;
    let sent = tokio::time::timeout(timeout, request.send()).await;
    match sent {
        Ok(Ok(mut response)) if response.status().is_success() => {
            response.extensions_mut().insert(AttemptMetadata { count: attempt });
            Ok(response)
        }
        Ok(Ok(mut response)) => {
            let status = response.status();
            let headers = response.headers().clone();
            response.extensions_mut().insert(AttemptMetadata { count: attempt });
            let body = read_response_body_with_idle_timeout(
                response,
                provider,
                model,
                STREAM_IDLE_TIMEOUT,
            )
            .await
            .map_err(|mut error| {
                if let LLMError::ProviderError(details) = &mut error {
                    details.status_code = Some(status.as_u16());
                    details.retry_after = parse_retry_after(&headers, SystemTime::now());
                }
                classify_llm_error(error)
            })?;
            let mut classified = classify_http_error(
                provider,
                status,
                &headers,
                &String::from_utf8_lossy(&body),
            );
            classified.error = classified.error.with_provider_context(
                model,
                request_id(&headers),
                attempt,
            );
            Err(classified)
        }
        Ok(Err(error)) => {
            let mut classified = classify_reqwest_error(provider, model, timeout, &error);
            classified.error = classified.error.with_provider_context(model, None, attempt);
            Err(classified)
        }
        Err(_) => Err(ClassifiedProviderError {
            error: LLMError::provider_error(
                provider,
                ProviderErrorKind::Timeout,
                None,
                None,
                format!(
                    "request for model '{model}' timed out waiting for response headers after {timeout:?}"
                ),
            )
            .with_provider_context(model, None, attempt),
            retryable: first_answer.ask_again,
        }),
    }
}

pub fn request_id(headers: &HeaderMap) -> Option<String> {
    [
        "x-request-id",
        "request-id",
        "openai-request-id",
        "anthropic-request-id",
        "x-goog-request-id",
        "x-amzn-requestid",
    ]
    .into_iter()
    .find_map(|name| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .filter(|value| !value.trim().is_empty())
            .map(str::to_owned)
    })
}

pub fn response_attempt_count(response: &Response) -> usize {
    response
        .extensions()
        .get::<AttemptMetadata>()
        .map_or(1, |metadata| metadata.count)
}

pub async fn next_with_idle_timeout<S>(
    stream: &mut S,
    idle_timeout: Duration,
) -> Result<Option<S::Item>, tokio::time::error::Elapsed>
where
    S: Stream + Unpin,
{
    tokio::time::timeout(idle_timeout, stream.next()).await
}

pub async fn read_response_body_with_idle_timeout(
    response: Response,
    provider: &str,
    model: &str,
    idle_timeout: Duration,
) -> Result<Vec<u8>, LLMError> {
    let response_request_id = request_id(response.headers());
    let attempt_count = response_attempt_count(&response);
    let response_status = response.status().as_u16();
    let mut stream = response.bytes_stream();
    let mut body = Vec::new();
    let mut size = ResponseBodyBudget::default();
    loop {
        let next = next_with_idle_timeout(&mut stream, idle_timeout)
            .await
            .map_err(|_| {
                LLMError::provider_error(
                    provider,
                    ProviderErrorKind::Timeout,
                    Some(response_status),
                    None,
                    format!("provider response body was idle for {idle_timeout:?}"),
                )
                .with_provider_context(
                    model,
                    response_request_id.clone(),
                    attempt_count,
                )
            })?;
        let Some(chunk) = next else { break };
        let chunk = chunk.map_err(|error| {
            let mut error = classify_reqwest_error(provider, model, idle_timeout, &error).error;
            if let LLMError::ProviderError(details) = &mut error {
                details.status_code = Some(response_status);
            }
            error.with_provider_context(model, response_request_id.clone(), attempt_count)
        })?;
        if !size.charge(chunk.len()) {
            return Err(LLMError::provider_error(
                provider,
                ProviderErrorKind::InvalidResponse,
                Some(response_status),
                None,
                format!("provider response exceeds {MAX_RESPONSE_BODY_BYTES} bytes"),
            )
            .with_provider_context(model, response_request_id, attempt_count));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

pub fn parse_retry_after(headers: &HeaderMap, now: SystemTime) -> Option<Duration> {
    if let Some(milliseconds) = headers
        .get("retry-after-ms")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok())
    {
        return Some(Duration::from_millis(milliseconds));
    }
    let value = headers.get(reqwest::header::RETRY_AFTER)?.to_str().ok()?;
    if let Ok(seconds) = value.trim().parse::<u64>() {
        return Some(Duration::from_secs(seconds));
    }

    let retry_time = httpdate::parse_http_date(value).ok()?;
    Some(retry_time.duration_since(now).unwrap_or_default())
}

/// The wait before retry `attempt` (zero-based): the provider's
/// `Retry-After` as given, else the backoff shortened by up to half by
/// `jitter` in `[0, 1)`.
///
/// WHY jitter: a chat turn and its delegated workers share one endpoint.
/// Without it they retry an overloaded provider in lockstep (seen live:
/// three agents at 2, 4, 8 and 16 s), arriving together each time.
fn retry_delay(attempt: usize, retry_after: Option<Duration>, jitter: f64) -> Duration {
    let backoff = BACKOFFS[attempt.min(BACKOFFS.len() - 1)];
    retry_after.unwrap_or_else(|| backoff.mul_f64(1.0 - jitter.clamp(0.0, 1.0) / 2.0))
}

/// A fraction in `[0, 1)` that differs between concurrent callers.
///
/// WHY no RNG crate: this spreads retries, nothing depends on its quality,
/// and std's randomly seeded hasher is enough.
fn jitter_fraction() -> f64 {
    use std::hash::{BuildHasher, Hasher};
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u128(
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos(),
    );
    (hasher.finish() >> 11) as f64 / (1u64 << 53) as f64
}

/// Why a request is retried, for the user who waits.
fn retry_message(error: &LLMError) -> String {
    // WHY in full: only the message says which server, and why, and "network
    // error" sent users to check their network when the model server on
    // their own machine was not running (I-105 S2).
    if let LLMError::ProviderError(details) = error
        && details.kind == ProviderErrorKind::Network
    {
        return details.message.clone();
    }
    match error.provider_kind() {
        ProviderErrorKind::Network => "network error",
        ProviderErrorKind::Timeout => "timeout",
        ProviderErrorKind::RateLimit => "rate limited",
        ProviderErrorKind::Server => "server error",
        ProviderErrorKind::NotReady => "provider not ready",
        ProviderErrorKind::Auth => "authentication error",
        ProviderErrorKind::Quota => "quota exhausted",
        ProviderErrorKind::InvalidRequest => "invalid request",
        ProviderErrorKind::InvalidResponse => "invalid response",
    }
    .to_owned()
}

/// The HTTP client every model adapter uses.
///
/// WHY one constructor: the adapters built identical clients; a shared one
/// keeps their connect timeout from drifting apart.
pub fn provider_client() -> anyhow::Result<reqwest::Client> {
    reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .build()
        .map_err(|error| anyhow::anyhow!("failed to create HTTP client: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::http::{MockResponse, spawn_status_server};
    use futures::channel::mpsc;
    use reqwest::StatusCode;
    use reqwest::header::HeaderValue;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn classifies_auth_errors() {
        for status in [StatusCode::UNAUTHORIZED, StatusCode::FORBIDDEN] {
            let classified = classify_http_error("openai", status, &HeaderMap::new(), "bad key");
            assert_eq!(classified.error.provider_kind(), ProviderErrorKind::Auth);
            assert!(!classified.retryable);
        }
    }

    /// A request too large for the model's window is its own error, which
    /// the runtime can continue on a larger window (I-053 S2).
    #[test]
    fn a_context_length_error_is_a_context_overflow() {
        for body in [
            r#"{"error": {"code": "context_length_exceeded", "message": "maximum context length is 8192 tokens"}}"#,
            r#"{"error": {"type": "context_length_exceeded"}}"#,
        ] {
            let classified =
                classify_http_error("openai", StatusCode::BAD_REQUEST, &HeaderMap::new(), body);
            assert!(
                matches!(
                    classified.error,
                    koteli_shared::error::LLMError::ContextOverflow { .. }
                ),
                "{body}: {:?}",
                classified.error
            );
            assert!(!classified.retryable);
        }
        let other = classify_http_error(
            "openai",
            StatusCode::BAD_REQUEST,
            &HeaderMap::new(),
            r#"{"error": {"code": "invalid_request_error"}}"#,
        );
        assert_eq!(
            other.error.provider_kind(),
            ProviderErrorKind::InvalidRequest
        );
    }

    #[test]
    fn classifies_retry_after_rate_limit() {
        let mut headers = HeaderMap::new();
        headers.insert(reqwest::header::RETRY_AFTER, HeaderValue::from_static("10"));

        let classified = classify_http_error(
            "openai",
            StatusCode::TOO_MANY_REQUESTS,
            &headers,
            "slow down",
        );

        assert_eq!(
            classified.error.provider_kind(),
            ProviderErrorKind::RateLimit
        );
        assert_eq!(classified.retry_after(), Some(Duration::from_secs(10)));
        assert!(classified.retryable);
    }

    #[test]
    fn parses_retry_after_milliseconds_seconds_and_date() {
        let mut headers = HeaderMap::new();
        headers.insert("retry-after-ms", HeaderValue::from_static("1500"));
        headers.insert(reqwest::header::RETRY_AFTER, HeaderValue::from_static("10"));
        assert_eq!(
            parse_retry_after(&headers, SystemTime::UNIX_EPOCH),
            Some(Duration::from_millis(1500))
        );

        headers.remove("retry-after-ms");
        assert_eq!(
            parse_retry_after(&headers, SystemTime::UNIX_EPOCH),
            Some(Duration::from_secs(10))
        );

        headers.insert(
            reqwest::header::RETRY_AFTER,
            HeaderValue::from_str(&httpdate::fmt_http_date(
                SystemTime::UNIX_EPOCH + Duration::from_secs(20),
            ))
            .unwrap(),
        );
        assert_eq!(
            parse_retry_after(&headers, SystemTime::UNIX_EPOCH),
            Some(Duration::from_secs(20))
        );
    }

    #[test]
    fn classifies_transient_and_invalid_request_statuses() {
        for status in [
            StatusCode::REQUEST_TIMEOUT,
            StatusCode::CONFLICT,
            StatusCode::TOO_EARLY,
            StatusCode::TOO_MANY_REQUESTS,
        ] {
            let classified = classify_http_error("openai", status, &HeaderMap::new(), "transient");
            assert!(classified.retryable, "{status}");
        }
        for code in 500..=599 {
            let status = StatusCode::from_u16(code).unwrap();
            let classified = classify_http_error("openai", status, &HeaderMap::new(), "transient");
            assert!(classified.retryable, "{status}");
        }

        for status in [StatusCode::BAD_REQUEST, StatusCode::UNPROCESSABLE_ENTITY] {
            let classified = classify_http_error("openai", status, &HeaderMap::new(), "bad");
            assert_eq!(
                classified.error.provider_kind(),
                ProviderErrorKind::InvalidRequest
            );
            assert!(!classified.retryable);
        }
    }

    /// I-105 S3: users were shown the whole JSON body.
    #[test]
    fn a_refusals_message_is_the_providers_words_not_its_json() {
        let long = "x".repeat(2_000);
        let long_json = format!(r#"{{"error":{{"message":"{long}"}}}}"#);
        for (body, expected) in [
            (
                r#"{"error": {"message": "Incorrect API key", "code": "invalid_api_key"}}"#,
                "Incorrect API key",
            ),
            (r#"{"error": "model not found"}"#, "model not found"),
            (r#"{"message": "Unauthorized"}"#, "Unauthorized"),
            (r#"{"detail": "Not Found"}"#, "Not Found"),
            // OpenRouter and its kind: the upstream provider's own words.
            (
                r#"{"error": {"message": "Provider returned error", "metadata": {"raw": "{\"error\":{\"message\":\"image input is not supported\"}}"}}}"#,
                "Provider returned error: image input is not supported",
            ),
            ("  plain\n words ", "plain words"),
            ("<html><body>502 Bad Gateway</body></html>", "a web page"),
            ("", "nothing more"),
            (r#"{"code": 7}"#, r#"{"code": 7}"#),
            (&long_json, &format!("{}…", "x".repeat(400))),
        ] {
            let classified =
                classify_http_error("acme", StatusCode::BAD_REQUEST, &HeaderMap::new(), body);
            let LLMError::ProviderError(details) = classified.error else {
                panic!("{body}");
            };
            assert_eq!(details.message, expected, "{body}");
        }
    }

    #[test]
    fn quota_requires_http_402_or_an_exact_machine_code() {
        let prose = classify_http_error(
            "openai",
            StatusCode::BAD_REQUEST,
            &HeaderMap::new(),
            r#"{"error":{"message":"quota is mentioned in prose","code":"invalid"}}"#,
        );
        assert_eq!(
            prose.error.provider_kind(),
            ProviderErrorKind::InvalidRequest
        );

        let exact = classify_http_error(
            "openai",
            StatusCode::BAD_REQUEST,
            &HeaderMap::new(),
            r#"{"error":{"code":"insufficient_quota"}}"#,
        );
        assert_eq!(exact.error.provider_kind(), ProviderErrorKind::Quota);
    }

    #[test]
    fn machine_stream_errors_retry_only_rate_limit_and_overload() {
        for (code, kind) in [
            ("rate_limit_error", ProviderErrorKind::RateLimit),
            ("overloaded_error", ProviderErrorKind::Server),
        ] {
            let classified = classify_stream_error(
                "test",
                "model",
                Some("request".into()),
                1,
                None,
                &serde_json::json!({"type": code, "message": "busy"}),
            );
            assert_eq!(classified.error.provider_kind(), kind);
            assert!(classified.retryable);
        }

        for code in [
            "insufficient_quota",
            "context_length_exceeded",
            "safety",
            "invalid_request_error",
        ] {
            let classified = classify_stream_error(
                "test",
                "model",
                None,
                1,
                None,
                &serde_json::json!({"code": code, "message": "stop"}),
            );
            assert!(!classified.retryable, "{code}");
        }
    }

    /// T-506: LM Studio's words came through a stream as raw JSON, and the
    /// session could not go on. The first is what it sent, live.
    #[test]
    fn a_refusal_for_length_is_known_by_each_providers_words() {
        let lm_studio = serde_json::json!({"error": {"message": concat!(
            "Engine protocol predict request returned 400: {\"error\":{\"code\":400,\"message\":",
            "\"request (90123 tokens) exceeds the available context size (65536 tokens), try ",
            "increasing it\",\"type\":\"exceed_context_size_error\",\"n_prompt_tokens\":90123,",
            "\"n_ctx\":65536}}"
        )}});
        let of = |message: &str| serde_json::json!({"error": {"message": message}});
        for (body, tokens, limit) in [
            (lm_studio, 90_123, 65_536),
            (
                serde_json::json!({"type": "error", "error": {"type": "invalid_request_error",
                    "message": "prompt is too long: 205000 tokens > 200000 maximum"}}),
                205_000,
                200_000,
            ),
            (
                of(
                    "This model's maximum context length is 32768 tokens. However, you requested \
                    33192 tokens (25000 in the messages, 8192 in the completion).",
                ),
                33_192,
                32_768,
            ),
            (
                of(
                    "The input token count (1050000) exceeds the maximum number of tokens allowed \
                    (1048576).",
                ),
                1_050_000,
                1_048_576,
            ),
            (of("the prompt is too long"), 0, 0),
        ] {
            let streamed = classify_stream_error("test", "model", None, 1, None, &body);
            let answered = classify_http_error(
                "test",
                StatusCode::BAD_REQUEST,
                &HeaderMap::new(),
                &body.to_string(),
            );
            for classified in [streamed, answered] {
                let koteli_shared::error::LLMError::ContextOverflow {
                    tokens: counted,
                    limit: window,
                } = classified.error
                else {
                    panic!("{body}: {:?}", classified.error);
                };
                assert_eq!((counted, window), (tokens, limit), "{body}");
                assert!(!classified.retryable);
            }
        }
        // The same words about a rate are no window.
        let busy = classify_http_error(
            "test",
            StatusCode::TOO_MANY_REQUESTS,
            &HeaderMap::new(),
            r#"{"error":{"message":"input token count per minute exceeded"}}"#,
        );
        assert_eq!(busy.error.provider_kind(), ProviderErrorKind::RateLimit);
    }

    #[test]
    fn retry_headers_override_default_backoff() {
        assert_eq!(
            retry_delay(0, Some(Duration::from_secs(2)), 0.9),
            Duration::from_secs(2)
        );
        assert_eq!(
            retry_delay(2, Some(Duration::from_millis(10)), 0.9),
            Duration::from_millis(10)
        );
        assert_eq!(retry_delay(2, None, 0.0), Duration::from_secs(8));
        assert_eq!(retry_delay(2, None, 0.5), Duration::from_secs(6));
    }

    #[test]
    fn jitter_spreads_backoff_over_its_upper_half() {
        let fractions: Vec<f64> = (0..64).map(|_| jitter_fraction()).collect();
        assert!(
            fractions
                .iter()
                .all(|fraction| (0.0..1.0).contains(fraction))
        );
        assert!(
            fractions.windows(2).any(|pair| pair[0] != pair[1]),
            "concurrent callers must not share one delay"
        );
        let shortest = retry_delay(0, None, 0.999_999);
        assert!(shortest >= Duration::from_secs(1) && shortest < Duration::from_millis(1_001));
    }

    #[test]
    fn response_body_budget_accepts_limit_and_rejects_next_byte() {
        let mut budget = ResponseBodyBudget::default();

        assert!(budget.charge(MAX_RESPONSE_BODY_BYTES));
        assert!(!budget.charge(1));
    }

    #[tokio::test]
    async fn send_retries_transient_failures_then_succeeds() {
        let (url, attempts) = spawn_status_server(vec![
            MockResponse::new(500, "", "server error"),
            MockResponse::new(200, "", "{\"ok\":true}"),
        ])
        .await;
        let client = reqwest::Client::new();

        let resp = run_http_with_retries(&client, &url, Duration::from_secs(1))
            .await
            .expect("request should eventually succeed");

        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(attempts.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn send_does_not_exceed_sleep_budget_for_retry_after() {
        let (url, attempts) = spawn_status_server(vec![MockResponse::new(
            429,
            "Retry-After: 121\r\n",
            "rate limited",
        )])
        .await;
        let client = reqwest::Client::new();

        let err = run_http_with_retries(&client, &url, Duration::from_secs(1))
            .await
            .expect_err("retry-after beyond the budget should return immediately");

        assert_eq!(err.provider_kind(), ProviderErrorKind::RateLimit);
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn exhausted_retries_report_attempts_and_request_id() {
        let attempts = Arc::new(AtomicUsize::new(0));
        let operation_attempts = attempts.clone();
        let error = run_with_retries::<(), _, _>(
            "openai",
            "test-model",
            RetryPolicy::default(),
            None,
            move |attempt, _attempt_tx| {
                operation_attempts.fetch_add(1, Ordering::SeqCst);
                async move {
                    let mut classified = classify_http_error(
                        "openai",
                        StatusCode::INTERNAL_SERVER_ERROR,
                        &HeaderMap::new(),
                        "failed",
                    );
                    classified.error = classified.error.with_provider_context(
                        "test-model",
                        Some("request-final".into()),
                        attempt,
                    );
                    Err(classified)
                }
            },
        )
        .await
        .unwrap_err();

        assert_eq!(error.attempt_count(), MAX_ATTEMPTS);
        assert_eq!(error.status_code(), Some(500));
        assert_eq!(error.request_id(), Some("request-final"));
        assert_eq!(attempts.load(Ordering::SeqCst), MAX_ATTEMPTS);
    }

    #[tokio::test]
    async fn connection_failures_are_retried_and_typed() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            for _ in 0..MAX_ATTEMPTS {
                let (socket, _) = listener.accept().await.unwrap();
                drop(socket);
            }
        });
        let client = reqwest::Client::new();

        let url = format!("http://{address}/test");
        let error = run_http_with_retries(&client, &url, Duration::from_secs(1))
            .await
            .unwrap_err();

        assert_eq!(error.provider_kind(), ProviderErrorKind::Network);
        assert_eq!(error.attempt_count(), MAX_ATTEMPTS);
    }

    /// I-105 S2: a model server that is not running was retried for
    /// minutes as "network error", its address only in the last line. The
    /// address is all of the URL that is shown: a query can hold a key.
    #[tokio::test(start_paused = true)]
    async fn a_retry_names_the_server_that_cannot_be_reached_and_why() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let client = reqwest::Client::new();
        let url = format!("http://user:secret@{address}/v1/chat?key=secret");
        let (stream_tx, mut stream_rx) = channel(koteli_core::chat::CHAT_STREAM_CHANNEL_CAPACITY);

        let error =
            run_with_retries(
                "test",
                "model",
                RetryPolicy {
                    max_attempts: 2,
                    ..RetryPolicy::default()
                },
                Some(&stream_tx),
                |attempt, _| {
                    let request = client.get(&url);
                    async move {
                        send_once("test", "model", Duration::from_secs(5), attempt, request).await
                    }
                },
            )
            .await
            .unwrap_err();

        let retry = stream_rx.recv().await.unwrap().retry.unwrap();
        assert_eq!(retry.kind, ProviderErrorKind::Network);
        assert!(
            retry
                .message
                .starts_with(&format!("cannot reach http://{address} (")),
            "{}",
            retry.message
        );
        assert!(
            retry.message.to_lowercase().contains("refused"),
            "{}",
            retry.message
        );
        for text in [retry.message, error.to_string()] {
            assert!(!text.contains("secret"), "{text}");
        }
    }

    #[tokio::test]
    async fn interrupted_success_body_is_retried() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let attempts = Arc::new(AtomicUsize::new(0));
        let server_attempts = attempts.clone();
        tokio::spawn(async move {
            for attempt in 0..2 {
                let (mut socket, _) = listener.accept().await.unwrap();
                server_attempts.fetch_add(1, Ordering::SeqCst);
                let mut request = [0_u8; 1024];
                let _ = socket.read(&mut request).await;
                let response = if attempt == 0 {
                    "HTTP/1.1 200 OK\r\nContent-Length: 20\r\nConnection: close\r\n\r\nshort"
                        .to_string()
                } else {
                    "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"
                        .to_string()
                };
                socket.write_all(response.as_bytes()).await.unwrap();
            }
        });
        let client = reqwest::Client::new();
        let url = format!("http://{address}/test");

        let body = run_with_retries(
            "test",
            "model",
            RetryPolicy::default(),
            None,
            |attempt, _attempt_tx| {
                let client = &client;
                let url = &url;
                async move {
                    let response = send_once(
                        "test",
                        "model",
                        Duration::from_secs(1),
                        attempt,
                        client.get(url),
                    )
                    .await?;
                    read_response_body_with_idle_timeout(
                        response,
                        "test",
                        "model",
                        Duration::from_secs(1),
                    )
                    .await
                    .map_err(classify_llm_error)
                }
            },
        )
        .await
        .unwrap();

        assert_eq!(body, b"ok");
        assert_eq!(attempts.load(Ordering::SeqCst), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_short_policy_stops_after_its_attempts_and_its_sleep_budget() {
        let short = RetryPolicy {
            max_attempts: 2,
            sleep_budget: Duration::from_secs(5),
        };
        let failing = |retry_after: Option<u64>, attempts: Arc<AtomicUsize>| {
            move |_attempt, _attempt_tx| {
                attempts.fetch_add(1, Ordering::SeqCst);
                let mut headers = HeaderMap::new();
                if let Some(seconds) = retry_after {
                    headers.insert("retry-after", seconds.to_string().parse().unwrap());
                }
                async move {
                    Err::<(), _>(classify_http_error(
                        "test",
                        StatusCode::SERVICE_UNAVAILABLE,
                        &headers,
                        "down",
                    ))
                }
            }
        };

        let attempts = Arc::new(AtomicUsize::new(0));
        let error = run_with_retries(
            "test",
            "model",
            short,
            None,
            failing(None, attempts.clone()),
        )
        .await
        .unwrap_err();
        assert_eq!(attempts.load(Ordering::SeqCst), 2);
        assert_eq!(error.attempt_count(), 2);

        let attempts = Arc::new(AtomicUsize::new(0));
        run_with_retries(
            "test",
            "model",
            short,
            None,
            failing(Some(30), attempts.clone()),
        )
        .await
        .unwrap_err();
        assert_eq!(
            attempts.load(Ordering::SeqCst),
            1,
            "a Retry-After past the budget is not waited out"
        );

        let attempts = Arc::new(AtomicUsize::new(0));
        let none = RetryPolicy {
            max_attempts: 0,
            sleep_budget: Duration::ZERO,
        };
        run_with_retries("test", "model", none, None, failing(None, attempts.clone()))
            .await
            .unwrap_err();
        assert_eq!(
            attempts.load(Ordering::SeqCst),
            1,
            "every call is tried once"
        );
        assert_eq!(RetryPolicy::default().max_attempts, MAX_ATTEMPTS);
    }

    #[tokio::test(start_paused = true)]
    async fn cumulative_retry_after_budget_stops_before_oversleeping() {
        let attempts = Arc::new(AtomicUsize::new(0));
        let operation_attempts = attempts.clone();
        let error = run_with_retries::<(), _, _>(
            "test",
            "model",
            RetryPolicy::default(),
            None,
            move |attempt, _attempt_tx| {
                operation_attempts.fetch_add(1, Ordering::SeqCst);
                async move {
                    let retry_after = if attempt == 1 {
                        Duration::from_secs(100)
                    } else {
                        Duration::from_secs(30)
                    };
                    Err(ClassifiedProviderError::retryable(
                        LLMError::provider_error(
                            "test",
                            ProviderErrorKind::RateLimit,
                            Some(429),
                            Some(retry_after),
                            "busy",
                        ),
                    ))
                }
            },
        )
        .await
        .unwrap_err();

        assert_eq!(attempts.load(Ordering::SeqCst), 2);
        assert_eq!(error.attempt_count(), 2);
        assert_eq!(error.retry_after(), Some(Duration::from_secs(30)));
    }

    #[tokio::test(start_paused = true)]
    async fn retry_status_marks_forwarded_partial_output_for_reset() {
        let (stream_tx, mut stream_rx) =
            tokio::sync::mpsc::channel(koteli_core::chat::CHAT_STREAM_CHANNEL_CAPACITY);
        let result = run_with_retries(
            "test",
            "model",
            RetryPolicy::default(),
            Some(&stream_tx),
            |attempt, attempt_tx| async move {
                if attempt == 1 {
                    attempt_tx
                        .send(ChatStreamDelta::content("partial"))
                        .await
                        .unwrap();
                    return Err(ClassifiedProviderError::retryable(
                        LLMError::provider_error(
                            "test",
                            ProviderErrorKind::Network,
                            None,
                            None,
                            "dropped",
                        ),
                    ));
                }
                Ok("replacement")
            },
        )
        .await
        .unwrap();

        assert_eq!(result, "replacement");
        assert_eq!(
            stream_rx.recv().await,
            Some(ChatStreamDelta::content("partial"))
        );
        let retry = stream_rx.recv().await.unwrap().retry.unwrap();
        assert_eq!(retry.attempt, 2);
        assert!(
            (1_000..=2_000).contains(&retry.delay_ms),
            "{}",
            retry.delay_ms
        );
        assert!(retry.reset_partial);
    }

    #[tokio::test]
    async fn stream_timeout_measures_idle_time_not_total_thinking_time() {
        let idle = Duration::from_millis(100);
        let (sender, mut chunks) = mpsc::unbounded();
        tokio::spawn(async move {
            for chunk in ["reasoning", "context", "tool", "result"] {
                tokio::time::sleep(Duration::from_millis(40)).await;
                sender.unbounded_send(chunk).unwrap();
            }
        });
        let started = std::time::Instant::now();
        let mut received = Vec::new();

        while let Some(chunk) = next_with_idle_timeout(&mut chunks, idle).await.unwrap() {
            received.push(chunk);
        }

        assert!(started.elapsed() > idle);
        assert_eq!(received, ["reasoning", "context", "tool", "result"]);
    }

    #[tokio::test]
    async fn stream_timeout_fires_when_no_chunk_arrives() {
        let (_sender, mut chunks) = mpsc::unbounded::<&str>();
        assert!(
            next_with_idle_timeout(&mut chunks, Duration::from_millis(10))
                .await
                .is_err()
        );
    }

    async fn run_http_with_retries(
        client: &reqwest::Client,
        url: &str,
        timeout: Duration,
    ) -> Result<Response, LLMError> {
        run_http_with_policy(client, url, timeout, RetryPolicy::default()).await
    }

    async fn run_http_with_policy(
        client: &reqwest::Client,
        url: &str,
        timeout: Duration,
        retries: RetryPolicy,
    ) -> Result<Response, LLMError> {
        run_with_retries_and_sleep(
            "openai",
            "test-model",
            retries,
            None,
            |attempt, _attempt_tx| async move {
                send_once("openai", "test-model", timeout, attempt, client.post(url)).await
            },
            |_| std::future::ready(()),
        )
        .await
    }
}
