use koteli_protocol::{TaskCheck, TaskSummary};
use koteli_shared::id::TaskId;

use crate::error::CliResult;
use crate::gateway::TaskGateway;
use crate::output::format::{self, OutputFormat};

pub(super) async fn list_tasks(
    gateway: &mut impl TaskGateway,
    output: OutputFormat,
) -> CliResult<String> {
    let tasks = gateway.list_tasks().await?;
    match output {
        OutputFormat::Text => render_task_list(tasks),
        OutputFormat::Json => format::render_json(&tasks),
    }
}

fn render_task_list(tasks: Vec<TaskSummary>) -> CliResult<String> {
    if tasks.is_empty() {
        return Ok("No tasks.\n".into());
    }
    // Child tasks follow their parent, indented; the session column names
    // the chat session the task belongs to (ADR-0012).
    let rows = koteli_protocol::task_tree(&tasks)
        .into_iter()
        .map(|(depth, task)| {
            let description = if depth == 0 {
                task.description.clone()
            } else {
                format!("{}└ {}", "  ".repeat(depth - 1), task.description)
            };
            vec![
                task.id.clone(),
                task.session_label(),
                description,
                task.kind.clone(),
                task.state.clone(),
                task.verification_label().to_owned(),
            ]
        })
        .collect::<Vec<_>>();
    Ok(format::render_table(
        &[
            "ID",
            "Session",
            "Description",
            "Kind",
            "State",
            "Verification",
        ],
        &rows,
    ))
}

/// The longest check message the status table shows.
const CHECK_MESSAGE_MAX_CHARS: usize = 200;

/// A check's status row value: its status and, when it has one, its
/// message, cut to [`CHECK_MESSAGE_MAX_CHARS`].
fn check_value(check: &TaskCheck) -> String {
    let Some(message) = check.message.as_deref() else {
        return check.status.clone();
    };
    let mut cut: String = message.chars().take(CHECK_MESSAGE_MAX_CHARS).collect();
    if cut.len() < message.len() {
        cut.push('…');
    }
    format!("{} ({})", check.status, cut.replace('\n', " "))
}

pub(super) async fn task_status(
    gateway: &mut impl TaskGateway,
    task_id: &TaskId,
    output: OutputFormat,
) -> CliResult<String> {
    let summary = gateway.get_task(task_id).await?;
    if output == OutputFormat::Json {
        return format::render_json(&summary);
    }
    let verification = summary.verification_label().to_owned();
    let mut rows = vec![
        vec!["Task ID".into(), summary.id],
        vec!["Description".into(), summary.description],
        vec!["Kind".into(), summary.kind],
        vec!["State".into(), summary.state],
        vec![
            "Session".into(),
            summary.session.unwrap_or_else(|| "-".into()),
        ],
        vec![
            "Parent".into(),
            summary.parent_id.unwrap_or_else(|| "-".into()),
        ],
        // WHY "low" for none: the daemon names a risk only above low.
        vec!["Risk".into(), summary.risk.unwrap_or_else(|| "low".into())],
        vec!["Verification".into(), verification],
    ];
    rows.extend(
        summary
            .checks
            .iter()
            .map(|check| vec![format!("Check {}", check.name), check_value(check)]),
    );
    Ok(format::render_table(&["Field", "Value"], &rows))
}

pub(super) async fn cancel_task(
    gateway: &mut impl TaskGateway,
    task_id: &TaskId,
    output: OutputFormat,
) -> CliResult<String> {
    gateway.cancel_task(task_id).await?;
    match output {
        OutputFormat::Text => Ok(format!("Cancellation request sent for task {task_id}\n")),
        OutputFormat::Json => format::render_json(&serde_json::json!({
            "task_id": task_id.to_string(),
            "action": "cancellation_requested"
        })),
    }
}

