/// Failures produced while encoding or decoding daemon protocol frames.
#[derive(Debug, thiserror::Error)]
pub enum ProtocolError {
    /// The underlying byte stream could not be read or written completely.
    #[error("protocol I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// A frame payload was not valid JSON.
    #[error("protocol JSON error: {0}")]
    Json(#[from] serde_json::Error),
    /// A declared or encoded frame exceeded [`crate::frame::MAX_FRAME_BYTES`].
    #[error("frame too large: {len} bytes exceeds {max}")]
    FrameTooLarge { len: usize, max: usize },
}
