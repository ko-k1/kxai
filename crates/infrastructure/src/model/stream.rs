//! Provider-neutral server-sent-event stream driving.
//!
//! WHY: every streaming adapter read chunks under the same idle timeout,
//! decoded SSE events, applied them to a provider accumulator, flushed the
//! decoder, and mapped each failure to the same retryable/terminal error. The
//! three copies drifted (Gemini charged the response-size budget on re-encoded
//! parts rather than received bytes, and tool-call errors dropped the request
//! id), so the loop lives here and an adapter supplies only its
//! [`SseAccumulator`].

use std::time::{Duration, SystemTime};

use koteli_core::model::ChatStreamDelta;
use koteli_shared::context::{LlmUsage, estimate_tokens};
use koteli_shared::error::{LLMError, ProviderErrorKind};
use tokio::sync::mpsc::Sender;

use super::http::{
    ClassifiedProviderError, FirstAnswer, STREAM_IDLE_TIMEOUT, classify_reqwest_error,
    classify_stream_error, next_with_idle_timeout, parse_retry_after, request_id,
};
use super::{SseDecoder, StreamSizeBudget};

/// Why one decoded event could not be applied.
#[derive(Debug)]
pub(crate) enum StreamApplyError {
    /// The payload broke the provider's stream contract; terminal.
    Protocol(String),
    /// The provider sent an error object; classified like an HTTP error.
    Provider(serde_json::Value),
}

impl From<String> for StreamApplyError {
    fn from(reason: String) -> Self {
        Self::Protocol(reason)
    }
}

/// Whether the driver keeps reading after an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StreamStep {
    Continue,
    /// The provider signalled the end of the stream; stop reading.
    Stop,
}

/// A provider's incremental response state.
pub(crate) trait SseAccumulator {
    /// Apply one decoded SSE `data` payload, appending the deltas it carries
    /// to `deltas`; the caller forwards them.
    fn apply(
        &mut self,
        data: &str,
        deltas: &mut Vec<ChatStreamDelta>,
    ) -> Result<StreamStep, StreamApplyError>;

    /// Whether the provider sent the event that marks a complete response.
    fn is_terminal(&self) -> bool;
}

/// Identity of one streaming attempt, carried into every error it produces.
pub(crate) struct StreamAttempt<'a> {
    /// Provider id used in error records (`"anthropic"`, `"gemini"`, ...).
    pub provider: &'a str,
    /// Human label used in messages (`"Anthropic"`, `"provider"`, ...).
    pub label: &'a str,
    pub model: &'a str,
    pub attempt: usize,
    pub request_id: Option<String>,
    pub retry_after: Option<Duration>,
    /// How long the first word may take; from then on the idle limit counts.
    pub first_answer: FirstAnswer,
}

impl<'a> StreamAttempt<'a> {
    /// Capture the request id and retry hint from the response headers.
    pub(crate) fn new(
        provider: &'a str,
        label: &'a str,
        model: &'a str,
        attempt: usize,
        response: &reqwest::Response,
    ) -> Self {
        Self {
            provider,
            label,
            model,
            attempt,
            request_id: request_id(response.headers()),
            retry_after: parse_retry_after(response.headers(), SystemTime::now()),
            first_answer: FirstAnswer::PROVIDER,
        }
    }

    /// The same attempt, whose first word may take as long as `first_answer`.
    pub(crate) fn waiting(mut self, first_answer: FirstAnswer) -> Self {
        self.first_answer = first_answer;
        self
    }

    /// A terminal "invalid response" error for this attempt.
    pub(crate) fn invalid_response(&self, reason: impl Into<String>) -> ClassifiedProviderError {
        ClassifiedProviderError::terminal(provider_response_error(
            self.provider,
            self.model,
            self.request_id.clone(),
            self.attempt,
            reason,
        ))
    }

    fn retryable(&self, kind: ProviderErrorKind, reason: String) -> ClassifiedProviderError {
        ClassifiedProviderError::retryable(
            LLMError::provider_error(self.provider, kind, None, None, reason)
                .with_provider_context(self.model, self.request_id.clone(), self.attempt),
        )
    }

    fn apply_error(&self, error: StreamApplyError) -> ClassifiedProviderError {
        match error {
            StreamApplyError::Provider(value) => classify_stream_error(
                self.provider,
                self.model,
                self.request_id.clone(),
                self.attempt,
                self.retry_after,
                &value,
            ),
            StreamApplyError::Protocol(reason) => self.invalid_response(reason),
        }
    }

