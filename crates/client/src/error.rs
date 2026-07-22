use kxai_shared::protocol::ChatFailure;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ClientError {
    #[error("daemon not found: {0}")]
    DaemonNotFound(String),

    #[error("connection refused: {0}")]
    ConnectionRefused(String),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("daemon error: {0}")]
    Daemon(String),

    #[error("daemon chat error: {0}")]
    Chat(Box<ChatFailure>),

    #[error("frame too large: {len} bytes exceeds {max}")]
    FrameTooLarge { len: usize, max: usize },

    #[error("unexpected response type")]
    UnexpectedResponse,

    #[error("connection closed")]
    ConnectionClosed,
}

impl From<ChatFailure> for ClientError {
    fn from(failure: ChatFailure) -> Self {
        Self::Chat(Box::new(failure))
    }
}
