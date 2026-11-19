//! Export finished trace spans to an OpenTelemetry collector over OTLP/HTTP
//! with JSON bodies (I-042).
//!
//! WHY JSON over the existing `reqwest`, not the OpenTelemetry SDK: the
//! OTLP/HTTP specification defines the JSON encoding, collectors accept it
//! at `/v1/traces`, and the accepted design adds no production dependency
//! (`docs/operations/observability.md`, "Trace export (design)").

use std::time::Duration;

use serde_json::{Value, json};

/// The instrumentation scope every span is reported under.
pub const SCOPE: &str = "koteli";

/// The `service.name` resource attribute.
pub const SERVICE_NAME: &str = "kotelid";

/// How long one export request may take before it counts as failed.
const EXPORT_TIMEOUT: Duration = Duration::from_secs(10);

/// One attribute value. Only the kinds the design's allowlist uses.
#[derive(Debug, Clone, PartialEq)]
pub enum AttributeValue {
    Str(String),
    Int(i64),
    Bool(bool),
    Double(f64),
}

impl From<&str> for AttributeValue {
    fn from(value: &str) -> Self {
        Self::Str(value.to_owned())
    }
}

impl From<String> for AttributeValue {
    fn from(value: String) -> Self {
        Self::Str(value)
    }
}

impl From<u64> for AttributeValue {
    fn from(value: u64) -> Self {
        Self::Int(i64::try_from(value).unwrap_or(i64::MAX))
    }
}

impl From<bool> for AttributeValue {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl From<f64> for AttributeValue {
    fn from(value: f64) -> Self {
        Self::Double(value)
    }
}

/// One finished span.
#[derive(Debug, Clone, PartialEq)]
pub struct Span {
    pub trace_id: [u8; 16],
    pub span_id: [u8; 8],
    pub parent_span_id: Option<[u8; 8]>,
    pub name: String,
    /// Nanoseconds since the Unix epoch.
    pub start_unix_nanos: u64,
    /// Nanoseconds since the Unix epoch; never before the start.
    pub end_unix_nanos: u64,
    pub attributes: Vec<(String, AttributeValue)>,
    /// Status `ERROR` when set, else unset.
    pub error: bool,
}

/// Why an export failed.
#[derive(Debug, thiserror::Error)]
pub enum OtlpError {
    #[error("OTLP endpoint is not an http(s) URL: {0}")]
    InvalidEndpoint(String),
    #[error("OTLP export request failed: {0}")]
    Request(String),
    #[error("OTLP collector answered HTTP {0}")]
    Status(u16),
}

/// The traces URL for an OTLP base endpoint, as the specification derives it
/// from `OTEL_EXPORTER_OTLP_ENDPOINT`: the base with `/v1/traces` appended.
pub fn traces_url(endpoint: &str) -> Result<String, OtlpError> {
    let trimmed = endpoint.trim().trim_end_matches('/');
    let valid = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("https://"))
        .is_some_and(|rest| !rest.is_empty());
    if !valid {
        return Err(OtlpError::InvalidEndpoint(endpoint.to_owned()));
    }
    Ok(format!("{trimmed}/v1/traces"))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn attribute(key: &str, value: &AttributeValue) -> Value {
    // WHY integers as strings: OTLP/JSON encodes 64-bit integers as decimal
    // strings, since JSON numbers lose precision past 2^53.
    let value = match value {
        AttributeValue::Str(text) => json!({ "stringValue": text }),
        AttributeValue::Int(number) => json!({ "intValue": number.to_string() }),
        AttributeValue::Bool(flag) => json!({ "boolValue": flag }),
        AttributeValue::Double(number) => json!({ "doubleValue": number }),
    };
    json!({ "key": key, "value": value })
}

/// The OTLP/JSON `ExportTraceServiceRequest` body for `spans`.
pub fn encode(spans: &[Span]) -> Value {
    let spans: Vec<Value> = spans
        .iter()
        .map(|span| {
            let mut encoded = json!({
                "traceId": hex(&span.trace_id),
                "spanId": hex(&span.span_id),
                "name": span.name,
                // SPAN_KIND_INTERNAL: every span is work inside the daemon.
                "kind": 1,
                "startTimeUnixNano": span.start_unix_nanos.to_string(),
                "endTimeUnixNano": span.end_unix_nanos.max(span.start_unix_nanos).to_string(),
                "attributes": span
                    .attributes
                    .iter()
                    .map(|(key, value)| attribute(key, value))
                    .collect::<Vec<_>>(),
            });
            if let Some(parent) = span.parent_span_id {
                encoded["parentSpanId"] = json!(hex(&parent));
            }
            if span.error {
                // STATUS_CODE_ERROR.
                encoded["status"] = json!({ "code": 2 });
            }
            encoded
        })
        .collect();
    json!({
        "resourceSpans": [{
            "resource": {
                "attributes": [attribute("service.name", &AttributeValue::from(SERVICE_NAME))]
            },
            "scopeSpans": [{
                "scope": { "name": SCOPE },
                "spans": spans
            }]
        }]
    })
}

/// Posts batches of spans to one collector.
#[derive(Debug, Clone)]
pub struct OtlpHttpExporter {
    client: reqwest::Client,
    url: String,
}

impl OtlpHttpExporter {
    /// An exporter for the OTLP base `endpoint`.
    pub fn new(endpoint: &str) -> Result<Self, OtlpError> {
        let url = traces_url(endpoint)?;
        let client = reqwest::Client::builder()
            .timeout(EXPORT_TIMEOUT)
            .build()
            .map_err(|error| OtlpError::Request(error.to_string()))?;
        Ok(Self { client, url })
    }

