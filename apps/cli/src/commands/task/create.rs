use std::io::{self, Write};
use std::time::Duration;

use koteli_protocol::SubmitTaskParams;
use koteli_shared::event::Event;
use koteli_shared::id::TaskId;

use crate::commands::init;
use crate::error::{CliError, CliResult};
use crate::gateway::{DaemonGateway, EventSubscription, LocalGateway, SubmittedTask, TaskGateway};
use crate::output::format::{self, OutputFormat};

use super::TaskCreateArgs;
use super::args::{runtime_config, submit_params, validate_create_args};

#[derive(Debug, Clone, PartialEq, Eq)]
enum TaskCompletion {
    Completed,
    Failed(String),
}

impl TaskCompletion {
    fn label(&self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Failed(_) => "failed",
        }
    }
}

pub(super) async fn handle_task_create(
    args: TaskCreateArgs,
    output_format: OutputFormat,
) -> CliResult<()> {
    validate_create_args(&args)?;
    let kind = args.kind.trim().to_lowercase();
    let params = submit_params(&args, &kind);
    let timeout = args.timeout.map(Duration::from_secs);

    if args.connect {
        let mut gateway = DaemonGateway::connect_current_dir().await?;
        run_task_create(
            &mut gateway,
            params,
            &args.description,
            &kind,
            timeout,
            output_format,
            &mut io::stdout(),
        )
        .await
    } else {
        let runtime = init::initialize_runtime(runtime_config(&args)).await?;
        let mut gateway = LocalGateway::new(runtime);
        let result = run_task_create(
            &mut gateway,
            params,
            &args.description,
            &kind,
            timeout,
            output_format,
            &mut io::stdout(),
        )
        .await;
        init::join_run_and_shutdown(result, gateway.shutdown().await)
    }
}

async fn run_task_create(
    gateway: &mut impl TaskGateway,
    params: SubmitTaskParams,
    description: &str,
    kind: &str,
    timeout: Option<Duration>,
    output_format: OutputFormat,
    output: &mut impl Write,
) -> CliResult<()> {
    let SubmittedTask {
        task_id,
        mut events,
    } = gateway.submit_task(params).await?;
    if output_format == OutputFormat::Text {
        writeln!(output, "Task {task_id} submitted: {description}").map_err(CliError::internal)?;
    }

    let completion = match timeout {
        Some(timeout) => tokio::time::timeout(
            timeout,
            wait_for_task(
                &mut *events,
                task_id,
                output_format == OutputFormat::Text,
                output,
            ),
        )
        .await
        .map_err(|_| {
            CliError::Unavailable(format!(
                "timed out after {}s waiting for task {task_id}",
                timeout.as_secs()
            ))
        })??,
        None => {
            wait_for_task(
                &mut *events,
                task_id,
                output_format == OutputFormat::Text,
                output,
            )
            .await?
        }
    };

    let rendered = match output_format {
        OutputFormat::Text => render_task_result(task_id, description, kind, &completion),
        OutputFormat::Json => format::render_json(&serde_json::json!({
            "task_id": task_id.to_string(),
            "description": description,
            "kind": kind,
            "status": completion.label(),
            "error": match &completion {
                TaskCompletion::Completed => None,
                TaskCompletion::Failed(message) => Some(message.as_str()),
            },
        }))?,
    };
    write!(output, "{rendered}").map_err(CliError::internal)?;

    match completion {
        TaskCompletion::Completed => Ok(()),
        TaskCompletion::Failed(message) => Err(CliError::OperationFailed(format!(
            "task {task_id} failed: {message}"
        ))),
    }
}

async fn wait_for_task(
    events: &mut (dyn EventSubscription + Send),
    task_id: TaskId,
    render_events: bool,
    output: &mut impl Write,
) -> CliResult<TaskCompletion> {
    loop {
        let record = events.recv().await?.ok_or_else(|| {
            CliError::Unavailable(format!(
                "event stream closed before task {task_id} completed"
            ))
        })?;
        if record.event.task_id() != Some(task_id) {
            continue;
        }

        if render_events && let Some(rendered) = render_task_event(&record.event) {
            write!(output, "{rendered}").map_err(CliError::internal)?;
            output.flush().map_err(CliError::internal)?;
        }
        if let Some(completion) = task_completion(&record.event) {
            return Ok(completion);
        }
    }
}

/// WHY: progress lines share the unified event message; only the framing
/// (indentation/newline, inline token streaming) stays task-specific.
fn render_task_event(event: &Event) -> Option<String> {
    let message = crate::output::events::format_event_message(event)?;
    if matches!(event, Event::AIThinkToken { .. }) {
        Some(message)
    } else {
        Some(format!("  {message}\n"))
    }
}

fn task_completion(event: &Event) -> Option<TaskCompletion> {
    match event {
        Event::TaskCompleted(_, Ok(())) => Some(TaskCompletion::Completed),
        Event::TaskCompleted(_, Err(error)) | Event::TaskFailed(_, error) => {
            Some(TaskCompletion::Failed(error.to_string()))
        }
        _ => None,
    }
}

