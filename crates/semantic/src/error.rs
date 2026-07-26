//! Experimental semantic capability errors.

/// Result returned by semantic operations that are not implemented yet.
pub type ExperimentalResult<T> = Result<T, ExperimentalError>;

/// Honest contract for semantic operations that are intentionally unavailable.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum ExperimentalError {
    #[error("experimental semantic operation `{operation}` is not implemented")]
    NotImplemented { operation: &'static str },
}

impl ExperimentalError {
    pub const fn not_implemented(operation: &'static str) -> Self {
        Self::NotImplemented { operation }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsupported_contract_names_the_operation() {
        let error = ExperimentalError::not_implemented("parse");

        assert_eq!(
            error.to_string(),
            "experimental semantic operation `parse` is not implemented"
        );
    }
}