pub(super) async fn retry_task(
    gateway: &mut impl TaskGateway,
    task_id: &TaskId,
    output: OutputFormat,
) -> CliResult<String> {
    // WHY print the new id: a retry is a new task, and only its id lets you
    // follow it with `trace` or `task status`.
    let new_task_id = gateway.retry_task(task_id).await?;
    match output {
        OutputFormat::Text => Ok(format!("Retried task {task_id} as {new_task_id}\n")),
        OutputFormat::Json => format::render_json(&serde_json::json!({
            "task_id": task_id.to_string(),
            "action": "retry_requested",
            "new_task_id": new_task_id.to_string(),
        })),
    }
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;

    use crate::error::CliError;

    use super::*;

    struct FakeTaskGateway {
        tasks: Vec<TaskSummary>,
        cancelled: Vec<TaskId>,
        retried: Vec<TaskId>,
        retry_as: TaskId,
    }

    struct FailingTaskGateway;

    #[async_trait]
    impl TaskGateway for FakeTaskGateway {
        async fn list_tasks(&mut self) -> CliResult<Vec<TaskSummary>> {
            Ok(self.tasks.clone())
        }

        async fn get_task(&mut self, task_id: &TaskId) -> CliResult<TaskSummary> {
            self.tasks
                .iter()
                .find(|task| task.id == task_id.to_string())
                .cloned()
                .ok_or_else(|| CliError::InvalidInput(format!("task {task_id} not found")))
        }

        async fn cancel_task(&mut self, task_id: &TaskId) -> CliResult<()> {
            self.cancelled.push(*task_id);
            Ok(())
        }

        async fn retry_task(&mut self, task_id: &TaskId) -> CliResult<TaskId> {
            self.retried.push(*task_id);
            Ok(self.retry_as)
        }
    }

    #[async_trait]
    impl TaskGateway for FailingTaskGateway {
        async fn list_tasks(&mut self) -> CliResult<Vec<TaskSummary>> {
            Err(CliError::Unavailable("daemon offline".into()))
        }

        async fn get_task(&mut self, _task_id: &TaskId) -> CliResult<TaskSummary> {
            Err(CliError::internal(anyhow::anyhow!("broken response")))
        }

        async fn cancel_task(&mut self, _task_id: &TaskId) -> CliResult<()> {
            Err(CliError::internal(anyhow::anyhow!("broken response")))
        }

        async fn retry_task(&mut self, _task_id: &TaskId) -> CliResult<TaskId> {
            Err(CliError::internal(anyhow::anyhow!("broken response")))
        }
    }

    fn fake_gateway(task_id: TaskId) -> FakeTaskGateway {
        FakeTaskGateway {
            tasks: vec![TaskSummary {
                id: task_id.to_string(),
                description: "Refactor CLI".into(),
                kind: "refactor".into(),
                state: "Running".into(),
                created_at: "2026-07-26T00:00:00Z".into(),
                session: None,
                parent_id: None,
                risk: Some("high".into()),
                verification: Some("PARTIAL".into()),
                checks: vec![
                    TaskCheck {
                        name: "Syntax".into(),
                        status: "passed".into(),
                        message: None,
                    },
                    TaskCheck {
                        name: "TypeCheck".into(),
                        status: "skipped".into(),
                        message: Some(format!("no checkout\n{}", "x".repeat(300))),
                    },
                ],
            }],
            cancelled: Vec::new(),
            retried: Vec::new(),
            retry_as: TaskId::new(),
        }
    }

    #[test]
    fn the_list_nests_child_tasks_and_names_their_session() {
        let task = |id: &str, description: &str, parent: Option<&str>| TaskSummary {
            id: id.into(),
            description: description.into(),
            kind: "implement".into(),
            state: "Running".into(),
            created_at: String::new(),
            session: Some("0123456789abcdef".into()),
            parent_id: parent.map(Into::into),
            ..Default::default()
        };
        let list = render_task_list(vec![
            task("task-a", "touch both files", None),
            task("task-b", "touch both files — src/b.rs", Some("task-a")),
        ])
        .unwrap();
        let lines: Vec<&str> = list.lines().collect();
        let parent = lines
            .iter()
            .position(|line| line.contains("task-a"))
            .unwrap();
        assert!(
            lines[parent + 1].contains("└ touch both files — src/b.rs"),
            "{list}"
        );
        assert!(lines[parent].contains("01234567"), "{list}");
        assert!(
            lines.iter().any(|line| line.contains("| Session ")),
            "{list}"
        );
    }

    #[tokio::test]
    async fn fake_gateway_drives_list_status_cancel_and_retry_use_cases() {
        let task_id = TaskId::new();
        let mut gateway = fake_gateway(task_id);

        let list = list_tasks(&mut gateway, OutputFormat::Text).await.unwrap();
        let status = task_status(&mut gateway, &task_id, OutputFormat::Text)
            .await
            .unwrap();
        let cancel = cancel_task(&mut gateway, &task_id, OutputFormat::Text)
            .await
            .unwrap();
        let retry = retry_task(&mut gateway, &task_id, OutputFormat::Text)
            .await
            .unwrap();

        assert!(list.contains("Refactor CLI"));
        assert!(
            list.lines().any(|line| line.contains("| Verification")),
            "{list}"
        );
        assert!(
            list.lines()
                .any(|line| line.contains("Refactor CLI") && line.contains("PARTIAL")),
            "{list}"
        );
        assert!(status.contains("Running"));
        let row = |field: &str| {
            status
                .lines()
                .find(|line| line.trim_start().starts_with(&format!("{field} ")))
                .unwrap_or_else(|| panic!("no {field} row: {status}"))
                .to_owned()
        };
        assert!(row("Risk").contains("high"), "{status}");
        assert!(row("Verification").contains("PARTIAL"), "{status}");
        assert!(row("Check Syntax").contains("passed"), "{status}");
        let type_check = row("Check TypeCheck");
        assert!(
            type_check.contains("skipped (no checkout xxx") && type_check.contains("…)"),
            "the message is on one line and cut: {type_check}"
        );
        assert_eq!(
            cancel,
            format!("Cancellation request sent for task {task_id}\n")
        );
        assert_eq!(
            retry,
            format!("Retried task {task_id} as {}\n", gateway.retry_as)
        );
        assert_eq!(gateway.cancelled, [task_id]);
        assert_eq!(gateway.retried, [task_id]);

        let json = retry_task(&mut gateway, &task_id, OutputFormat::Json)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(json["task_id"], task_id.to_string());
        assert_eq!(json["action"], "retry_requested");
        assert_eq!(json["new_task_id"], gateway.retry_as.to_string());
    }

    #[tokio::test]
    async fn task_use_cases_preserve_unavailable_and_internal_failures() {
        let mut gateway = FailingTaskGateway;
        let task_id = TaskId::new();

        assert!(matches!(
            list_tasks(&mut gateway, OutputFormat::Text).await,
            Err(CliError::Unavailable(_))
        ));
        assert!(matches!(
            task_status(&mut gateway, &task_id, OutputFormat::Text).await,
            Err(CliError::Internal(_))
        ));
    }
}
