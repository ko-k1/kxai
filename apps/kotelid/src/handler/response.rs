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

pub(super) async fn send_message(
    writer: &SharedWriter,
    message: &impl Serialize,
) -> Result<(), koteli_protocol::ProtocolError> {
    let mut writer = writer.lock().await;
    transport::send_frame(&mut *writer, message)
        .await
        .inspect_err(|error| error!("failed to send frame: {error}"))
}

pub(super) async fn send_response(
    writer: &SharedWriter,
    response: &ResponseEnvelope,
) -> Result<(), koteli_protocol::ProtocolError> {
    send_message(writer, response).await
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
///
/// The reply is boxed: a `ResponseEnvelope` is large enough that an unboxed
/// `Err` would bloat every `Ok` path.
pub(super) fn parse_params_or_reply<T: DeserializeOwned>(
    request: &RequestEnvelope,
) -> Result<T, Box<ResponseEnvelope>> {
    parse_params(request).map_err(|error| Box::new(params_error_response(request, error)))
}

pub(super) fn params_error_response(
    request: &RequestEnvelope,
    error: ParamsError,
) -> ResponseEnvelope {
    ResponseEnvelope::coded_err(request.id, ProtocolErrorCode::InvalidRequest, error.message)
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

pub(super) fn method_not_found_response(request: &RequestEnvelope) -> ResponseEnvelope {
    ResponseEnvelope::coded_err(
        request.id,
        ProtocolErrorCode::MethodNotFound,
        format!("unknown method: {}", request.method),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use koteli_protocol::RpcMethod;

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
