use serde::Serialize;
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::ProtocolError;

/// Maximum encoded JSON payload accepted by the length-prefixed frame codec.
pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

/// Bytes of the little-endian length that starts every frame.
const LENGTH_PREFIX_BYTES: usize = 4;

/// Encode and write one length-prefixed JSON frame.
///
/// WHY one write: a length written apart from its body made every frame on
/// a TCP socket with Nagle on wait for the peer's delayed ACK, about 40 ms
/// a direction on Linux (a request took 91 ms round trip, 0.22 ms of it
/// work). The body is encoded behind a reserved prefix so it is not copied.
pub async fn send_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    value: &impl Serialize,
) -> Result<(), ProtocolError> {
    let mut frame = vec![0_u8; LENGTH_PREFIX_BYTES];
    serde_json::to_writer(&mut frame, value)?;
    let len = frame.len() - LENGTH_PREFIX_BYTES;
    if len > MAX_FRAME_BYTES {
        return Err(ProtocolError::FrameTooLarge {
            len,
            max: MAX_FRAME_BYTES,
        });
    }
    frame[..LENGTH_PREFIX_BYTES].copy_from_slice(&(len as u32).to_le_bytes());
    writer.write_all(&frame).await?;
    Ok(())
}

/// Read one little-endian length-prefixed JSON frame.
///
/// EOF before any length bytes returns `None`. A truncated length/body is a
/// protocol I/O error and oversized bodies are rejected before allocation.
pub async fn recv_frame<R: AsyncRead + Unpin>(
    reader: &mut R,
) -> Result<Option<Value>, ProtocolError> {
    let mut len_buf = [0_u8; LENGTH_PREFIX_BYTES];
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

    /// Records every buffer handed to `poll_write`, accepting it whole.
    #[derive(Default)]
    struct RecordingWriter {
        writes: Vec<Vec<u8>>,
    }

    impl AsyncWrite for RecordingWriter {
        fn poll_write(
            mut self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
            buf: &[u8],
        ) -> std::task::Poll<std::io::Result<usize>> {
            self.writes.push(buf.to_vec());
            std::task::Poll::Ready(Ok(buf.len()))
        }

        fn poll_flush(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::task::Poll::Ready(Ok(()))
        }

        fn poll_shutdown(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::task::Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn a_frame_reaches_the_writer_in_one_write() {
        let mut writer = RecordingWriter::default();
        send_frame(&mut writer, &serde_json::json!({"ok": true}))
            .await
            .unwrap();

        let body = br#"{"ok":true}"#;
        let mut expected = (body.len() as u32).to_le_bytes().to_vec();
        expected.extend_from_slice(body);
        assert_eq!(writer.writes, vec![expected]);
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
