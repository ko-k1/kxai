use koteli_protocol::{RequestEnvelope, ResponseEnvelope, RpcMethod, frame};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncWrite};

use crate::error::{ClientError, ProtocolViolation};

pub(crate) async fn send_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    value: &impl Serialize,
) -> Result<(), ClientError> {
    frame::send_frame(writer, value).await.map_err(Into::into)
}

pub(crate) async fn recv_frame<R: AsyncRead + Unpin>(
    reader: &mut R,
) -> Result<Option<Value>, ClientError> {
    frame::recv_frame(reader).await.map_err(Into::into)
}

pub(crate) fn decode_response(
    value: Value,
    expected_id: u64,
) -> Result<ResponseEnvelope, ClientError> {
    let response = serde_json::from_value::<ResponseEnvelope>(value).map_err(|_| {
        ProtocolViolation::UnexpectedFrame {
            expected: "response envelope",
        }
    })?;
    if response.id != expected_id {
        return Err(ProtocolViolation::ResponseIdMismatch {
            expected: expected_id,
            received: response.id,
        }
        .into());
    }
    if !response.is_supported() {
        return Err(ProtocolViolation::UnsupportedProtocolVersion {
            received: response.protocol_version,
        }
        .into());
    }
    Ok(response)
}

pub(crate) async fn receive_response<R: AsyncRead + Unpin>(
    reader: &mut R,
    expected_id: u64,
) -> Result<ResponseEnvelope, ClientError> {
    let Some(value) = recv_frame(reader).await? else {
        return Err(ClientError::ConnectionClosed);
    };
    decode_response(value, expected_id)
}

pub(crate) async fn request<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    envelope: &RequestEnvelope,
) -> Result<ResponseEnvelope, ClientError> {
    send_frame(stream, envelope).await?;
    receive_response(stream, envelope.id).await
}

pub(crate) fn response_result<T: DeserializeOwned>(
    response: ResponseEnvelope,
    method: RpcMethod,
) -> Result<T, ClientError> {
    if let Some(details) = response.error_details {
        return Err(ClientError::from(details));
    }
    if let Some(error) = response.error {
        return Err(ClientError::Daemon {
            code: response.error_code,
            message: error,
        });
    }
    let method = method.to_string();
    let value = response
        .result
        .ok_or_else(|| ProtocolViolation::MissingResult {
            method: method.clone(),
        })?;
    serde_json::from_value(value).map_err(|error| {
        ProtocolViolation::InvalidResult {
            method,
            message: error.to_string(),
        }
        .into()
    })
}

#[cfg(test)]
mod tests {
    use koteli_protocol::{CURRENT_PROTOCOL_VERSION, ResponseEnvelope, frame::MAX_FRAME_BYTES};
    use tokio::io::{AsyncWriteExt, duplex};

    use super::*;

    #[tokio::test]
    async fn recv_frame_rejects_oversized_length_before_body() {
        let (mut writer, mut reader) = duplex(8);
        writer
            .write_all(&((MAX_FRAME_BYTES as u32 + 1).to_le_bytes()))
            .await
            .unwrap();
        drop(writer);

        let error = recv_frame(&mut reader).await.unwrap_err();
        assert!(matches!(
            error,
            ClientError::FrameTooLarge {
                len,
                max: MAX_FRAME_BYTES
            } if len == MAX_FRAME_BYTES + 1
        ));
    }

    #[tokio::test]
    async fn recv_frame_accepts_valid_json() {
        let (mut writer, mut reader) = duplex(1024);
        send_frame(&mut writer, &serde_json::json!({ "ok": true }))
            .await
            .unwrap();

        let value = recv_frame(&mut reader).await.unwrap().unwrap();
        assert_eq!(value["ok"], true);
    }