fn render_task_result(
    task_id: TaskId,
    description: &str,
    kind: &str,
    completion: &TaskCompletion,
) -> String {
    format!(
        "\n=== Task Result ===\n{}",
        format::render_table(
            &["Field", "Value"],
            &[
                vec!["Task ID".into(), task_id.to_string()],
                vec!["Description".into(), description.into()],
                vec!["Kind".into(), kind.into()],
                vec!["Status".into(), completion.label().into()],
            ],
        )
    )
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use async_trait::async_trait;
    use chrono::Utc;
    use koteli_shared::error::SystemError;
    use koteli_shared::event::EventRecord;
    use koteli_shared::id::EventId;
    use std::path::PathBuf;

    use super::*;

    struct FakeSubscription {
        events: VecDeque<EventRecord>,
    }

    #[async_trait]
    impl EventSubscription for FakeSubscription {
        async fn recv(&mut self) -> CliResult<Option<EventRecord>> {
            Ok(self.events.pop_front())
        }
    }

    struct FakeTaskGateway {
        submitted: Vec<SubmitTaskParams>,
        submission_id: TaskId,
        events: VecDeque<EventRecord>,
    }

    #[async_trait]
    impl TaskGateway for FakeTaskGateway {
        async fn submit_task(&mut self, params: SubmitTaskParams) -> CliResult<SubmittedTask> {
            self.submitted.push(params);
            Ok(SubmittedTask {
                task_id: self.submission_id,
                events: Box::new(FakeSubscription {
                    events: std::mem::take(&mut self.events),
                }),
            })
        }

        async fn list_tasks(&mut self) -> CliResult<Vec<koteli_protocol::TaskSummary>> {
            Err(CliError::Unavailable("daemon offline".into()))
        }

        async fn get_task(&mut self, _task_id: &TaskId) -> CliResult<koteli_protocol::TaskSummary> {
            Err(CliError::internal(anyhow::anyhow!("broken response")))
        }

        async fn cancel_task(&mut self, _task_id: &TaskId) -> CliResult<()> {
            Err(CliError::internal(anyhow::anyhow!("broken response")))
        }

        async fn retry_task(&mut self, _task_id: &TaskId) -> CliResult<()> {
            Err(CliError::internal(anyhow::anyhow!("broken response")))
        }
    }

    fn record(event: Event) -> EventRecord {
        EventRecord {
            id: EventId::new(),
            timestamp: Utc::now(),
            agent_id: event.agent_id(),
            event,
            reasoning: None,
            parent_id: None,
        }
    }

    fn fake_gateway(task_id: TaskId) -> FakeTaskGateway {
        FakeTaskGateway {
            submitted: Vec::new(),
            submission_id: task_id,
            events: VecDeque::from([
                record(Event::TaskStarted(TaskId::new())),
                record(Event::TaskStarted(task_id)),
                record(Event::TaskCompleted(task_id, Ok(()))),
            ]),
        }
    }

    fn create_args() -> TaskCreateArgs {
        TaskCreateArgs {
            description: "Refactor CLI".into(),
            targets: vec![PathBuf::from("apps/cli/src/lib.rs")],
            kind: "Refactor".into(),
            workers: Some(2),
            retry_limit: 7,
            timeout: Some(10),
            llm_provider: Some("mock".into()),
            llm_api_key: Some("secret".into()),
            llm_model: Some("test-model".into()),
            llm_base_url: None,
            llm_temperature: Some(0.2),
            repo_path: Some(PathBuf::from(".")),
            connect: false,
        }
    }

    #[tokio::test]
    async fn shared_create_use_case_submits_waits_filters_and_renders() {
        let task_id = TaskId::new();
        let mut gateway = fake_gateway(task_id);
        let unrelated_task_id = gateway
            .events
            .front()
            .and_then(|record| record.event.task_id())
            .expect("fake gateway starts with an unrelated task event");
        let args = create_args();
        let mut output = Vec::new();

        run_task_create(
            &mut gateway,
            submit_params(&args, "refactor"),
            &args.description,
            "refactor",
            Some(Duration::from_secs(1)),
            OutputFormat::Text,
            &mut output,
        )
        .await
        .unwrap();

        let output = String::from_utf8(output).unwrap();
        assert!(output.contains(&format!("Task {task_id} submitted")));
        assert!(output.contains(&format!("task {task_id}: started")));
        assert!(!output.contains(&unrelated_task_id.to_string()));
        assert!(output.contains("completed"));
        assert_eq!(gateway.submitted.len(), 1);
        assert_eq!(gateway.submitted[0].kind, "refactor");
    }

    #[tokio::test]
    async fn task_json_is_one_parseable_terminal_document() {
        let task_id = TaskId::new();
        let mut gateway = fake_gateway(task_id);
        let args = create_args();
        let mut output = Vec::new();

        run_task_create(
            &mut gateway,
            submit_params(&args, "refactor"),
            &args.description,
            "refactor",
            None,
            OutputFormat::Json,
            &mut output,
        )
        .await
        .unwrap();

        let value: serde_json::Value = serde_json::from_slice(&output).unwrap();
        assert_eq!(value["task_id"], task_id.to_string());
        assert_eq!(value["status"], "completed");
    }

    #[tokio::test]
    async fn terminal_failures_and_closed_streams_have_non_success_categories() {
        let task_id = TaskId::new();
        let mut failed = fake_gateway(task_id);
        failed.events = VecDeque::from([record(Event::TaskCompleted(
            task_id,
            Err(SystemError::Internal("worker failed".into())),
        ))]);

        let failure = run_task_create(
            &mut failed,
            submit_params(&create_args(), "refactor"),
            "Refactor CLI",
            "refactor",
            None,
            OutputFormat::Text,
            &mut Vec::new(),
        )
        .await
        .unwrap_err();
        assert!(matches!(failure, CliError::OperationFailed(_)));

        let mut closed = fake_gateway(task_id);
        closed.events.clear();
        let unavailable = run_task_create(
            &mut closed,
            submit_params(&create_args(), "refactor"),
            "Refactor CLI",
            "refactor",
            None,
            OutputFormat::Text,
            &mut Vec::new(),
        )
        .await
        .unwrap_err();
        assert!(matches!(unavailable, CliError::Unavailable(_)));
    }
}
