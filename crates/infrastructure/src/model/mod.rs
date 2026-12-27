//! Core model-port implementations and provider-neutral execution support.

mod anthropic;
mod chat;
mod gemini;
mod http;
pub mod image;
mod offline;
mod openai_compat;
pub mod provider;
mod secret;
mod stream;
mod usage;

pub use self::chat::SamplingChatBackend;
pub use self::http::RetryPolicy;
pub use self::offline::OfflineBackend;
pub use koteli_core::model::{
    Conversation, ImageInput, Message, MessageRole, Response, SamplingBackend,
};
use serde::Deserialize;

/// The thinking level an adapter must send for `conversation`, or `None` when
/// it must send no reasoning setting at all (no level, or `off`).
///
/// WHY `off` sends nothing rather than a provider's "none": older models
/// reject an explicit off value, and sending nothing is what every adapter
/// did before I-043. The OpenAI-compatible adapter asks the providers that
/// take one first (T-500).
pub(crate) fn requested_effort(
    effort: Option<koteli_shared::reasoning::ReasoningEffort>,
) -> Option<koteli_shared::reasoning::ReasoningEffort> {
    effort.filter(|level| *level != koteli_shared::reasoning::ReasoningEffort::Off)
}

/// Deserialize a `Default` value tolerantly: missing **or explicit `null`** yields
/// `T::default()`. Plain `#[serde(default)]` only covers the missing case, so
/// OpenAI-compatible gateways (notably `opencode-zen` / `big-pickle`) that emit
/// `"choices": null` or `"tool_calls": null` would otherwise fail with
/// `invalid type: null, expected a sequence`.
pub(crate) fn deserialize_null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Default + serde::Deserialize<'de>,
{
    let opt = Option::<T>::deserialize(deserializer)?;
    Ok(opt.unwrap_or_default())
}

/// Truncated, single-line snippet for stream-parse error messages. Keeps the
/// first `MAX_SNIPPET_CHARS` characters so `malformed JSON in provider stream`
/// errors carry enough context to identify the offending chunk shape without
/// dumping multi-megabyte payloads into error strings.
pub(crate) fn stream_parse_snippet(data: &str) -> String {
    const MAX_SNIPPET_CHARS: usize = 500;
    let single_line: String = data
        .chars()
        .map(|c| if c.is_control() && c != '\t' { ' ' } else { c })
        .collect();
    if single_line.chars().count() > MAX_SNIPPET_CHARS {
        let truncated: String = single_line.chars().take(MAX_SNIPPET_CHARS).collect();
        format!("{truncated}…")
    } else {
        single_line
    }
}

/// Maximum bytes retained while decoding one server-sent event.
const MAX_SSE_EVENT_BYTES: usize = 1024 * 1024;
/// Maximum bytes accumulated into one streaming model response.
const MAX_STREAM_RESPONSE_BYTES: usize = 32 * 1024 * 1024;

#[derive(Default)]
pub(crate) struct StreamSizeBudget {
    used: usize,
}

