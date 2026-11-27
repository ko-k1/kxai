//! Stable application-service error categories mapped by transport adapters.

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DaemonApplicationError {
    #[error("{0}")]
    InvalidInput(String),
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Internal(String),
    /// The caller may not do this (a refused peer request, I-059 S2).
    #[error("{0}")]
    PermissionDenied(String),
}

impl DaemonApplicationError {
    /// The wire error code every transport reports for this category.
    ///
    /// WHY here: the HTTP and TCP adapters each mapped categories to codes and
    /// had to be kept in step by hand.
    pub fn protocol_code(&self) -> koteli_protocol::ProtocolErrorCode {
        match self {
            Self::InvalidInput(_) => koteli_protocol::ProtocolErrorCode::InvalidRequest,
            Self::NotFound(_) => koteli_protocol::ProtocolErrorCode::NotFound,
            Self::Internal(_) => koteli_protocol::ProtocolErrorCode::Internal,
            Self::PermissionDenied(_) => koteli_protocol::ProtocolErrorCode::PermissionDenied,
        }
    }

    pub fn message(&self) -> &str {
        match self {
            Self::InvalidInput(message)
            | Self::NotFound(message)
            | Self::Internal(message)
            | Self::PermissionDenied(message) => message,
        }
    }
}

#[cfg(test)]
mod tests {
    use koteli_protocol::ProtocolErrorCode;

    use super::DaemonApplicationError;

    #[test]
    fn every_category_has_one_wire_code() {
        let cases = [
            (
                DaemonApplicationError::InvalidInput("x".into()),
                ProtocolErrorCode::InvalidRequest,
            ),
            (
                DaemonApplicationError::NotFound("x".into()),
                ProtocolErrorCode::NotFound,
            ),
            (
                DaemonApplicationError::Internal("x".into()),
                ProtocolErrorCode::Internal,
            ),
        ];
        for (error, code) in cases {
            assert_eq!(error.protocol_code(), code, "{error:?}");
        }
    }

    #[test]
    fn task_ids_parse_or_report_invalid_input() {
        assert!(
            crate::daemon::parse_task_id(&koteli_shared::id::TaskId::new().to_string()).is_ok()
        );
        assert!(matches!(
            crate::daemon::parse_task_id("not-a-task"),
            Err(DaemonApplicationError::InvalidInput(message)) if message.starts_with("invalid task id")
        ));
    }
}
