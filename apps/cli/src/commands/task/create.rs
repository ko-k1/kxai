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

/// Most times one wait reopens a lost event stream.
///
/// WHY a few, not one: a daemon under load can drop a slow reader more than
/// once, while a daemon that is gone fails every attempt at once.
const MAX_RECONNECTS: usize = 3;

/// Pause before reopening a lost event stream.
const RECONNECT_DELAY: Duration = Duration::from_millis(500);

async fn wait_for_task(
    events: &mut (dyn EventSubscription + Send),
    task_id: TaskId,
    render_events: bool,
    output: &mut impl Write,
) -> CliResult<TaskCompletion> {
    let mut reconnects = 0;
    loop {
        let lost = match events.recv().await {
            Ok(Some(record)) => Ok(record),
            Ok(None) => Err("the event stream closed".to_owned()),
            Err(CliError::Unavailable(cause)) => Err(cause),
            Err(error) => return Err(error),
        };
        let record = match lost {
            Ok(record) => record,
            Err(_) if reconnects < MAX_RECONNECTS => {
                reconnects += 1;
                tokio::time::sleep(RECONNECT_DELAY).await;
                match events.reconnect().await {
                    Ok(()) => continue,
                    Err(error) => return Err(lost_daemon(task_id, &error.to_string())),
                }
            }
            Err(cause) => return Err(lost_daemon(task_id, &cause)),
        };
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

/// The error for a wait whose daemon could not be reached again.
///
/// WHY say what to do: the task was submitted and may still finish, and the
/// only other place its outcome lives is the daemon's memory.
fn lost_daemon(task_id: TaskId, cause: &str) -> CliError {
    CliError::Unavailable(format!(
        "lost the daemon while waiting for task {task_id} ({cause}). If the daemon is still \
         running, `koteli-cli task status {task_id}` shows the outcome; a restarted daemon no \
         longer knows the task, since it keeps tasks in memory"
    ))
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

    /// One step of a scripted event stream.
    enum Step {
        Deliver(Box<EventRecord>),
        Lose,
        Close,
    }

    /// An event stream that loses its connection when told to.
    struct ScriptedSubscription {
        steps: VecDeque<Step>,
        reconnects: Vec<CliResult<()>>,
        reconnected: usize,
    }

    #[async_trait]
    impl EventSubscription for ScriptedSubscription {
        async fn recv(&mut self) -> CliResult<Option<EventRecord>> {
            match self.steps.pop_front() {
                Some(Step::Deliver(record)) => Ok(Some(*record)),
                Some(Step::Lose) => Err(CliError::Unavailable("connection closed".into())),
                Some(Step::Close) | None => Ok(None),
            }
        }

        async fn reconnect(&mut self) -> CliResult<()> {
            self.reconnected += 1;
            if self.reconnects.is_empty() {
                Ok(())
            } else {
                self.reconnects.remove(0)
            }
        }
    }

    fn scripted(steps: Vec<Step>, reconnects: Vec<CliResult<()>>) -> ScriptedSubscription {
        ScriptedSubscription {
            steps: steps.into(),
            reconnects,
            reconnected: 0,
        }
    }

    #[tokio::test]
    async fn a_lost_stream_is_reopened_and_the_wait_finishes() {
        let task_id = TaskId::new();
        let mut events = scripted(
            vec![
                Step::Deliver(Box::new(record(Event::TaskStarted(task_id)))),
                Step::Lose,
                Step::Close,
                Step::Deliver(Box::new(record(Event::TaskCompleted(task_id, Ok(()))))),
            ],
            Vec::new(),
        );

        let completion = wait_for_task(&mut events, task_id, false, &mut Vec::new())
            .await
            .unwrap();

        assert!(matches!(completion, TaskCompletion::Completed));
        assert_eq!(events.reconnected, 2);
    }

    #[tokio::test]
    async fn a_daemon_that_stays_gone_is_reported_with_the_task_to_check() {
        let task_id = TaskId::new();
        let mut events = scripted(
            vec![Step::Lose],
            vec![Err(CliError::Unavailable("connection refused".into()))],
        );

        let error = wait_for_task(&mut events, task_id, false, &mut Vec::new())
            .await
            .unwrap_err();

        assert_eq!(error.exit_status(), 3);
        let message = error.to_string();
        assert!(
            message.contains(&format!("koteli-cli task status {task_id}")),
            "{message}"
        );
        assert!(message.contains("connection refused"), "{message}");
        assert!(message.contains("restarted daemon"), "{message}");
    }

    #[tokio::test]
    async fn a_stream_that_keeps_dropping_is_given_up_on() {
        let task_id = TaskId::new();
        let mut events = scripted(
            (0..=MAX_RECONNECTS).map(|_| Step::Lose).collect(),
            Vec::new(),
        );

        let error = wait_for_task(&mut events, task_id, false, &mut Vec::new())
            .await
            .unwrap_err();

        assert_eq!(events.reconnected, MAX_RECONNECTS);
        assert!(error.to_string().contains(&task_id.to_string()), "{error}");
    }

    #[tokio::test]
    async fn other_errors_are_not_retried() {
        struct Broken(usize);

        #[async_trait]
        impl EventSubscription for Broken {
            async fn recv(&mut self) -> CliResult<Option<EventRecord>> {
                Err(CliError::internal(anyhow::anyhow!("malformed frame")))
            }

            async fn reconnect(&mut self) -> CliResult<()> {
                self.0 += 1;
                Ok(())
            }
        }

        let mut events = Broken(0);
        let error = wait_for_task(&mut events, TaskId::new(), false, &mut Vec::new())
            .await
            .unwrap_err();

        assert_eq!(error.exit_status(), 1);
        assert_eq!(events.0, 0);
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
