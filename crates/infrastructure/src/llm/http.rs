use std::time::{Duration, SystemTime};

use kxai_shared::error::{LLMError, ProviderErrorKind};
use reqwest::header::HeaderMap;
use reqwest::{RequestBuilder, Response, StatusCode};

pub const MAX_ATTEMPTS: usize = 4;

const RETRY_AFTER_SLEEP_LIMIT: Duration = Duration::from_secs(30);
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
        match build_request().send().await {
            Ok(resp) if resp.status().is_success() => return Ok(resp),
            Ok(resp) => {
                let status = resp.status();
                let headers = resp.headers().clone();
                let body = resp.text().await.unwrap_or_else(|_| "no body".into());
                let classified = classify_http_error(provider, status, &headers, &body);
                if should_retry(&classified, attempt) {
                    tokio::time::sleep(retry_delay(attempt, classified.retry_after())).await;
                    continue;
                }
                return Err(classified.error);
            }
            Err(error) => {
                let classified = classify_reqwest_error(provider, model, timeout, &error);
                if should_retry(&classified, attempt) {
                    tokio::time::sleep(retry_delay(attempt, None)).await;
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
    let body_lower = message.to_ascii_lowercase();

    let kind = if body_lower.contains("insufficient_quota") || body_lower.contains("quota") {
        ProviderErrorKind::Quota
    } else {
        match status_code {
            400 | 404 | 422 => ProviderErrorKind::InvalidRequest,
            401 | 403 => ProviderErrorKind::Auth,
            408 => ProviderErrorKind::Timeout,
            409 | 425 => ProviderErrorKind::NotReady,
            429 => ProviderErrorKind::RateLimit,
            500 | 502 | 503 | 504 => ProviderErrorKind::Server,
            402 => ProviderErrorKind::Quota,
            405..=499 => ProviderErrorKind::InvalidRequest,
            500..=599 => ProviderErrorKind::Server,
            _ => ProviderErrorKind::Server,
        }
    };

    let retryable = matches!(status_code, 408 | 409 | 425 | 429 | 500 | 502 | 503 | 504)
        && kind != ProviderErrorKind::Quota;

    ClassifiedProviderError {
        error: LLMError::provider_error(provider, kind, Some(status_code), retry_after, message),
        retryable,
    }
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
    retry_after.map_or(backoff, |delay| delay.min(backoff))
}

#[cfg(test)]
mod tests {
    use super::*;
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
            StatusCode::INTERNAL_SERVER_ERROR,
            StatusCode::BAD_GATEWAY,
            StatusCode::SERVICE_UNAVAILABLE,
            StatusCode::GATEWAY_TIMEOUT,
        ] {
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