    /// Refuse a terminal stream that produced no content, reasoning, or tool
    /// call: an empty turn would otherwise read as a finished answer.
    pub(crate) fn require_output(
        &self,
        content: &str,
        reasoning: &str,
        has_tool_calls: bool,
    ) -> Result<(), ClassifiedProviderError> {
        if content.is_empty() && reasoning.is_empty() && !has_tool_calls {
            return Err(self.invalid_response(format!(
                "{} returned a terminal stream with no output",
                self.label
            )));
        }
        Ok(())
    }
}

/// How long a stream that already reported its terminal event is read for
/// trailing events.
///
/// WHY: OpenAI-compatible providers send the usage chunk after the one with
/// `finish_reason`, then `[DONE]`; some send neither and keep the
/// connection open, which must not hold the turn for the idle timeout.
const TRAILING_EVENT_GRACE: Duration = Duration::from_secs(3);

/// Read `response` to completion, applying every event to `accumulator`.
///
/// Ends successfully only when the accumulator reports a terminal event; a
/// stream that closes early is a retryable network error described by
/// `incomplete`. After a terminal event it reads on for at most
/// [`TRAILING_EVENT_GRACE`] between events.
pub(crate) async fn drive_sse_stream<A: SseAccumulator>(
    response: reqwest::Response,
    attempt: &StreamAttempt<'_>,
    accumulator: &mut A,
    stream_tx: &Sender<ChatStreamDelta>,
    incomplete: &str,
) -> Result<(), ClassifiedProviderError> {
    let mut decoder = SseDecoder::default();
    let mut size = StreamSizeBudget::default();
    let mut stream = response.bytes_stream();
    let mut deltas = Vec::new();
    let mut apply = |data: &str,
                     deltas: &mut Vec<ChatStreamDelta>|
     -> Result<(StreamStep, bool), ClassifiedProviderError> {
        // INVARIANT: every provider's accumulated response is bounded by the
        // same byte budget, charged before the event is parsed.
        size.charge(data.len())
            .map_err(|reason| attempt.invalid_response(reason))?;
        let step = accumulator
            .apply(data, deltas)
            .map_err(|error| attempt.apply_error(error))?;
        Ok((step, accumulator.is_terminal()))
    };

    let mut stopped = false;
    let mut terminal = false;
    // WHY by the text, not the events: a server may open its answer with an
    // empty one before it has read the conversation.
    let mut answering = false;
    'stream: loop {
        let wait = if terminal {
            TRAILING_EVENT_GRACE
        } else if answering {
            STREAM_IDLE_TIMEOUT
        } else {
            attempt.first_answer.limit
        };
        let next = match next_with_idle_timeout(&mut stream, wait).await {
            Ok(next) => next,
            Err(_) if terminal => break,
            Err(_) => {
                let mut idle = attempt.retryable(
                    ProviderErrorKind::Timeout,
                    format!("{} stream was idle for {wait:?}", attempt.label),
                );
                idle.retryable = answering || attempt.first_answer.ask_again;
                return Err(idle);
            }
        };
        let Some(chunk) = next else { break };
        let chunk = chunk.map_err(|error| {
            let mut classified = classify_reqwest_error(
                attempt.provider,
                attempt.model,
                STREAM_IDLE_TIMEOUT,
                &error,
            );
            classified.error = classified.error.with_provider_context(
                attempt.model,
                attempt.request_id.clone(),
                attempt.attempt,
            );
            classified
        })?;
        let events = decoder
            .push(&chunk)
            .map_err(|error| attempt.invalid_response(error.to_string()))?;
        for data in events {
            let (step, now_terminal) = apply(&data, &mut deltas)?;
            answering |= deltas
                .iter()
                .any(|delta| !delta.content.is_empty() || !delta.reasoning.is_empty());
            forward_deltas(&mut deltas, stream_tx).await;
            terminal = now_terminal;
            if step == StreamStep::Stop {
                stopped = true;
                break 'stream;
            }
        }
    }
    if !stopped {
        let events = decoder
            .finish()
            .map_err(|error| attempt.invalid_response(error.to_string()))?;
        for data in events {
            apply(&data, &mut deltas)?;
            forward_deltas(&mut deltas, stream_tx).await;
        }
    }
    if !accumulator.is_terminal() {
        return Err(attempt.retryable(ProviderErrorKind::Network, incomplete.to_string()));
    }
    Ok(())
}

