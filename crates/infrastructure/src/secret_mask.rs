//! Masks known secret shapes in event records before they are journaled
//! ([durable journal](../../../docs/core/event-system.md#durable-journal-design)).
//!
//! Masking reduces exposure, it does not remove it: a secret in a shape
//! these patterns do not know still passes.

use std::sync::OnceLock;

use koteli_shared::event::EventRecord;
use regex::Regex;
use serde_json::Value;

/// The shortest configured value masked by exact match; shorter ones would
/// mask ordinary words.
const MIN_KNOWN_LEN: usize = 8;

/// Replaces known secrets in every string of an event record.
#[derive(Clone, Default)]
pub struct SecretMasker {
    /// Exact values to mask, such as configured API keys, longest first.
    known: Vec<String>,
}

impl std::fmt::Debug for SecretMasker {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SecretMasker")
            .field("known", &self.known.len())
            .finish()
    }
}

/// Common shapes, each with the kind its mask names.
fn patterns() -> &'static [(Regex, &'static str)] {
    static PATTERNS: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        [
            (
                r"-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z ]*PRIVATE KEY-----",
                "private key",
            ),
            (r"\bsk-[A-Za-z0-9_\-]{16,}", "api key"),
            (r"\bgithub_pat_[A-Za-z0-9_]{20,}", "github token"),
            (r"\bgh[pousr]_[A-Za-z0-9]{20,}", "github token"),
            (r"\bxox[abposr]-[A-Za-z0-9\-]{10,}", "slack token"),
            (r"\bAKIA[0-9A-Z]{16}\b", "aws access key"),
            (r"(?i)\bbearer\s+[A-Za-z0-9._~+/\-]{16,}=*", "bearer token"),
        ]
        .into_iter()
        .map(|(pattern, kind)| (Regex::new(pattern).expect("valid secret pattern"), kind))
        .collect()
    })
}

impl SecretMasker {
    /// A masker for the common shapes and the given exact values; values
    /// shorter than 8 characters are ignored.
    pub fn new(known: impl IntoIterator<Item = String>) -> Self {
        let mut known: Vec<String> = known
            .into_iter()
            .map(|value| value.trim().to_owned())
            .filter(|value| value.chars().count() >= MIN_KNOWN_LEN)
            .collect();
        // WHY longest first: a key that contains another is masked whole.
        known.sort_by_key(|value| std::cmp::Reverse(value.len()));
        known.dedup();
        Self { known }
    }

    /// `text` with every known value and secret shape masked.
    pub fn mask_text(&self, text: &str) -> String {
        let mut masked = text.to_owned();
        for value in &self.known {
            if masked.contains(value.as_str()) {
                masked = masked.replace(value.as_str(), "[masked: configured key]");
            }
        }
        for (pattern, kind) in patterns() {
            if pattern.is_match(&masked) {
                masked = pattern
                    .replace_all(&masked, format!("[masked: {kind}]").as_str())
                    .into_owned();
            }
        }
        masked
    }

    /// Mask every string field of `record` in place.
    ///
    /// A record that does not round-trip through JSON is left as it was;
    /// every event type does today.
    pub fn mask_record(&self, record: &mut EventRecord) {
        let Ok(mut value) = serde_json::to_value(&*record) else {
            return;
        };
        if !self.mask_value(&mut value) {
            return;
        }
        if let Ok(masked) = serde_json::from_value(value) {
            *record = masked;
        }
    }

    /// Mask the strings in `value`; whether any changed.
    ///
    /// WHY a loop, not `any`: every child must be visited, and `any` stops
    /// at the first one that changed.
    fn mask_value(&self, value: &mut Value) -> bool {
        let children: Vec<&mut Value> = match value {
            Value::String(text) => {
                let masked = self.mask_text(text);
                let changed = masked != *text;
                *text = masked;
                return changed;
            }
            Value::Array(items) => items.iter_mut().collect(),
            Value::Object(fields) => fields.values_mut().collect(),
            _ => return false,
        };
        let mut changed = false;
        for child in children {
            changed |= self.mask_value(child);
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use koteli_shared::event::Event;
    use koteli_shared::id::{AgentId, EventId, TaskId};

    use super::*;

    #[test]
    fn common_secret_shapes_are_masked() {
        let masker = SecretMasker::default();
        let cases = [
            (
                "key sk-abcdefghijklmnop1234 end",
                "key [masked: api key] end",
            ),
            (
                "ghp_abcdefghijklmnopqrstuvwxyz0123",
                "[masked: github token]",
            ),
            (
                "github_pat_11ABCDEFG0123456789_abcdef",
                "[masked: github token]",
            ),
            ("xoxb-1234567890-abcdef", "[masked: slack token]"),
            ("AKIAABCDEFGHIJKLMNOP", "[masked: aws access key]"),
            (
                "Authorization: Bearer abcdefghijklmnop.qrstuv",
                "Authorization: [masked: bearer token]",
            ),
            (
                "a\n-----BEGIN RSA PRIVATE KEY-----\nMIIE\nxyz\n-----END RSA PRIVATE KEY-----\nb",
                "a\n[masked: private key]\nb",
            ),
        ];
        for (text, expected) in cases {
            assert_eq!(masker.mask_text(text), expected, "{text}");
        }
    }

    #[test]
    fn ordinary_text_is_left_alone() {
        let masker = SecretMasker::new(["short".to_owned()]);
        let text = "risk-free sk-short ghp_x bearer token AKIA12 a short word";
        assert_eq!(masker.mask_text(text), text);
    }

    #[test]
    fn configured_keys_are_masked_by_exact_value() {
        let masker = SecretMasker::new([
            "custom-key-0123".to_owned(),
            "custom-key-0123-long".to_owned(),
        ]);

        assert_eq!(
            masker.mask_text("use custom-key-0123-long or custom-key-0123"),
            "use [masked: configured key] or [masked: configured key]"
        );
    }

    #[test]
    fn every_string_of_a_record_is_masked() {
        let masker = SecretMasker::new(["custom-key-0123".to_owned()]);
        let mut record = EventRecord {
            id: EventId::new(),
            timestamp: Utc::now(),
            agent_id: None,
            event: Event::AgentNodeToolCall {
                id: AgentId::new(),
                task_id: TaskId::new(),
                tool: "read_file".into(),
                args: r#"{"path":".env"}"#.into(),
                result: "API_KEY=sk-abcdefghijklmnop1234\nOTHER=custom-key-0123".into(),
                duration_ms: Some(3),
            },
            reasoning: Some("found sk-abcdefghijklmnop1234".into()),
            parent_id: None,
        };
        let id = record.id;

        masker.mask_record(&mut record);

        assert_eq!(record.id, id);
        assert_eq!(record.reasoning.as_deref(), Some("found [masked: api key]"));
        let Event::AgentNodeToolCall { result, args, .. } = &record.event else {
            panic!("event changed shape: {record:?}");
        };
        assert_eq!(
            result,
            "API_KEY=[masked: api key]\nOTHER=[masked: configured key]"
        );
        assert_eq!(args, r#"{"path":".env"}"#);
    }
}