impl StreamSizeBudget {
    pub(crate) fn charge(&mut self, bytes: usize) -> Result<(), String> {
        self.used = self
            .used
            .checked_add(bytes)
            .ok_or_else(|| "provider stream response size overflowed".to_string())?;
        if self.used > MAX_STREAM_RESPONSE_BYTES {
            return Err(format!(
                "provider stream response exceeds {MAX_STREAM_RESPONSE_BYTES} bytes"
            ));
        }
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct SseDecoder {
    buffer: Vec<u8>,
    data_lines: Vec<String>,
    data_bytes: usize,
}

impl SseDecoder {
    pub(crate) fn push(
        &mut self,
        chunk: &[u8],
    ) -> Result<Vec<String>, koteli_shared::error::LLMError> {
        self.buffer.extend_from_slice(chunk);
        self.check_size()?;
        let mut data = Vec::new();
        while let Some(end) = self.buffer.iter().position(|byte| *byte == b'\n') {
            let mut line = self.buffer.drain(..=end).collect::<Vec<_>>();
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            if let Some(event) = self.consume_line(line)? {
                data.push(event);
            }
        }
        Ok(data)
    }

    pub(crate) fn finish(&mut self) -> Result<Vec<String>, koteli_shared::error::LLMError> {
        let mut events = Vec::new();
        if !self.buffer.is_empty() {
            let mut line = std::mem::take(&mut self.buffer);
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            if let Some(event) = self.consume_line(line)? {
                events.push(event);
            }
        }
        if !self.data_lines.is_empty() {
            events.push(self.take_event());
        }
        Ok(events)
    }

    fn consume_line(
        &mut self,
        line: Vec<u8>,
    ) -> Result<Option<String>, koteli_shared::error::LLMError> {
        if line.is_empty() {
            return Ok((!self.data_lines.is_empty()).then(|| self.take_event()));
        }
        let line = String::from_utf8(line).map_err(|error| {
            koteli_shared::error::LLMError::InvalidResponse {
                reason: format!("SSE event was not valid UTF-8: {error}"),
            }
        })?;
        let Some(value) = line.strip_prefix("data:") else {
            return Ok(None);
        };
        let value = value.strip_prefix(' ').unwrap_or(value).to_string();
        self.data_bytes = self.data_bytes.saturating_add(value.len());
        self.data_lines.push(value);
        self.check_size()?;
        Ok(None)
    }

    fn take_event(&mut self) -> String {
        self.data_bytes = 0;
        std::mem::take(&mut self.data_lines).join("\n")
    }

    fn check_size(&self) -> Result<(), koteli_shared::error::LLMError> {
        if self.buffer.len().saturating_add(self.data_bytes) > MAX_SSE_EVENT_BYTES {
            return Err(koteli_shared::error::LLMError::InvalidResponse {
                reason: format!("SSE event exceeds {MAX_SSE_EVENT_BYTES} bytes"),
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod sse_tests {
    use super::{
        MAX_SSE_EVENT_BYTES, MAX_STREAM_RESPONSE_BYTES, SseDecoder, StreamSizeBudget,
        stream_parse_snippet,
    };

    #[test]
    fn decodes_data_lines_split_across_utf8_chunks() {
        let mut decoder = SseDecoder::default();
        assert!(
            decoder
                .push(b"event: message\ndata: {\"text\":\"")
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            decoder.push("界\"}\n\n".as_bytes()).unwrap(),
            vec![r#"{"text":"界"}"#]
        );
    }

    #[test]
    fn combines_multiline_crlf_and_flushes_unterminated_events() {
        let mut decoder = SseDecoder::default();
        assert_eq!(
            decoder
                .push(b"data: first\r\ndata: second\r\n\r\ndata: last")
                .unwrap(),
            vec!["first\nsecond"]
        );
        assert_eq!(decoder.finish().unwrap(), vec!["last"]);
    }

    #[test]
    fn rejects_oversized_incomplete_events() {
        let mut decoder = SseDecoder::default();
        let error = decoder
            .push(&vec![b'x'; MAX_SSE_EVENT_BYTES + 1])
            .unwrap_err();
        assert!(error.to_string().contains("exceeds"));
    }

    #[test]
    fn stream_response_budget_rejects_unbounded_accumulation() {
        let mut budget = StreamSizeBudget::default();
        budget.charge(MAX_STREAM_RESPONSE_BYTES).unwrap();

        let error = budget.charge(1).unwrap_err();

        assert!(error.contains("exceeds"));
    }

    #[test]
    fn null_default_tolerates_explicit_null_for_defaults() {
        #[derive(serde::Deserialize, PartialEq, Debug)]
        struct Probe {
            #[serde(default, deserialize_with = "super::deserialize_null_default")]
            items: Vec<String>,
            #[serde(default, deserialize_with = "super::deserialize_null_default")]
            count: usize,
        }

        let missing: Probe = serde_json::from_str("{}").unwrap();
        assert_eq!(
            missing,
            Probe {
                items: Vec::new(),
                count: 0
            }
        );
        let nulled: Probe = serde_json::from_str(r#"{"items":null,"count":null}"#).unwrap();
        assert!(nulled.items.is_empty());
        assert_eq!(nulled.count, 0);
    }

    #[test]
    fn stream_snippet_is_single_line_and_truncated() {
        assert_eq!(stream_parse_snippet("abc"), "abc");
        assert_eq!(stream_parse_snippet("a\nb"), "a b");
        let long = "x".repeat(600);
        let snippet = stream_parse_snippet(&long);
        assert!(snippet.ends_with('…'));
        assert_eq!(snippet.chars().count(), 501);
    }
}