    #[tokio::test]
    async fn request_rejects_a_mismatched_response_id() {
        let (mut client, mut server) = duplex(1024);
        let server = tokio::spawn(async move {
            let request: RequestEnvelope =
                serde_json::from_value(recv_frame(&mut server).await.unwrap().unwrap()).unwrap();
            send_frame(
                &mut server,
                &ResponseEnvelope::ok(request.id + 1, serde_json::json!({})),
            )
            .await
            .unwrap();
        });
        let envelope = RequestEnvelope::new(41, RpcMethod::DaemonStatus.to_string(), Value::Null);

        let error = request(&mut client, &envelope).await.unwrap_err();

        assert!(matches!(
            error,
            ClientError::ProtocolViolation(ProtocolViolation::ResponseIdMismatch {
                expected: 41,
                received: 42
            })
        ));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn request_rejects_a_non_response_frame() {
        let (mut client, mut server) = duplex(1024);
        let server = tokio::spawn(async move {
            let _ = recv_frame(&mut server).await.unwrap().unwrap();
            send_frame(
                &mut server,
                &serde_json::json!({"subscription_id": 3, "cursor": 1}),
            )
            .await
            .unwrap();
        });
        let envelope = RequestEnvelope::new(7, RpcMethod::DaemonStatus.to_string(), Value::Null);

        let error = request(&mut client, &envelope).await.unwrap_err();

        assert!(matches!(
            error,
            ClientError::ProtocolViolation(ProtocolViolation::UnexpectedFrame {
                expected: "response envelope"
            })
        ));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn request_rejects_an_unknown_response_version() {
        let (mut client, mut server) = duplex(1024);
        let server = tokio::spawn(async move {
            let request: RequestEnvelope =
                serde_json::from_value(recv_frame(&mut server).await.unwrap().unwrap()).unwrap();
            let mut response = ResponseEnvelope::ok(request.id, serde_json::json!({}));
            response.protocol_version = CURRENT_PROTOCOL_VERSION + 1;
            send_frame(&mut server, &response).await.unwrap();
        });
        let envelope = RequestEnvelope::new(9, RpcMethod::DaemonStatus.to_string(), Value::Null);

        let error = request(&mut client, &envelope).await.unwrap_err();

        assert!(matches!(
            error,
            ClientError::ProtocolViolation(ProtocolViolation::UnsupportedProtocolVersion { .. })
        ));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn request_reports_disconnect_before_response() {
        let (mut client, mut server) = duplex(1024);
        let server = tokio::spawn(async move {
            let _ = recv_frame(&mut server).await.unwrap().unwrap();
        });
        let envelope = RequestEnvelope::new(11, RpcMethod::DaemonStatus.to_string(), Value::Null);

        let error = request(&mut client, &envelope).await.unwrap_err();

        assert!(matches!(error, ClientError::ConnectionClosed));
        server.await.unwrap();
    }

    #[test]
    fn response_result_rejects_a_missing_typed_result() {
        let mut response = ResponseEnvelope::ok(12, serde_json::json!("unused"));
        response.result = None;

        let error = response_result::<String>(response, RpcMethod::DaemonStatus).unwrap_err();

        assert!(matches!(
            error,
            ClientError::ProtocolViolation(ProtocolViolation::MissingResult { method })
                if method == RpcMethod::DaemonStatus.as_str()
        ));
    }

    #[test]
    fn response_result_rejects_an_invalid_typed_result() {
        let response = ResponseEnvelope::ok(13, serde_json::json!({ "not": "a string" }));

        let error = response_result::<String>(response, RpcMethod::DaemonStatus).unwrap_err();

        assert!(matches!(
            error,
            ClientError::ProtocolViolation(ProtocolViolation::InvalidResult { method, .. })
                if method == RpcMethod::DaemonStatus.as_str()
        ));
    }

    #[test]
    fn response_result_preserves_daemon_error_codes() {
        let response = ResponseEnvelope::coded_err(
            14,
            koteli_protocol::ProtocolErrorCode::NotFound,
            "task missing",
        );

        let error = response_result::<String>(response, RpcMethod::GetTask).unwrap_err();

        assert!(matches!(
            error,
            ClientError::Daemon {
                code: Some(koteli_protocol::ProtocolErrorCode::NotFound),
                message
            } if message == "task missing"
        ));
    }

    #[tokio::test]
    async fn recv_frame_rejects_malformed_json_body() {
        let (mut writer, mut reader) = duplex(8);
        writer.write_all(&1_u32.to_le_bytes()).await.unwrap();
        writer.write_all(b"{").await.unwrap();

        let error = recv_frame(&mut reader).await.unwrap_err();

        assert!(matches!(error, ClientError::Json(_)));
    }
}
