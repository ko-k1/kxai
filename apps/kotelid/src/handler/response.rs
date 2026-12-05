use koteli_application::daemon::DaemonApplicationError;
use koteli_protocol::frame as transport;
use koteli_protocol::{
    CURRENT_PROTOCOL_VERSION, LEGACY_PROTOCOL_VERSION, ProtocolErrorCode, RequestEnvelope,
    ResponseEnvelope,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use tracing::error;

use super::SharedWriter;

#[derive(Debug)]
pub(super) struct ParamsError {
    message: String,
}

impl ParamsError {
    pub(super) fn message(&self) -> &str {
        &self.message
    }
}

/// A handler's answer: `Err` is a refusal it settled on early, such as
/// invalid parameters, so `?` can return it. Both sides are sent as is.
///
/// The refusal is boxed: a `ResponseEnvelope` is large enough that an
/// unboxed `Err` would bloat every `Ok` path.
pub(super) type Reply = Result<ResponseEnvelope, Box<ResponseEnvelope>>;

/// The response a [`Reply`] sends.
pub(super) fn into_response(reply: Reply) -> ResponseEnvelope {
    reply.unwrap_or_else(|refusal| *refusal)
}

pub(super) async fn send_message(
    writer: &SharedWriter,
    message: &impl Serialize,
) -> Result<(), koteli_protocol::ProtocolError> {
    let mut writer = writer.lock().await;
    transport::send_frame(&mut *writer, message)
        .await
        .inspect_err(|error| error!("failed to send frame: {error}"))
}

/// A use case's answer: its value, or its error's code and message.
pub(super) fn reply<T: Serialize>(
    request_id: u64,
    result: Result<T, DaemonApplicationError>,
) -> ResponseEnvelope {
    match result {
        Ok(value) => serialized_response(request_id, value),
        Err(error) => service_error_response(request_id, error),
    }
}

pub(super) fn serialized_response(request_id: u64, value: impl Serialize) -> ResponseEnvelope {
    match serde_json::to_value(value) {
        Ok(value) => ResponseEnvelope::ok(request_id, value),
        Err(error) => {
            error!(request_id, %error, "failed to serialize response");
            ResponseEnvelope::coded_err(
                request_id,
                ProtocolErrorCode::Internal,
                "internal response serialization failure",
            )
        }
    }
}

pub(super) fn parse_params<T: DeserializeOwned>(
    request: &RequestEnvelope,
) -> Result<T, ParamsError> {
    serde_json::from_value(request.params.clone()).map_err(|error| ParamsError {
        message: format!("invalid {} parameters: {error}", request.method),
    })
}

/// Parse the request's params, or produce the invalid-request reply to send.
pub(super) fn parse_params_or_reply<T: DeserializeOwned>(
    request: &RequestEnvelope,
) -> Result<T, Box<ResponseEnvelope>> {
    parse_params(request).map_err(|error| {
        Box::new(ResponseEnvelope::coded_err(
            request.id,
            ProtocolErrorCode::InvalidRequest,
            error.message,
        ))
    })
}

/// [`parse_params_or_reply`] for params whose every field is optional:
/// `null` params, a request without any, mean the defaults.
pub(super) fn parse_optional_params_or_reply<T: DeserializeOwned + Default>(
    request: &RequestEnvelope,
) -> Result<T, Box<ResponseEnvelope>> {
    if request.params.is_null() {
        Ok(T::default())
    } else {
        parse_params_or_reply(request)
    }
}

pub(super) fn unsupported_version_response(request: &RequestEnvelope) -> Option<ResponseEnvelope> {
    (!request.is_supported()).then(|| {
        ResponseEnvelope::coded_err(
            request.id,
            ProtocolErrorCode::InvalidRequest,
            format!(
                "unsupported protocol version {}; supported versions are {} and {}",
                request.protocol_version, LEGACY_PROTOCOL_VERSION, CURRENT_PROTOCOL_VERSION
            ),
        )
    })
}

pub(super) fn service_error_response(
    request_id: u64,
    error: DaemonApplicationError,
) -> ResponseEnvelope {
    ResponseEnvelope::coded_err(request_id, error.protocol_code(), error.to_string())
}

/// An unknown method, or one this protocol removed: a removed method's
/// caller learns what to do instead (for one migration release).
pub(super) fn method_not_found_response(request: &RequestEnvelope) -> ResponseEnvelope {
    let message = koteli_protocol::removed_method_guidance(&request.method)
        .unwrap_or_else(|| format!("unknown method: {}", request.method));
    ResponseEnvelope::coded_err(request.id, ProtocolErrorCode::MethodNotFound, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use koteli_protocol::RpcMethod;

    #[test]
    fn a_removed_method_answers_with_guidance() {
        let removed = RequestEnvelope::new(3, "submit_task", serde_json::json!({}));
        let response = method_not_found_response(&removed);
        assert_eq!(response.error_code, Some(ProtocolErrorCode::MethodNotFound));
        let message = response.error.as_deref().unwrap();
        assert!(message.contains("tasks are created by agents"), "{message}");

        let unknown = RequestEnvelope::new(4, "nope", serde_json::Value::Null);
        assert_eq!(
            method_not_found_response(&unknown).error.as_deref(),
            Some("unknown method: nope")
        );
    }

    #[test]
    fn accepts_legacy_and_current_versions_but_rejects_unknown_versions() {
        let mut legacy = RequestEnvelope::new(
            1,
            RpcMethod::DaemonStatus.to_string(),
            serde_json::Value::Null,
        );
        legacy.protocol_version = LEGACY_PROTOCOL_VERSION;
        assert!(unsupported_version_response(&legacy).is_none());

        let mut unsupported = RequestEnvelope::new(
            2,
            RpcMethod::DaemonStatus.to_string(),
            serde_json::Value::Null,
        );
        unsupported.protocol_version = CURRENT_PROTOCOL_VERSION + 1;
        let response = unsupported_version_response(&unsupported).unwrap();

        assert_eq!(response.error_code, Some(ProtocolErrorCode::InvalidRequest));
        assert!(
            response
                .error
                .as_deref()
                .unwrap()
                .contains("unsupported protocol version")
        );
    }

    #[test]
    fn application_errors_have_stable_protocol_codes() {
        let cases = [
            (
                DaemonApplicationError::InvalidInput("bad".into()),
                ProtocolErrorCode::InvalidRequest,
            ),
            (
                DaemonApplicationError::NotFound("gone".into()),
                ProtocolErrorCode::NotFound,
            ),
            (
                DaemonApplicationError::Internal("failed".into()),
                ProtocolErrorCode::Internal,
            ),
        ];

        for (error, expected) in cases {
            assert_eq!(service_error_response(1, error).error_code, Some(expected));
        }
    }
}
