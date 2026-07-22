use std::future::Future;
use std::time::{Duration, SystemTime};

use futures::{Stream, StreamExt};
use kxai_shared::error::{LLMError, ProviderErrorKind};
use kxai_shared::protocol::{ChatRetryStatus, ChatStreamDelta};
use reqwest::header::HeaderMap;
use reqwest::{RequestBuilder, Response, StatusCode};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

pub const MAX_ATTEMPTS: usize = 6;
pub const STREAM_IDLE_TIMEOUT: Duration = Duration::from_secs(120);

const RETRY_SLEEP_BUDGET: Duration = Duration::from_secs(120);
const MAX_RESPONSE_BODY_BYTES: usize = 32 * 1024 * 1024;
const BACKOFFS: [Duration; MAX_ATTEMPTS - 1] = [
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
    Duration::from_secs(16),
    Duration::from_secs(30),
];

#[derive(Debug, Clone)]
pub struct ClassifiedProviderError {
    pub error: LLMError,
    pub retryable: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct AttemptMetadata {
    pub count: usize,
}

impl ClassifiedProviderError {
    pub fn retryable(error: LLMError) -> Self {
        Self {
            error,
            retryable: true,
        }
    }

    pub fn terminal(error: LLMError) -> Self {
        Self {
            error,
            retryable: false,
        }
    }