/// Send `deltas` to the stream's consumer, waiting for room in its channel.
///
/// WHY await: one network read can hold more events than the channel has
/// slots (a gateway that buffers, then flushes), and they are parsed without
/// yielding, so a non-waiting send failed the whole call however fast the
/// consumer drained. A closed receiver is ignored: the final response stays
/// authoritative.
async fn forward_deltas(deltas: &mut Vec<ChatStreamDelta>, stream_tx: &Sender<ChatStreamDelta>) {
    // INVARIANT: dropping the drain on a closed receiver discards the rest.
    for delta in deltas.drain(..) {
        if stream_tx.send(delta).await.is_err() {
            break;
        }
    }
}

/// A provider response that does not match its documented shape.
pub(crate) fn provider_response_error(
    provider: &str,
    model: &str,
    request_id: Option<String>,
    attempt_count: usize,
    reason: impl Into<String>,
) -> LLMError {
    LLMError::provider_error(
        provider,
        ProviderErrorKind::InvalidResponse,
        None,
        None,
        reason,
    )
    .with_provider_context(model, request_id, attempt_count)
}

/// Usage estimated from generated output when the provider reported none.
///
/// WHY the tool calls: a turn that only calls a tool has no text, and its
/// arguments (a delegation's whole brief) were counted as nothing.
pub(crate) fn estimated_output_usage(
    content: &str,
    reasoning: &str,
    tool_calls: &[koteli_core::tool::ToolCall],
) -> LlmUsage {
    let calls: usize = tool_calls
        .iter()
        .map(|call| call.name.len() + call.args.to_string().len())
        .sum();
    LlmUsage::estimated(0, estimate_tokens(content.len() + reasoning.len() + calls))
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio::sync::mpsc::channel;

    use super::*;

    /// Records each payload; `"END"` is terminal and stops, `"FIN"` is
    /// terminal but reads on, and `"BAD"` is a protocol error.
    #[derive(Default)]
    struct Recording {
        seen: Vec<String>,
        terminal: bool,
    }

    impl SseAccumulator for Recording {
        fn apply(
            &mut self,
            data: &str,
            deltas: &mut Vec<ChatStreamDelta>,
        ) -> Result<StreamStep, StreamApplyError> {
            if data == "BAD" {
                return Err("bad payload".to_string().into());
            }
            self.seen.push(data.to_string());
            deltas.push(ChatStreamDelta::content(data));
            if data == "END" {
                self.terminal = true;
                return Ok(StreamStep::Stop);
            }
            self.terminal |= data == "FIN";
            Ok(StreamStep::Continue)
        }

        fn is_terminal(&self) -> bool {
            self.terminal
        }
    }

    /// Serve one SSE response with `events` as `data:` lines over loopback.
    async fn sse_response(events: &[&str]) -> reqwest::Response {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let body: String = events
            .iter()
            .map(|event| format!("data: {event}\n\n"))
            .collect();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0; 4096];
            let _ = socket.read(&mut request).await;
            let head = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                body.len()
            );
            socket.write_all(head.as_bytes()).await.unwrap();
            socket.write_all(body.as_bytes()).await.unwrap();
        });
        reqwest::get(format!("http://{address}/")).await.unwrap()
    }

    async fn drive(events: &[&str]) -> (Recording, Result<(), ClassifiedProviderError>) {
        let response = sse_response(events).await;
        let attempt = StreamAttempt::new("test", "Test", "model", 1, &response);
        let (tx, _rx) = channel(16);
        let mut recording = Recording::default();
        let result = drive_sse_stream(response, &attempt, &mut recording, &tx, "ended early").await;
        (recording, result)
    }

    #[tokio::test]
    async fn applies_events_until_the_terminal_one() {
        let (recording, result) = drive(&["a", "b", "END", "after"]).await;

        assert!(result.is_ok());
        assert_eq!(recording.seen, ["a", "b", "END"]);
    }

    #[tokio::test]
    async fn a_stream_that_closes_early_is_retryable() {
        let (recording, result) = drive(&["a"]).await;

        let error = result.unwrap_err();
        assert!(error.retryable, "{error:?}");
        assert!(error.error.to_string().contains("ended early"), "{error:?}");
        assert_eq!(recording.seen, ["a"]);
    }

    #[tokio::test]
    async fn events_after_a_terminal_one_are_still_read() {
        let (recording, result) = drive(&["a", "FIN", "usage"]).await;

        assert!(result.is_ok(), "{result:?}");
        assert_eq!(recording.seen, ["a", "FIN", "usage"]);
    }

    /// Serves the head of a stream, then each of `events` after its wait in
    /// milliseconds, and drives it with `first_answer`.
    async fn drive_slow(
        events: &'static [(u64, &'static str)],
        first_answer: FirstAnswer,
    ) -> Result<(), ClassifiedProviderError> {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0; 4096];
            let _ = socket.read(&mut request).await;
            let head = b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\n";
            socket.write_all(head).await.unwrap();
            for (wait, event) in events {
                tokio::time::sleep(Duration::from_millis(*wait)).await;
                let line = format!("data: {event}\n\n");
                if socket.write_all(line.as_bytes()).await.is_err() {
                    return;
                }
            }
            tokio::time::sleep(Duration::from_secs(60)).await;
        });
        let response = reqwest::get(format!("http://{address}/")).await.unwrap();
        let attempt =
            StreamAttempt::new("test", "Test", "model", 1, &response).waiting(first_answer);
        let (tx, _rx) = channel(16);
        let result = drive_sse_stream(
            response,
            &attempt,
            &mut Recording::default(),
            &tx,
            "ended early",
        )
        .await;
        server.abort();
        result
    }

    /// T-522: the limit for the first word ends with it. An event without
    /// text, with which a server may open before it has read anything, is
    /// not yet one.
    #[tokio::test]
    async fn the_first_word_has_a_limit_of_its_own() {
        let short = |ask_again| FirstAnswer {
            limit: Duration::from_millis(400),
            ask_again,
        };

        let kept = drive_slow(&[(50, "word"), (900, "END")], short(false)).await;
        assert!(kept.is_ok(), "{kept:?}");

        for events in [&[(900, "END")][..], &[(50, ""), (900, "END")]] {
            for ask_again in [false, true] {
                let late = drive_slow(events, short(ask_again)).await.unwrap_err();
                assert_eq!(late.error.provider_kind(), ProviderErrorKind::Timeout);
                assert!(late.error.to_string().contains("400ms"), "{late:?}");
                assert_eq!(late.retryable, ask_again, "{events:?}");
            }
        }
    }

    #[tokio::test]
    async fn a_stream_left_open_after_its_terminal_event_ends_after_the_grace() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0; 4096];
            let _ = socket.read(&mut request).await;
            socket
                .write_all(
                    b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\ndata: FIN\n\n",
                )
                .await
                .unwrap();
            // Neither `[DONE]` nor a close follows.
            tokio::time::sleep(Duration::from_secs(60)).await;
        });
        let response = reqwest::get(format!("http://{address}/")).await.unwrap();
        let attempt = StreamAttempt::new("test", "Test", "model", 1, &response);
        let (tx, _rx) = channel(16);
        let mut recording = Recording::default();
        let started = std::time::Instant::now();

        let result = drive_sse_stream(response, &attempt, &mut recording, &tx, "ended early").await;

        assert!(result.is_ok(), "{result:?}");
        assert!(
            started.elapsed() < TRAILING_EVENT_GRACE * 3,
            "{:?}",
            started.elapsed()
        );
    }

    /// Waiting for room stops at a closed receiver: a consumer that went
    /// away neither fails nor stalls the stream, and every event is applied.
    #[tokio::test]
    async fn a_burst_to_a_closed_receiver_is_still_read_to_the_end() {
        let mut events = vec!["a"; 64 * 3];
        events.push("END");
        let response = sse_response(&events).await;
        let attempt = StreamAttempt::new("test", "Test", "model", 1, &response);
        let (tx, rx) = channel(16);
        drop(rx);
        let mut recording = Recording::default();

        let result = tokio::time::timeout(
            Duration::from_secs(10),
            drive_sse_stream(response, &attempt, &mut recording, &tx, "ended early"),
        )
        .await
        .expect("a closed receiver must not stall the stream");

        assert!(result.is_ok(), "{result:?}");
        assert_eq!(recording.seen.len(), events.len());
    }

    #[test]
    fn the_fallback_estimate_counts_tool_call_arguments() {
        let call = koteli_core::tool::ToolCall {
            id: "call-1".into(),
            name: "run_coding_task".into(),
            args: serde_json::json!({"description": "x".repeat(800)}),
        };
        let without = estimated_output_usage("", "", &[]);
        let with = estimated_output_usage("", "", &[call]);

        assert!(with.output_tokens.unwrap() > 150, "{with:?}");
        assert!(with.output_tokens > without.output_tokens);
    }

    #[tokio::test]
    async fn a_protocol_error_is_terminal() {
        let (_, result) = drive(&["a", "BAD", "END"]).await;

        let error = result.unwrap_err();
        assert!(!error.retryable, "{error:?}");
        assert!(error.error.to_string().contains("bad payload"), "{error:?}");
    }
}
