//! Provider-neutral classification of model HTTP and stream failures.

use std::time::Duration;
use std::time::SystemTime;

use koteli_shared::error::{LLMError, ProviderErrorKind};
use reqwest::StatusCode;
use reqwest::header::HeaderMap;

use super::parse_retry_after;

#[derive(Debug, Clone)]
pub struct ClassifiedProviderError {
    pub error: LLMError,
    pub retryable: bool,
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

pub fn classify_reqwest_error(
    provider: &str,
    model: &str,
    timeout: Duration,
    error: &reqwest::Error,
) -> ClassifiedProviderError {
    let server = server_of(error);
    let cause = root_cause(error);
    // WHY connecting before timeouts: a machine that is switched off answers
    // nothing, and "cannot reach it" is what its user can act on.
    let (kind, message) = if error.is_connect() {
        (
            ProviderErrorKind::Network,
            format!("cannot reach {server} ({cause})"),
        )
    } else if error.is_timeout() {
        (
            ProviderErrorKind::Timeout,
            format!("request for model '{model}' to {server} timed out after {timeout:?}"),
        )
    } else if error.is_body() || error.is_decode() {
        (
            ProviderErrorKind::Network,
            format!("the answer from {server} broke off ({cause})"),
        )
    } else if error.is_builder() || error.is_redirect() {
        (
            ProviderErrorKind::InvalidRequest,
            format!("the request to {server} could not be made ({cause})"),
        )
    } else {
        (
            ProviderErrorKind::Network,
            format!("the request to {server} failed ({cause})"),
        )
    };

    classify_llm_error(LLMError::provider_error(
        provider, kind, None, None, message,
    ))
}

/// The scheme, host, and port `error`'s request went to.
///
/// WHY no more of the URL: its user part or query can hold a key.
fn server_of(error: &reqwest::Error) -> String {
    error.url().map_or_else(
        || "the model server".to_owned(),
        |url| url.origin().ascii_serialization(),
    )
}

/// The innermost cause, such as "Connection refused (os error 111)": the
/// outer ones only say that a request failed.
fn root_cause(error: &reqwest::Error) -> String {
    let mut cause: &dyn std::error::Error = error;
    while let Some(source) = cause.source() {
        cause = source;
    }
    // A cause without a source is the request error itself, whose text
    // names the whole URL.
    if cause.is::<reqwest::Error>() {
        return "no cause given".to_owned();
    }
    cause.to_string()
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
    let parsed: Option<serde_json::Value> = serde_json::from_str(body_text).ok();
    let message = said(body_text, parsed.as_ref());
    // WHY its own error: a full context window is no fault of the request's
    // shape, and the runtime can continue the attempt on a larger window
    // (I-053 S2).
    if matches!(status_code, 400 | 413 | 422 | 500)
        && let Some(error) = context_overflow(body_text, parsed.as_ref())
    {
        return ClassifiedProviderError {
            error,
            retryable: false,
        };
    }
    let machine = parsed.as_ref().and_then(machine_error_classification);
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
    let body = value.to_string();
    let message = said(&body, Some(value));
    if let Some(error) = context_overflow(&body, Some(value)) {
        return ClassifiedProviderError {
            error,
            retryable: false,
        };
    }
    let (kind, retryable) =
        machine_error_classification(value).unwrap_or((ProviderErrorKind::InvalidResponse, false));
    ClassifiedProviderError {
        error: LLMError::provider_error(provider, kind, None, retry_after, message)
            .with_provider_context(model, request_id, attempt),
        retryable,
    }
}

/// The most characters of a provider's own words an error keeps.
const MAX_SAID_CHARS: usize = 400;

/// What the provider said in `body`, for a user to read: the message its
/// JSON holds, else its text, on one line and cut at [`MAX_SAID_CHARS`].
fn said(body: &str, parsed: Option<&serde_json::Value>) -> String {
    let words = match parsed.and_then(json_message) {
        Some(message) => message,
        None if body.is_empty() => "nothing more".to_owned(),
        None if body.starts_with('<') => "a web page".to_owned(),
        None => body.to_owned(),
    };
    let mut line = words.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Some((end, _)) = line.char_indices().nth(MAX_SAID_CHARS) {
        line.truncate(end);
        line.push('…');
    }
    line
}

/// The message in a provider's JSON error, in the shapes seen: `error` as
/// an object or a text, or `message` or `detail` at the top.
fn json_message(value: &serde_json::Value) -> Option<String> {
    let text = |value: &serde_json::Value| {
        value
            .as_str()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    let error = value.get("error").unwrap_or(value);
    let message = text(error)
        .or_else(|| error.get("message").and_then(text))
        .or_else(|| value.get("message").and_then(text))
        .or_else(|| value.get("detail").and_then(text));
    // WHY: a gateway (OpenRouter and its kind) says only "Provider returned
    // error" and puts the upstream provider's answer here.
    let upstream = error
        .pointer("/metadata/raw")
        .and_then(text)
        .map(|raw| said(&raw, serde_json::from_str(&raw).ok().as_ref()));
    match (message, upstream) {
        (Some(message), Some(upstream)) => Some(format!("{message}: {upstream}")),
        (message, upstream) => message.or(upstream),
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

/// The error of a request the provider refused as longer than the model's
/// context window, when its error `body` says so.
///
/// WHY by the words too: only OpenAI and its followers have a code for it.
/// LM Studio wraps llama.cpp's whole answer in its message, and Anthropic and
/// Gemini call it an invalid request (T-506).
fn context_overflow(body: &str, value: Option<&serde_json::Value>) -> Option<LLMError> {
    const CODES: [&str; 2] = ["context_length_exceeded", "exceed_context_size_error"];
    // llama.cpp and LM Studio; Anthropic; OpenAI, vLLM and OpenRouter; Gemini.
    const WORDS: [&str; 5] = [
        "exceed_context_size_error",
        "exceeds the available context size",
        "prompt is too long",
        "maximum context length",
        "input token count",
    ];
    let by_code = value.is_some_and(|value| {
        let error = value.get("error").unwrap_or(value);
        ["code", "type"].into_iter().any(|key| {
            error
                .get(key)
                .and_then(serde_json::Value::as_str)
                .is_some_and(|code| CODES.iter().any(|known| code.eq_ignore_ascii_case(known)))
        })
    });
    let body = body.to_ascii_lowercase();
    if !by_code && !WORDS.iter().any(|words| body.contains(words)) {
        return None;
    }
    let (tokens, limit) = overflow_counts(&body).unwrap_or_default();
    Some(LLMError::ContextOverflow { tokens, limit })
}

/// How long a refused request was and how long it may be, where the
/// provider's words, in lower case, hold both.
fn overflow_counts(body: &str) -> Option<(u64, u64)> {
    let after = |words: &str| {
        let rest = &body[body.find(words)? + words.len()..];
        let rest = rest.trim_start_matches(|c: char| !c.is_ascii_digit());
        let digits = rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len());
        rest[..digits].parse::<u64>().ok()
    };
    [
        ("n_prompt_tokens", "n_ctx"),
        ("prompt is too long", " > "),
        ("requested", "maximum context length"),
        ("resulted in", "maximum context length"),
        ("input token count", "maximum number of tokens allowed"),
    ]
    .into_iter()
    .filter_map(|(tokens, limit)| Some((after(tokens)?, after(limit)?)))
    .find(|(tokens, limit)| tokens > limit)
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
