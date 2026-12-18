use std::path::PathBuf;

use koteli_protocol::{ChatFailure, EventGap, ProtocolErrorCode};
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ProtocolViolation {
    #[error("expected {expected}, received a different frame type")]
    UnexpectedFrame { expected: &'static str },

    #[error("response ID mismatch: expected {expected}, received {received}")]
    ResponseIdMismatch { expected: u64, received: u64 },

    #[error("subscription ID mismatch: expected {expected}, received {received}")]
    SubscriptionIdMismatch { expected: u64, received: u64 },

    #[error("chat delta ID mismatch: expected {expected}, received {received}")]
    ChatDeltaIdMismatch { expected: u64, received: u64 },

    #[error("chat session mismatch: expected {expected}, received {received}")]
    ChatSessionIdMismatch { expected: String, received: String },

    #[error("chat session cursor mismatch: expected {expected}, received {received}")]
    ChatSessionCursorMismatch { expected: u64, received: u64 },

    #[error("unsupported response protocol version {received}")]
    UnsupportedProtocolVersion { received: u16 },

    #[error("{method} response omitted its result")]
    MissingResult { method: String },

    #[error("invalid {method} result: {message}")]
    InvalidResult { method: String, message: String },
}

#[derive(Debug, Error)]
pub enum ClientError {
    #[error("daemon not found: {0}")]
    DaemonNotFound(String),

    /// A daemon answered at `authority` and refused this client: no token,
    /// or one it does not take (I-101 M3).
    #[error("{authority} refused this client: {reason}")]
    Refused { authority: String, reason: String },

    #[error("connection refused: {0}")]
    ConnectionRefused(String),

    #[error("invalid daemon endpoint {endpoint}: {reason}")]
    InvalidEndpoint { endpoint: String, reason: String },

    #[error("unsupported daemon endpoint schema {version}; maximum supported is {maximum}")]
    UnsupportedEndpointVersion { version: u16, maximum: u16 },

    #[error("failed to {operation} daemon endpoint file {path}: {source}")]
    EndpointFile {
        operation: &'static str,
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("invalid daemon endpoint file {path}: {reason}")]
    InvalidEndpointFile { path: PathBuf, reason: String },

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("daemon error: {message}")]
    Daemon {
        code: Option<ProtocolErrorCode>,
        message: String,
    },

    #[error("daemon chat error: {0}")]
    Chat(Box<ChatFailure>),

    #[error("event stream requires snapshot resynchronization: {0:?}")]
    EventGap(Box<EventGap>),

    #[error("frame too large: {len} bytes exceeds {max}")]
    FrameTooLarge { len: usize, max: usize },

    #[error("protocol violation: {0}")]
    ProtocolViolation(#[from] ProtocolViolation),

    #[error("connection closed")]
    ConnectionClosed,
}

impl ClientError {
    /// The line a client shows when connecting failed: a daemon that
    /// answered and refused this client is named so, with how to get a token
    /// it takes; anything else is a daemon not reachable (I-101 M3).
    /// `remote` names a stored remote daemon.
    pub fn connect_failure(&self, remote: Option<&str>) -> String {
        match self {
            Self::Refused { authority, reason } => {
                koteli_protocol::wording::daemon_refused(remote, authority, reason)
            }
            error => koteli_protocol::daemon_not_reachable(remote, &error.to_string()),
        }
    }
}

impl From<ChatFailure> for ClientError {
    fn from(failure: ChatFailure) -> Self {
        Self::Chat(Box::new(failure))
    }
}

impl From<koteli_protocol::ProtocolError> for ClientError {
    fn from(error: koteli_protocol::ProtocolError) -> Self {
        match error {
            koteli_protocol::ProtocolError::Io(error) => Self::Io(error),
            koteli_protocol::ProtocolError::Json(error) => Self::Json(error),
            koteli_protocol::ProtocolError::FrameTooLarge { len, max } => {
                Self::FrameTooLarge { len, max }
            }
        }
    }
}
