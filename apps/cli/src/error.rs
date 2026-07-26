use std::process::ExitCode;

/// Stable top-level CLI failure categories.
#[derive(Debug, thiserror::Error)]
pub enum CliError {
    #[error("{0}")]
    InvalidInput(String),
    #[error("{0}")]
    Unavailable(String),
    #[error("{0}")]
    Unsupported(String),
    #[error("{0}")]
    OperationFailed(String),
    #[error("{0}")]
    Internal(#[source] anyhow::Error),
}

impl CliError {
    pub const fn exit_status(&self) -> u8 {
        match self {
            Self::Internal(_) => 1,
            Self::InvalidInput(_) => 2,
            Self::Unavailable(_) => 3,
            Self::Unsupported(_) => 4,
            Self::OperationFailed(_) => 5,
        }
    }

    pub fn exit_code(&self) -> ExitCode {
        ExitCode::from(self.exit_status())
    }

    pub fn internal(error: impl Into<anyhow::Error>) -> Self {
        Self::Internal(error.into())
    }
}

impl From<anyhow::Error> for CliError {
    fn from(error: anyhow::Error) -> Self {
        Self::Internal(error)
    }
}

impl From<std::io::Error> for CliError {
    fn from(error: std::io::Error) -> Self {
        Self::internal(error)
    }
}

pub type CliResult<T> = Result<T, CliError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failure_categories_have_stable_distinct_exit_statuses() {
        assert_eq!(CliError::Internal(anyhow::anyhow!("bug")).exit_status(), 1);
        assert_eq!(CliError::InvalidInput("bad input".into()).exit_status(), 2);
        assert_eq!(CliError::Unavailable("offline".into()).exit_status(), 3);
        assert_eq!(
            CliError::Unsupported("not implemented".into()).exit_status(),
            4
        );
        assert_eq!(
            CliError::OperationFailed("task failed".into()).exit_status(),
            5
        );
    }
}
