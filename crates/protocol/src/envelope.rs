//! Versioned request and response envelopes.

use serde::{Deserialize, Serialize};

use crate::chat::ChatFailure;

/// Version assigned to legacy envelopes that omitted a version field.
pub const LEGACY_PROTOCOL_VERSION: u16 = 0;
/// Version emitted by current envelope constructors.
pub const CURRENT_PROTOCOL_VERSION: u16 = 1;

const fn legacy_protocol_version() -> u16 {
    LEGACY_PROTOCOL_VERSION
}

/// Stable machine-readable categories for response failures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProtocolErrorCode {
    InvalidRequest,
    MethodNotFound,
    NotFound,
    Conflict,
    PermissionDenied,
    Provider,
    Internal,
}

/// Single request envelope over the daemon TCP protocol.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RequestEnvelope {
    pub id: u64,
    pub method: String,
    pub params: serde_json::Value,
    #[serde(default = "legacy_protocol_version")]
    pub protocol_version: u16,
    /// A key that makes a repeat of this request answered with the first
    /// one's response instead of running again (I-059 S4a); only some
    /// methods honour it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
}

/// Whether `key` may be an idempotency key: 1 to 128 characters of
/// `A-Z a-z 0-9 . _ : -`.
pub fn valid_idempotency_key(key: &str) -> bool {
    (1..=128).contains(&key.len())
        && key.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | ':' | '-')
        })
}

impl RequestEnvelope {
    /// Construct an envelope using [`CURRENT_PROTOCOL_VERSION`].
    pub fn new(id: u64, method: impl Into<String>, params: serde_json::Value) -> Self {
        Self {
            id,
            method: method.into(),
            params,
            protocol_version: CURRENT_PROTOCOL_VERSION,
            idempotency_key: None,
        }
    }

    /// This request with the idempotency key `key`.
    pub fn with_idempotency_key(mut self, key: impl Into<String>) -> Self {
        self.idempotency_key = Some(key.into());
        self
    }

    /// Return whether this build can decode the declared envelope version.
    pub fn is_supported(&self) -> bool {
        matches!(
            self.protocol_version,
            LEGACY_PROTOCOL_VERSION | CURRENT_PROTOCOL_VERSION
        )
    }
}

/// Single response envelope over the daemon TCP protocol.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResponseEnvelope {
    pub id: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_details: Option<ChatFailure>,
    #[serde(default = "legacy_protocol_version")]
    pub protocol_version: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<ProtocolErrorCode>,
}

impl ResponseEnvelope {
    pub fn ok(id: u64, result: serde_json::Value) -> Self {
        Self {
            id,
            result: Some(result),
            error: None,
            error_details: None,
            protocol_version: CURRENT_PROTOCOL_VERSION,
            error_code: None,
        }
    }

    pub fn err(id: u64, error: impl Into<String>) -> Self {
        Self {
            id,
            result: None,
            error: Some(error.into()),
            error_details: None,
            protocol_version: CURRENT_PROTOCOL_VERSION,
            error_code: None,
        }
    }

    pub fn coded_err(id: u64, code: ProtocolErrorCode, error: impl Into<String>) -> Self {
        Self {
            error_code: Some(code),
            ..Self::err(id, error)
        }
    }

    pub fn chat_err(id: u64, failure: ChatFailure) -> Self {
        Self {
            id,
            result: None,
            error: Some(failure.to_string()),
            error_details: Some(failure),
            protocol_version: CURRENT_PROTOCOL_VERSION,
            error_code: Some(ProtocolErrorCode::Provider),
        }
    }

    /// Return whether this build can decode the declared envelope version.
    pub fn is_supported(&self) -> bool {
        matches!(
            self.protocol_version,
            LEGACY_PROTOCOL_VERSION | CURRENT_PROTOCOL_VERSION
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_idempotency_key_round_trips_and_an_envelope_without_one_reads() {
        let keyed = RequestEnvelope::new(1, "peer.run_task", serde_json::json!({}))
            .with_idempotency_key("k-1");
        let text = serde_json::to_string(&keyed).unwrap();
        assert!(text.contains("\"idempotency_key\":\"k-1\""), "{text}");
        assert_eq!(
            serde_json::from_str::<RequestEnvelope>(&text).unwrap(),
            keyed
        );
        let plain =
            serde_json::to_string(&RequestEnvelope::new(1, "m", serde_json::json!({}))).unwrap();
        assert!(!plain.contains("idempotency_key"), "{plain}");
        let old: RequestEnvelope =
            serde_json::from_str(r#"{"id":1,"method":"m","params":{},"protocol_version":1}"#)
                .unwrap();
        assert_eq!(old.idempotency_key, None);
        assert!(valid_idempotency_key("run:2026-11-27.a_b-1"));
        for bad in ["", "has space", "slash/", &"x".repeat(129)] {
            assert!(!valid_idempotency_key(bad), "{bad:?}");
        }
    }

    #[derive(Deserialize)]
    struct LegacyRequest {
        id: u64,
        method: String,
        params: serde_json::Value,
    }

    #[test]
    fn legacy_envelopes_decode_and_new_fields_are_ignorable() {
        let legacy: RequestEnvelope =
            serde_json::from_str(r#"{"id":7,"method":"daemon_status","params":null}"#).unwrap();
        assert_eq!(legacy.protocol_version, LEGACY_PROTOCOL_VERSION);
        assert!(legacy.is_supported());

        let encoded = serde_json::to_value(RequestEnvelope::new(
            8,
            "daemon_status",
            serde_json::Value::Null,
        ))
        .unwrap();
        assert_eq!(encoded["protocol_version"], CURRENT_PROTOCOL_VERSION);
        let old: LegacyRequest = serde_json::from_value(encoded).unwrap();
        assert_eq!(old.id, 8);
        assert_eq!(old.method, "daemon_status");
        assert!(old.params.is_null());
    }

    #[test]
    fn unknown_optional_fields_are_tolerated() {
        let response: ResponseEnvelope = serde_json::from_value(serde_json::json!({
            "id": 1,
            "result": {"ok": true},
            "future_cursor": 42
        }))
        .unwrap();
        assert_eq!(response.protocol_version, LEGACY_PROTOCOL_VERSION);
        assert!(response.error_code.is_none());
        assert!(response.is_supported());
    }

    #[test]
    fn response_rejects_an_unknown_protocol_version() {
        let mut response = ResponseEnvelope::ok(1, serde_json::Value::Null);
        response.protocol_version = CURRENT_PROTOCOL_VERSION + 1;

        assert!(!response.is_supported());
    }
}
