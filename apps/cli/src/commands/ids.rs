use std::str::FromStr;

use koteli_shared::id::{AgentId, TaskId};

use crate::error::{CliError, CliResult};

/// WHY: task and agent id parsing lived in three handlers with subtly
/// different rules (task trimmed whitespace and kept the parse error, agent
/// did neither); one generic core keeps invalid-id handling consistent.
fn parse_id<T>(value: &str, kind: &str) -> CliResult<T>
where
    T: FromStr,
    T::Err: std::fmt::Display,
{
    value
        .trim()
        .parse()
        .map_err(|error| CliError::InvalidInput(format!("invalid {kind} id: {error}")))
}

pub(crate) fn parse_task_id(value: &str) -> CliResult<TaskId> {
    parse_id(value, "task")
}

pub(crate) fn parse_agent_id(value: &str) -> CliResult<AgentId> {
    parse_id(value, "agent")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_ids_parse_despite_surrounding_whitespace() {
        let task_id = TaskId::new();
        let agent_id = AgentId::new();

        assert_eq!(parse_task_id(&format!("  {task_id}  ")).unwrap(), task_id);
        assert_eq!(
            parse_agent_id(&format!("  {agent_id}  ")).unwrap(),
            agent_id
        );
    }

    #[test]
    fn malformed_ids_are_invalid_input_without_gateway_access() {
        let task_error = parse_task_id("not-a-task").unwrap_err();
        assert!(matches!(task_error, CliError::InvalidInput(_)));
        assert_eq!(task_error.exit_status(), 2);

        let agent_error = parse_agent_id("not-an-agent").unwrap_err();
        assert!(matches!(agent_error, CliError::InvalidInput(_)));
        assert_eq!(agent_error.exit_status(), 2);
    }
}
