use serde::Serialize;
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use kxai_shared::protocol::{EventFrame, RequestEnvelope, ResponseEnvelope};

use crate::error::ClientError;

// ponytail: one shared cap; make it configurable only if real payloads hit it.
pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

/// Send a length-prefixed JSON frame to any async writer.
pub async fn send_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    value: &impl Serialize,
) -> Result<(), ClientError> {
    let json = serde_json::to_vec(value)?;
    if json.len() > MAX_FRAME_BYTES {
        return Err(ClientError::FrameTooLarge {
            len: json.len(),
            max: MAX_FRAME_BYTES,
        });
    }
    let len = json.len() as u32;
    writer.write_all(&len.to_le_bytes()).await?;
    writer.write_all(&json).await?;
    Ok(())
}

/// Convenience wrapper: send frame to a `&mut TcpStream`.
pub async fn send_frame_tcp(
    stream: &mut tokio::net::TcpStream,
    value: &impl Serialize,
) -> Result<(), ClientError> {
    send_frame(stream, value).await
}

/// Send frame to a raw writer reference (used by daemon with `&mut WriteHalf`).
pub async fn send_frame_raw<W: AsyncWrite + Unpin>(
    writer: &mut W,
    value: &impl Serialize,
) -> Result<(), ClientError> {
    send_frame(writer, value).await
}

/// Read a length-prefixed JSON frame from any async reader. Returns `None` on EOF.
pub async fn recv_frame<R: AsyncRead + Unpin>(
    reader: &mut R,
) -> Result<Option<Value>, ClientError> {
    let mut len_buf = [0u8; 4];
    match reader.read_exact(&mut len_buf).await {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
            return Ok(None);
        }
        Err(e) => return Err(e.into()),
    }
    let len = u32::from_le_bytes(len_buf) as usize;
    if len > MAX_FRAME_BYTES {
        return Err(ClientError::FrameTooLarge {
            len,
            max: MAX_FRAME_BYTES,
        });
    }
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf).await?;
    let value: Value = serde_json::from_slice(&buf)?;
    Ok(Some(value))
}

/// Read a frame from a `BufReader<ReadHalf<TcpStream>>` (used by daemon).
pub async fn recv_frame_stream<R: AsyncRead + Unpin>(
    reader: &mut R,
) -> Result<Option<Value>, ClientError> {
    recv_frame(reader).await
}

/// Send a request and wait for the matching response by ID.
pub async fn request(
    stream: &mut tokio::net::TcpStream,
    envelope: &RequestEnvelope,
) -> Result<ResponseEnvelope, ClientError> {
    send_frame(stream, envelope).await?;
    loop {
        let frame = recv_frame(stream).await?;
        match frame {
            Some(val) => {
                let resp: ResponseEnvelope = serde_json::from_value(val)?;
                if resp.id == envelope.id {
                    return Ok(resp);
                }
                // Non-matching ID — likely an event or old response; skip.
            }
            None => return Err(ClientError::ConnectionClosed),
        }
    }
}

/// Read the next event frame from a subscribe stream.
pub async fn recv_event(
    stream: &mut tokio::net::TcpStream,
) -> Result<Option<EventFrame>, ClientError> {
    let frame = recv_frame(stream).await?;
    match frame {
        Some(val) => match serde_json::from_value::<EventFrame>(val) {
            Ok(event) => Ok(Some(event)),
            Err(_) => Err(ClientError::UnexpectedResponse),
        },
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncWriteExt, duplex};

    #[tokio::test]
    async fn recv_frame_rejects_oversized_length_before_body() {
        let (mut tx, mut rx) = duplex(8);
        tx.write_all(&((MAX_FRAME_BYTES as u32 + 1).to_le_bytes()))
            .await
            .unwrap();
        drop(tx);

        let err = recv_frame(&mut rx).await.unwrap_err();
        assert!(matches!(
            err,
            ClientError::FrameTooLarge {
                len,
                max: MAX_FRAME_BYTES
            } if len == MAX_FRAME_BYTES + 1
        ));
    }

    #[tokio::test]
    async fn recv_frame_accepts_valid_json() {
        let (mut tx, mut rx) = duplex(1024);
        send_frame(&mut tx, &serde_json::json!({ "ok": true }))
            .await
            .unwrap();

        let value = recv_frame(&mut rx).await.unwrap().unwrap();
        assert_eq!(value["ok"], true);
    }
}