    /// Where batches are posted.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Post `spans` as one request; an empty batch sends nothing.
    pub async fn export(&self, spans: &[Span]) -> Result<(), OtlpError> {
        if spans.is_empty() {
            return Ok(());
        }
        let response = self
            .client
            .post(&self.url)
            .json(&encode(spans))
            .send()
            .await
            .map_err(|error| OtlpError::Request(error.without_url().to_string()))?;
        if !response.status().is_success() {
            return Err(OtlpError::Status(response.status().as_u16()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span() -> Span {
        Span {
            trace_id: [0xab; 16],
            span_id: [0x01; 8],
            parent_span_id: Some([0x02; 8]),
            name: "model.call".into(),
            start_unix_nanos: 1_000,
            end_unix_nanos: 2_500,
            attributes: vec![
                ("gen_ai.request.model".into(), "stub".into()),
                ("gen_ai.usage.input_tokens".into(), 30_u64.into()),
                ("koteli.timed_out".into(), false.into()),
            ],
            error: true,
        }
    }

    #[test]
    fn a_span_encodes_as_otlp_json() {
        let body = encode(&[span()]);
        let resource = &body["resourceSpans"][0];
        assert_eq!(
            resource["resource"]["attributes"][0],
            json!({"key": "service.name", "value": {"stringValue": "kotelid"}})
        );
        let encoded = &resource["scopeSpans"][0]["spans"][0];
        assert_eq!(encoded["traceId"], "ab".repeat(16));
        assert_eq!(encoded["spanId"], "01".repeat(8));
        assert_eq!(encoded["parentSpanId"], "02".repeat(8));
        assert_eq!(encoded["startTimeUnixNano"], "1000");
        assert_eq!(encoded["endTimeUnixNano"], "2500");
        assert_eq!(encoded["status"]["code"], 2);
        assert_eq!(
            encoded["attributes"][1],
            json!({"key": "gen_ai.usage.input_tokens", "value": {"intValue": "30"}})
        );
        assert_eq!(
            encoded["attributes"][2]["value"],
            json!({"boolValue": false})
        );
    }

    #[test]
    fn a_root_span_has_no_parent_and_an_ok_span_no_status() {
        let root = Span {
            parent_span_id: None,
            error: false,
            ..span()
        };
        let encoded = &encode(&[root])["resourceSpans"][0]["scopeSpans"][0]["spans"][0];
        assert!(encoded.get("parentSpanId").is_none());
        assert!(encoded.get("status").is_none());
    }

    #[test]
    fn the_traces_url_appends_the_signal_path_and_refuses_non_http() {
        assert_eq!(
            traces_url("http://127.0.0.1:4318").unwrap(),
            "http://127.0.0.1:4318/v1/traces"
        );
        assert_eq!(
            traces_url("https://collector.example/").unwrap(),
            "https://collector.example/v1/traces"
        );
        for bad in ["", "127.0.0.1:4318", "ftp://host", "http://"] {
            assert!(traces_url(bad).is_err(), "{bad:?}");
        }
    }
}
