use koteli_protocol::TaskSummary;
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
    let rows = tasks
        .into_iter()
        .map(|task| vec![task.id, task.description, task.kind, task.state])
        .collect::<Vec<_>>();
    Ok(format::render_table(
        &["ID", "Description", "Kind", "State"],
        &rows,
    ))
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
    Ok(format::render_table(
        &["Field", "Value"],
        &[
            vec!["Task ID".into(), summary.id],
            vec!["Description".into(), summary.description],
            vec!["Kind".into(), summary.kind],
            vec!["State".into(), summary.state],
        ],
    ))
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
    gateway.retry_task(task_id).await?;
    match output {
        OutputFormat::Text => Ok(format!("Retry request sent for task {task_id}\n")),
        OutputFormat::Json => format::render_json(&serde_json::json!({
            "task_id": task_id.to_string(),
            "action": "retry_requested"
        })),
    }
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;
    use koteli_protocol::SubmitTaskParams;

    use crate::error::CliError;
    use crate::gateway::SubmittedTask;

    use super::*;

    struct FakeTaskGateway {
        tasks: Vec<TaskSummary>,
        cancelled: Vec<TaskId>,
        retried: Vec<TaskId>,
    }

    struct FailingTaskGateway;

    #[async_trait]
    impl TaskGateway for FakeTaskGateway {
        async fn submit_task(&mut self, _params: SubmitTaskParams) -> CliResult<SubmittedTask> {
            Err(CliError::Unavailable("daemon offline".into()))
        }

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

        async fn retry_task(&mut self, task_id: &TaskId) -> CliResult<()> {
            self.retried.push(*task_id);
            Ok(())
        }
    }

    #[async_trait]
    impl TaskGateway for FailingTaskGateway {
        async fn submit_task(&mut self, _params: SubmitTaskParams) -> CliResult<SubmittedTask> {
            Err(CliError::Unavailable("daemon offline".into()))
        }

        async fn list_tasks(&mut self) -> CliResult<Vec<TaskSummary>> {
            Err(CliError::Unavailable("daemon offline".into()))
        }

        async fn get_task(&mut self, _task_id: &TaskId) -> CliResult<TaskSummary> {
            Err(CliError::internal(anyhow::anyhow!("broken response")))
        }

        async fn cancel_task(&mut self, _task_id: &TaskId) -> CliResult<()> {
            Err(CliError::internal(anyhow::anyhow!("broken response")))
        }

        async fn retry_task(&mut self, _task_id: &TaskId) -> CliResult<()> {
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
            }],
            cancelled: Vec::new(),
            retried: Vec::new(),
        }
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
        assert!(status.contains("Running"));
        assert_eq!(
            cancel,
            format!("Cancellation request sent for task {task_id}\n")
        );
        assert_eq!(retry, format!("Retry request sent for task {task_id}\n"));
        assert_eq!(gateway.cancelled, [task_id]);
        assert_eq!(gateway.retried, [task_id]);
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