    pub fn retry_after(&self) -> Option<Duration> {
        self.error.retry_after()
    }
}

pub async fn run_with_retries<T, F, Fut>(
    provider: &str,
    model: &str,
    stream_tx: Option<&UnboundedSender<ChatStreamDelta>>,
    mut operation: F,
) -> Result<T, LLMError>
where
    F: FnMut(usize, UnboundedSender<ChatStreamDelta>) -> Fut,
    Fut: Future<Output = Result<T, ClassifiedProviderError>>,
{
    let mut slept = Duration::ZERO;
    for attempt in 1..=MAX_ATTEMPTS {
        let (attempt_tx, mut attempt_rx) = unbounded_channel();
        let request = operation(attempt, attempt_tx);
        tokio::pin!(request);
        let mut emitted_partial = false;
        let result = loop {
            tokio::select! {
                result = &mut request => {
                    while let Ok(delta) = attempt_rx.try_recv() {
                        emitted_partial |= !delta.reasoning.is_empty() || !delta.content.is_empty();
                        if let Some(stream_tx) = stream_tx {
                            let _ = stream_tx.send(delta);
                        }
                    }
                    break result;
                }
                Some(delta) = attempt_rx.recv() => {
                    emitted_partial |= !delta.reasoning.is_empty() || !delta.content.is_empty();
                    if let Some(stream_tx) = stream_tx {
                        let _ = stream_tx.send(delta);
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
        if !classified.retryable || attempt == MAX_ATTEMPTS {
            return Err(classified.error);
        }

        let delay = retry_delay(attempt - 1, classified.retry_after());
        if slept.saturating_add(delay) > RETRY_SLEEP_BUDGET {
            return Err(classified.error);
        }
        slept += delay;
        let status = ChatRetryStatus {
            attempt: attempt + 1,
            max_attempts: MAX_ATTEMPTS,
            delay_ms: delay.as_millis().try_into().unwrap_or(u64::MAX),
            kind: classified.error.provider_kind(),
            message: retry_message(classified.error.provider_kind()).into(),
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
            let _ = stream_tx.send(ChatStreamDelta::retry(status));
        }
        tokio::time::sleep(delay).await;
    }

    unreachable!("retry loop returns on success or the final attempt")
}

pub async fn send_once(
    provider: &str,
    model: &str,
    timeout: Duration,
    attempt: usize,
    request: RequestBuilder,
) -> Result<Response, ClassifiedProviderError> {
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
        Err(_) => Err(ClassifiedProviderError::retryable(
            LLMError::provider_error(
                provider,
                ProviderErrorKind::Timeout,
                None,
                None,
                format!(
                    "request for model '{model}' timed out waiting for response headers after {timeout:?}"
                ),
            )
            .with_provider_context(model, None, attempt),
        )),
    }
}

pub fn classify_reqwest_error(
    provider: &str,
    model: &str,
    timeout: Duration,
    error: &reqwest::Error,
) -> ClassifiedProviderError {
    if error.is_timeout() {
        return ClassifiedProviderError {
            error: LLMError::provider_error(
                provider,
                ProviderErrorKind::Timeout,
                None,
                None,
                format!("request for model '{model}' timed out after {timeout:?}: {error}"),
            ),
            retryable: true,
        };
    }

    if error.is_connect() {
        return ClassifiedProviderError {
            error: LLMError::provider_error(
                provider,
                ProviderErrorKind::Network,
                None,
                None,
                format!("connection failed: {error}"),
            ),
            retryable: true,
        };
    }

    if error.is_body() {
        return ClassifiedProviderError {
            error: LLMError::provider_error(
                provider,
                ProviderErrorKind::Network,
                None,
                None,
                format!("response body error: {error}"),
            ),
            retryable: true,
        };
    }

    if error.is_decode() {
        return ClassifiedProviderError {
            error: LLMError::provider_error(
                provider,
                ProviderErrorKind::Network,
                None,
                None,
                format!("failed to decode response: {error}"),
            ),
            retryable: true,
        };
    }

    let kind = if error.is_builder() || error.is_redirect() {
        ProviderErrorKind::InvalidRequest
    } else {
        ProviderErrorKind::Network
    };

    ClassifiedProviderError {
        error: LLMError::provider_error(provider, kind, None, None, error.to_string()),
        retryable: matches!(kind, ProviderErrorKind::Network),
    }
}

pub fn classify_http_error(
    provider: &str,
    status: StatusCode,
    headers: &HeaderMap,
    body: &str,
) -> ClassifiedProviderError {
    let retry_after = parse_retry_after(headers, SystemTime::now());
    let status_code = status.as_u16();
    let body_text = body.trim();
    let message = if body_text.is_empty() {
        format!("HTTP {status_code}")
    } else {
        body_text.to_string()
    };
    let machine = serde_json::from_str(body_text)
        .ok()
        .and_then(|value| machine_error_classification(&value));
    let (kind, retryable) = machine.unwrap_or_else(|| {
        let kind = if status_code == 402 || has_quota_code(body_text) {
            ProviderErrorKind::Quota
        } else {
            match status_code {
                400 | 404 | 422 => ProviderErrorKind::InvalidRequest,
                401 | 403 => ProviderErrorKind::Auth,
                408 => ProviderErrorKind::Timeout,
                409 | 425 => ProviderErrorKind::NotReady,
                429 => ProviderErrorKind::RateLimit,
                500..=599 => ProviderErrorKind::Server,
                405..=499 => ProviderErrorKind::InvalidRequest,
                _ => ProviderErrorKind::Server,
            }
        };
        let retryable = matches!(status_code, 408 | 409 | 425 | 429) || status.is_server_error();
        (kind, retryable)
    });

    ClassifiedProviderError {
        error: LLMError::provider_error(provider, kind, Some(status_code), retry_after, message),
        retryable,
    }
}

pub fn classify_stream_error(
    provider: &str,
    model: &str,
    request_id: Option<String>,
    attempt: usize,
    retry_after: Option<Duration>,
    value: &serde_json::Value,
) -> ClassifiedProviderError {
    let message = value
        .pointer("/error/message")
        .or_else(|| value.get("message"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| value.to_string());
    let (kind, retryable) =
        machine_error_classification(value).unwrap_or((ProviderErrorKind::InvalidResponse, false));
    ClassifiedProviderError {
        error: LLMError::provider_error(provider, kind, None, retry_after, message)
            .with_provider_context(model, request_id, attempt),
        retryable,
    }
}

pub fn classify_llm_error(error: LLMError) -> ClassifiedProviderError {
    let retryable = matches!(
        error.provider_kind(),
        ProviderErrorKind::Network
            | ProviderErrorKind::Timeout
            | ProviderErrorKind::RateLimit
            | ProviderErrorKind::Server
            | ProviderErrorKind::NotReady
    );
    ClassifiedProviderError { error, retryable }
}

fn machine_error_classification(value: &serde_json::Value) -> Option<(ProviderErrorKind, bool)> {
    let error = value.get("error").unwrap_or(value);
    let code = ["code", "type", "status"]
        .into_iter()
        .find_map(|key| error.get(key).and_then(serde_json::Value::as_str))?
        .to_ascii_lowercase();
    let classification = match code.as_str() {
        "insufficient_quota"
        | "quota_exceeded"
        | "billing_hard_limit_reached"
        | "billing_not_active" => (ProviderErrorKind::Quota, false),
        "authentication_error" | "permission_error" | "unauthorized" => {
            (ProviderErrorKind::Auth, false)
        }
        "context_length_exceeded"
        | "token_limit"
        | "max_tokens"
        | "invalid_request"
        | "invalid_request_error"
        | "bad_request" => (ProviderErrorKind::InvalidRequest, false),
        "content_filter" | "safety" | "refusal" | "recitation" | "prohibited_content" => {
            (ProviderErrorKind::InvalidResponse, false)
        }
        "rate_limit"
        | "rate_limit_error"
        | "rate_limit_exceeded"
        | "too_many_requests"
        | "resource_exhausted" => (ProviderErrorKind::RateLimit, true),
        "overloaded"
        | "overloaded_error"
        | "server_error"
        | "internal_error"
        | "service_unavailable"
        | "temporarily_unavailable"
        | "unavailable" => (ProviderErrorKind::Server, true),
        _ => return None,
    };
    Some(classification)
}

fn has_quota_code(body: &str) -> bool {
    const QUOTA_CODES: &[&str] = &[
        "insufficient_quota",
        "quota_exceeded",
        "billing_hard_limit_reached",
        "billing_not_active",
    ];
    let Ok(value) = serde_json::from_str::<serde_json::Value>(body) else {
        return false;
    };
    let code = value
        .pointer("/error/code")
        .or_else(|| value.get("code"))
        .and_then(serde_json::Value::as_str);
    code.is_some_and(|code| QUOTA_CODES.contains(&code))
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
        if body.len().saturating_add(chunk.len()) > MAX_RESPONSE_BODY_BYTES {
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

fn retry_delay(attempt: usize, retry_after: Option<Duration>) -> Duration {
    let backoff = BACKOFFS[attempt.min(BACKOFFS.len() - 1)];
    retry_after.unwrap_or(backoff)
}

fn retry_message(kind: ProviderErrorKind) -> &'static str {
    match kind {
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::channel::mpsc;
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

    #[test]
    fn retry_headers_override_default_backoff() {
        assert_eq!(
            retry_delay(0, Some(Duration::from_secs(2))),
            Duration::from_secs(2)
        );
        assert_eq!(
            retry_delay(2, Some(Duration::from_millis(10))),
            Duration::from_millis(10)
        );
        assert_eq!(retry_delay(2, None), Duration::from_secs(8));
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

    #[tokio::test(start_paused = true)]
    async fn connection_failures_are_retried_and_typed() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let client = reqwest::Client::new();

        let url = format!("http://{address}/test");
        let error = run_http_with_retries(&client, &url, Duration::from_millis(100))
            .await
            .unwrap_err();

        assert_eq!(error.provider_kind(), ProviderErrorKind::Network);
        assert_eq!(error.attempt_count(), MAX_ATTEMPTS);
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

        let body = run_with_retries("test", "model", None, |attempt, _attempt_tx| {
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
        })
        .await
        .unwrap();

        assert_eq!(body, b"ok");
        assert_eq!(attempts.load(Ordering::SeqCst), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn cumulative_retry_after_budget_stops_before_oversleeping() {
        let attempts = Arc::new(AtomicUsize::new(0));
        let operation_attempts = attempts.clone();
        let error =
            run_with_retries::<(), _, _>("test", "model", None, move |attempt, _attempt_tx| {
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
            })
            .await
            .unwrap_err();

        assert_eq!(attempts.load(Ordering::SeqCst), 2);
        assert_eq!(error.attempt_count(), 2);
        assert_eq!(error.retry_after(), Some(Duration::from_secs(30)));
    }

    #[tokio::test(start_paused = true)]
    async fn retry_status_marks_forwarded_partial_output_for_reset() {
        let (stream_tx, mut stream_rx) = tokio::sync::mpsc::unbounded_channel();
        let result = run_with_retries(
            "test",
            "model",
            Some(&stream_tx),
            |attempt, attempt_tx| async move {
                if attempt == 1 {
                    attempt_tx
                        .send(ChatStreamDelta::content("partial"))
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
        assert_eq!(retry.delay_ms, 2_000);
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

    #[derive(Clone)]
    struct MockResponse {
        status: u16,
        extra_headers: &'static str,
        body: &'static str,
    }

    impl MockResponse {
        fn new(status: u16, extra_headers: &'static str, body: &'static str) -> Self {
            Self {
                status,
                extra_headers,
                body,
            }
        }
    }

    async fn run_http_with_retries(
        client: &reqwest::Client,
        url: &str,
        timeout: Duration,
    ) -> Result<Response, LLMError> {
        run_with_retries(
            "openai",
            "test-model",
            None,
            |attempt, _attempt_tx| async move {
                send_once("openai", "test-model", timeout, attempt, client.post(url)).await
            },
        )
        .await
    }

    async fn spawn_status_server(responses: Vec<MockResponse>) -> (String, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let attempts = Arc::new(AtomicUsize::new(0));
        let server_attempts = attempts.clone();

        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let attempt = server_attempts.fetch_add(1, Ordering::SeqCst);
                let response = responses
                    .get(attempt)
                    .or_else(|| responses.last())
                    .expect("at least one response")
                    .clone();

                let mut buffer = [0_u8; 1024];
                let _ = socket.read(&mut buffer).await;
                let reply = format!(
                    "HTTP/1.1 {} test\r\n{}Content-Length: {}\r\nConnection: close\r\n\r\n{}",
                    response.status,
                    response.extra_headers,
                    response.body.len(),
                    response.body
                );
                let _ = socket.write_all(reply.as_bytes()).await;

                if attempt + 1 >= responses.len() {
                    break;
                }
            }
        });

        (format!("http://{addr}/test"), attempts)
    }
}
