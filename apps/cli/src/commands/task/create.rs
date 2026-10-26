//! `koteli-cli task create` was removed: only agents create tasks (ADR-0012).
//! For one migration release the command still parses any old invocation and
//! says what to do instead, exiting with the invalid-input status.

use koteli_protocol::TASKS_COME_FROM_AGENTS;

use crate::error::{CliError, CliResult};

pub(super) fn task_create_removed() -> CliResult<()> {
    Err(CliError::InvalidInput(format!(
        "`koteli-cli task create` was removed: {TASKS_COME_FROM_AGENTS}. \
         See docs/migrations/2026-10-session-owned-tasks.md"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creating_a_task_is_refused_with_guidance() {
        let error = task_create_removed().unwrap_err();
        assert!(matches!(error, CliError::InvalidInput(_)));
        assert!(
            error.to_string().contains("tasks are created by agents"),
            "{error}"
        );
    }
}
