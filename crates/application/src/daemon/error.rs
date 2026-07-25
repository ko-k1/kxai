//! Stable application-service error categories mapped by transport adapters.

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DaemonApplicationError {
    #[error("{0}")]
    InvalidInput(String),
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Internal(String),
}

impl DaemonApplicationError {
    pub fn message(&self) -> &str {
        match self {
            Self::InvalidInput(message) | Self::NotFound(message) | Self::Internal(message) => {
                message
            }
        }
    }
}
