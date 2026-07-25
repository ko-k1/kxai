use serde::Serialize;
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::ProtocolError;

/// Maximum encoded JSON payload accepted by the length-prefixed frame codec.
pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

/// Encode and write one length-prefixed JSON frame.
pub async fn send_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    value: &impl Serialize,
) -> Result<(), ProtocolError> {
    let json = serde_json::to_vec(value)?;
    if json.len() > MAX_FRAME_BYTES {
        return Err(ProtocolError::FrameTooLarge {
            len: json.len(),
            max: MAX_FRAME_BYTES,
        });
    }
    writer.write_all(&(json.len() as u32).to_le_bytes()).await?;
    writer.write_all(&json).await?;
    Ok(())
}

/// Read one little-endian length-prefixed JSON frame.
///
/// EOF before any length bytes returns `None`. A truncated length/body is a
/// protocol I/O error and oversized bodies are rejected before allocation.
pub async fn recv_frame<R: AsyncRead + Unpin>(
    reader: &mut R,
) -> Result<Option<Value>, ProtocolError> {
    let mut len_buf = [0_u8; 4];
    match reader.read_exact(&mut len_buf[..1]).await {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error.into()),
    }
    reader.read_exact(&mut len_buf[1..]).await?;
    let len = u32::from_le_bytes(len_buf) as usize;
    if len > MAX_FRAME_BYTES {
        return Err(ProtocolError::FrameTooLarge {
            len,
            max: MAX_FRAME_BYTES,
        });
    }
    let mut body = vec![0_u8; len];
    reader.read_exact(&mut body).await?;
    Ok(Some(serde_json::from_slice(&body)?))
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncWriteExt, duplex};

    use super::*;

    #[tokio::test]
    async fn rejects_oversized_length_before_allocating_body() {
        let (mut tx, mut rx) = duplex(8);
        tx.write_all(&((MAX_FRAME_BYTES as u32 + 1).to_le_bytes()))
            .await
            .unwrap();
        drop(tx);

        let error = recv_frame(&mut rx).await.unwrap_err();
        assert!(matches!(
            error,
            ProtocolError::FrameTooLarge {
                len,
                max: MAX_FRAME_BYTES
            } if len == MAX_FRAME_BYTES + 1
        ));
    }

    #[tokio::test]
    async fn rejects_a_truncated_length_prefix_as_io_failure() {
        let (mut tx, mut rx) = duplex(8);
        tx.write_all(&[1, 0]).await.unwrap();
        drop(tx);

        let error = recv_frame(&mut rx).await.unwrap_err();
        assert!(matches!(error, ProtocolError::Io(_)));
    }

    #[tokio::test]
    async fn clean_eof_before_a_frame_returns_none() {
        let (tx, mut rx) = duplex(8);
        drop(tx);

        assert!(recv_frame(&mut rx).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn roundtrips_json_without_changing_wire_shape() {
        let (mut tx, mut rx) = duplex(1024);
        send_frame(&mut tx, &serde_json::json!({"ok": true}))
            .await
            .unwrap();

        assert_eq!(recv_frame(&mut rx).await.unwrap().unwrap()["ok"], true);
    }
}
