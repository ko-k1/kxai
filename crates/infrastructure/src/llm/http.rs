use std::time::{Duration, SystemTime};

use futures::{Stream, StreamExt};
use kxai_shared::error::{LLMError, ProviderErrorKind};
use reqwest::header::HeaderMap;
use reqwest::{RequestBuilder, Response, StatusCode};

pub const MAX_ATTEMPTS: usize = 4;
pub const STREAM_IDLE_TIMEOUT: Duration = Duration::from_secs(120);

const RETRY_AFTER_SLEEP_LIMIT: Duration = Duration::from_secs(30);
const MAX_RESPONSE_BODY_BYTES: usize = 32 * 1024 * 1024;
const BACKOFFS: [Duration; MAX_ATTEMPTS - 1] = [
    Duration::from_millis(500),
    Duration::from_secs(1),
    Duration::from_secs(2),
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
    pub fn retry_after(&self) -> Option<Duration> {
        self.error.retry_after()
    }
}

pub async fn send_with_retries<F>(
    provider: &str,
    model: &str,
    timeout: Duration,
    mut build_request: F,
) -> Result<Response, LLMError>
where
    F: FnMut() -> RequestBuilder,
{
    for attempt in 0..MAX_ATTEMPTS {
        let sent = tokio::time::timeout(timeout, build_request().send()).await;
        match sent {
            Ok(Ok(mut resp)) if resp.status().is_success() => {
                resp.extensions_mut()
                    .insert(AttemptMetadata { count: attempt + 1 });
                return Ok(resp);
            }
            Ok(Ok(mut resp)) => {
                let status = resp.status();
                let headers = resp.headers().clone();
                resp.extensions_mut()
                    .insert(AttemptMetadata { count: attempt + 1 });
                let body = read_response_body_with_idle_timeout(
                    resp,
                    provider,
                    model,
                    STREAM_IDLE_TIMEOUT,
                )
                .await
                .map(|body| String::from_utf8_lossy(&body).into_owned())
                .unwrap_or_else(|error| format!("failed to read error response: {error}"));
                let mut classified = classify_http_error(provider, status, &headers, &body);
                classified.error = classified.error.with_provider_context(
                    model,
                    request_id(&headers),
                    attempt + 1,
                );
                if should_retry(&classified, attempt) {
                    let delay = retry_delay(attempt, classified.retry_after());
                    tracing::warn!(
                        provider,
                        model,
                        attempt = attempt + 1,
                        status = status.as_u16(),
                        request_id = classified.error.request_id(),
                        retry_ms = delay.as_millis(),
                        "retrying provider request"
                    );
                    tokio::time::sleep(delay).await;
                    continue;
                }
                return Err(classified.error);
            }
            Ok(Err(error)) => {
                let mut classified = classify_reqwest_error(provider, model, timeout, &error);
                classified.error = classified
                    .error
                    .with_provider_context(model, None, attempt + 1);
                if should_retry(&classified, attempt) {
                    let delay = retry_delay(attempt, None);
                    tracing::warn!(
                        provider,
                        model,
                        attempt = attempt + 1,
                        retry_ms = delay.as_millis(),
                        "retrying provider connection"
                    );
                    tokio::time::sleep(delay).await;
                    continue;
                }
                return Err(classified.error);
            }
            Err(_) => {
                let classified = ClassifiedProviderError {
                    error: LLMError::provider_error(
                        provider,
                        ProviderErrorKind::Timeout,
                        None,
                        None,
                        format!("request for model '{model}' timed out waiting for response headers after {timeout:?}"),
                    )
                    .with_provider_context(model, None, attempt + 1),
                    retryable: true,
                };
                if should_retry(&classified, attempt) {
                    let delay = retry_delay(attempt, None);
                    tracing::warn!(
                        provider,
                        model,
                        attempt = attempt + 1,
                        retry_ms = delay.as_millis(),
                        "retrying provider header timeout"
                    );
                    tokio::time::sleep(delay).await;
                    continue;
                }
                return Err(classified.error);
            }
        }
    }

    unreachable!("retry loop returns on success or the final attempt")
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

    if error.is_decode() {
        return ClassifiedProviderError {
            error: LLMError::provider_error(
                provider,
                ProviderErrorKind::InvalidResponse,
                None,
                None,
                format!("failed to decode response: {error}"),
            ),
            retryable: false,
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

    let retryable = (matches!(status_code, 408 | 409 | 425 | 429) || status.is_server_error())
        && kind != ProviderErrorKind::Quota;

    ClassifiedProviderError {
        error: LLMError::provider_error(provider, kind, Some(status_code), retry_after, message),
        retryable,
    }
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
    let mut stream = response.bytes_stream();
    let mut body = Vec::new();
    loop {
        let next = next_with_idle_timeout(&mut stream, idle_timeout)
            .await
            .map_err(|_| {
                LLMError::provider_error(
                    provider,
                    ProviderErrorKind::Timeout,
                    None,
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
            classify_reqwest_error(provider, model, idle_timeout, &error)
                .error
                .with_provider_context(model, response_request_id.clone(), attempt_count)
        })?;
        if body.len().saturating_add(chunk.len()) > MAX_RESPONSE_BODY_BYTES {
            return Err(LLMError::provider_error(
                provider,
                ProviderErrorKind::InvalidResponse,
                None,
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
    let value = headers.get(reqwest::header::RETRY_AFTER)?.to_str().ok()?;
    if let Ok(seconds) = value.trim().parse::<u64>() {
        return Some(Duration::from_secs(seconds));
    }

    let retry_time = httpdate::parse_http_date(value).ok()?;
    Some(retry_time.duration_since(now).unwrap_or_default())
}

fn should_retry(classified: &ClassifiedProviderError, attempt: usize) -> bool {
    if attempt + 1 >= MAX_ATTEMPTS || !classified.retryable {
        return false;
    }

    !matches!(
        classified.retry_after(),
        Some(delay) if delay > RETRY_AFTER_SLEEP_LIMIT
    )
}

fn retry_delay(attempt: usize, retry_after: Option<Duration>) -> Duration {
    let backoff = BACKOFFS[attempt.min(BACKOFFS.len() - 1)];
    retry_after.map_or(backoff, |delay| delay.max(backoff))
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
    fn long_retry_after_does_not_retry() {
        let mut headers = HeaderMap::new();
        headers.insert(reqwest::header::RETRY_AFTER, HeaderValue::from_static("31"));

        let classified = classify_http_error(
            "openai",
            StatusCode::TOO_MANY_REQUESTS,
            &headers,
            "slow down",
        );

        assert!(!should_retry(&classified, 0));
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
    fn retry_after_never_shortens_backoff() {
        assert_eq!(
            retry_delay(0, Some(Duration::from_secs(2))),
            Duration::from_secs(2)
        );
        assert_eq!(
            retry_delay(2, Some(Duration::from_millis(10))),
            Duration::from_secs(2)
        );
    }

    #[tokio::test]
    async fn send_retries_transient_failures_then_succeeds() {
        let (url, attempts) = spawn_status_server(vec![
            MockResponse::new(500, "", "server error"),
            MockResponse::new(502, "", "bad gateway"),
            MockResponse::new(503, "", "unavailable"),
            MockResponse::new(200, "", "{\"ok\":true}"),
        ])
        .await;
        let client = reqwest::Client::new();

        let resp = send_with_retries("openai", "test-model", Duration::from_secs(1), || {
            client.post(&url)
        })
        .await
        .expect("request should eventually succeed");

        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(attempts.load(Ordering::SeqCst), MAX_ATTEMPTS);
    }

    #[tokio::test]
    async fn send_does_not_retry_long_retry_after() {
        let (url, attempts) = spawn_status_server(vec![MockResponse::new(
            429,
            "Retry-After: 31\r\n",
            "rate limited",
        )])
        .await;
        let client = reqwest::Client::new();

        let err = send_with_retries("openai", "test-model", Duration::from_secs(1), || {
            client.post(&url)
        })
        .await
        .expect_err("long retry-after should return immediately");

        assert_eq!(err.provider_kind(), ProviderErrorKind::RateLimit);
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn exhausted_retries_report_attempts_and_request_id() {
        let responses = (0..MAX_ATTEMPTS)
            .map(|_| MockResponse::new(500, "x-request-id: request-final\r\n", "failed"))
            .collect();
        let (url, attempts) = spawn_status_server(responses).await;
        let client = reqwest::Client::new();

        let error = send_with_retries("openai", "test-model", Duration::from_secs(1), || {
            client.post(&url)
        })
        .await
        .unwrap_err();

        assert_eq!(error.attempt_count(), MAX_ATTEMPTS);
        assert_eq!(error.request_id(), Some("request-final"));
        assert_eq!(attempts.load(Ordering::SeqCst), MAX_ATTEMPTS);
    }

    #[tokio::test]
    async fn connection_failures_are_retried_and_typed() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let client = reqwest::Client::new();

        let error = send_with_retries("openai", "test-model", Duration::from_millis(100), || {
            client.post(format!("http://{address}/test"))
        })
        .await
        .unwrap_err();

        assert_eq!(error.provider_kind(), ProviderErrorKind::Network);
        assert_eq!(error.attempt_count(), MAX_ATTEMPTS);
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
