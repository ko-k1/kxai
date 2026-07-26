use std::io::{self, Write};
use std::path::{Component, PathBuf};
use std::time::Duration;

use clap::Args;
use kxai_protocol::{SubmitTaskParams, TaskSummary};
use kxai_shared::event::Event;
use kxai_shared::id::TaskId;

use crate::commands::init::{self, CliConfig};
use crate::error::{CliError, CliResult};
use crate::gateway::{DaemonGateway, EventSubscription, LocalGateway, SubmittedTask, TaskGateway};
use crate::output::format::{self, OutputFormat};

#[derive(Args)]
pub struct TaskCommand {
    #[command(subcommand)]
    pub action: TaskAction,
}

#[derive(clap::Subcommand)]
pub enum TaskAction {
    Create(Box<TaskCreateArgs>),
    List,
    Status { task_id: String },
    Cancel { task_id: String },
    Retry { task_id: String },
}

#[derive(Args)]
pub struct TaskCreateArgs {
    pub description: String,

    #[arg(
        long,
        value_delimiter = ',',
        help = "Repository-relative target file paths"
    )]
    pub targets: Vec<PathBuf>,

    #[arg(long, default_value = "implement")]
    pub kind: String,

    #[arg(long)]
    pub workers: Option<usize>,

    #[arg(long, default_value = "3")]
    pub retry_limit: u8,

    #[arg(long, help = "Timeout in seconds to wait for a terminal task event")]
    pub timeout: Option<u64>,

    #[arg(long)]
    pub llm_provider: Option<String>,

    #[arg(long, env = "KXAI_LLM_API_KEY")]
    pub llm_api_key: Option<String>,

    #[arg(long)]
    pub llm_model: Option<String>,

    #[arg(long)]
    pub llm_base_url: Option<String>,

    #[arg(long)]
    pub llm_temperature: Option<f64>,

    #[arg(long)]
    pub repo_path: Option<PathBuf>,

    /// Connect to a running daemon instead of using a self-contained runtime.
    #[arg(long)]
    pub connect: bool,
}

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

pub async fn handle_task(command: TaskCommand, output: OutputFormat) -> CliResult<()> {
    match command.action {
        TaskAction::Create(args) => handle_task_create(*args, output).await,
        TaskAction::List => {
            let mut gateway = DaemonGateway::connect_current_dir().await?;
            print!("{}", list_tasks(&mut gateway, output).await?);
            Ok(())
        }
        TaskAction::Status { task_id } => {
            let task_id = parse_task_id(&task_id)?;
            let mut gateway = DaemonGateway::connect_current_dir().await?;
            print!("{}", task_status(&mut gateway, &task_id, output).await?);
            Ok(())
        }
        TaskAction::Cancel { task_id } => {
            let task_id = parse_task_id(&task_id)?;
            let mut gateway = DaemonGateway::connect_current_dir().await?;
            print!("{}", cancel_task(&mut gateway, &task_id, output).await?);
            Ok(())
        }
        TaskAction::Retry { task_id } => {
            let task_id = parse_task_id(&task_id)?;
            let mut gateway = DaemonGateway::connect_current_dir().await?;
            print!("{}", retry_task(&mut gateway, &task_id, output).await?);
            Ok(())
        }
    }
}

async fn handle_task_create(args: TaskCreateArgs, output_format: OutputFormat) -> CliResult<()> {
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
        let shutdown = gateway.shutdown().await;
        match (result, shutdown) {
            (Err(error), _) => Err(error),
            (Ok(()), Err(error)) => Err(error),
            (Ok(()), Ok(())) => Ok(()),
        }
    }
}

fn validate_create_args(args: &TaskCreateArgs) -> CliResult<()> {
    if args.description.trim().is_empty() {
        return Err(CliError::InvalidInput(
            "task description must not be empty".into(),
        ));
    }
    if args.kind.trim().is_empty() {
        return Err(CliError::InvalidInput("task kind must not be empty".into()));
    }
    if args.targets.is_empty() {
        return Err(CliError::InvalidInput(
            "at least one --targets path is required".into(),
        ));
    }
    if args.connect
        && (args.workers.is_some()
            || args.llm_provider.is_some()
            || args.llm_api_key.is_some()
            || args.llm_model.is_some()
            || args.llm_base_url.is_some()
            || args.llm_temperature.is_some()
            || args.repo_path.is_some())
    {
        return Err(CliError::Unsupported(
            "runtime/provider overrides are unsupported with --connect; configure kxaid at startup"
                .into(),
        ));
    }
    for target in &args.targets {
        if target.is_absolute() {
            return Err(CliError::InvalidInput(format!(
                "target path must be relative, got: {}",
                target.display()
            )));
        }
        if target
            .components()
            .any(|component| matches!(component, Component::ParentDir))
        {
            return Err(CliError::InvalidInput(format!(
                "target path contains '..', which is not allowed: {}",
                target.display()
            )));
        }
    }
    Ok(())
}

fn runtime_config(args: &TaskCreateArgs) -> CliConfig {
    CliConfig {
        llm_provider: args.llm_provider.clone(),
        llm_api_key: args.llm_api_key.clone(),
        llm_model: args.llm_model.clone(),
        llm_base_url: args.llm_base_url.clone(),
        llm_temperature: args.llm_temperature,
        repo_path: args.repo_path.clone(),
        workers: args.workers,
    }
}

fn submit_params(args: &TaskCreateArgs, kind: &str) -> SubmitTaskParams {
    let mut params = SubmitTaskParams::new(
        args.description.trim(),
        args.targets
            .iter()
            .map(|target| target.to_string_lossy().into_owned()),
        kind,
    );
    params.llm_provider = args.llm_provider.clone();
    params.llm_model = args.llm_model.clone();
    params.llm_base_url = args.llm_base_url.clone();
    params.llm_temperature = args.llm_temperature;
    params.retry_limit = Some(args.retry_limit);
    params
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

fn render_task_event(event: &Event) -> Option<String> {
    match event {
        Event::TaskStarted(id) => Some(format!("  task {id}: started\n")),
        Event::TaskCompleted(_, Ok(())) => Some("  task completed\n".into()),
        Event::TaskCompleted(_, Err(error)) | Event::TaskFailed(_, error) => {
            Some(format!("  task failed: {error}\n"))
        }
        Event::TaskBlocked(id, dependencies) => Some(format!(
            "  task {id}: blocked on {} task(s)\n",
            dependencies.len()
        )),
        Event::AIThinkStarted {
            agent_id, model, ..
        } => Some(format!("  agent {agent_id}: thinking with {model}\n")),
        Event::AIThinkCompleted {
            agent_id,
            latency_ms,
            ..
        } => Some(format!(
            "  agent {agent_id}: thought completed in {latency_ms}ms\n"
        )),
        Event::AIThinkToken { token, .. } => Some(token.clone()),
        Event::AgentNodeSpawned { id, label, .. } => {
            Some(format!("  agent {id}: spawned as {label}\n"))
        }
        Event::AgentNodeThinking { id, step, .. } => Some(format!("  agent {id}: {step}\n")),
        Event::AgentNodeToolCall { id, tool, .. } => Some(format!("  agent {id}: used {tool}\n")),
        Event::AgentNodeOutput { id, summary, .. } => Some(format!("  agent {id}: {summary}\n")),
        _ => None,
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

async fn list_tasks(gateway: &mut impl TaskGateway, output: OutputFormat) -> CliResult<String> {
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

async fn task_status(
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

async fn cancel_task(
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

async fn retry_task(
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

fn parse_task_id(value: &str) -> CliResult<TaskId> {
    value
        .trim()
        .parse()
        .map_err(|error| CliError::InvalidInput(format!("invalid task id: {error}")))
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use async_trait::async_trait;
    use chrono::Utc;
    use kxai_shared::error::SystemError;
    use kxai_shared::event::EventRecord;
    use kxai_shared::id::EventId;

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
        tasks: Vec<TaskSummary>,
        submitted: Vec<SubmitTaskParams>,
        submission_id: TaskId,
        events: VecDeque<EventRecord>,
        cancelled: Vec<TaskId>,
        retried: Vec<TaskId>,
    }

    struct FailingTaskGateway;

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
            tasks: vec![TaskSummary {
                id: task_id.to_string(),
                description: "Refactor CLI".into(),
                kind: "refactor".into(),
                state: "Running".into(),
                created_at: "2026-07-26T00:00:00Z".into(),
            }],
            submitted: Vec::new(),
            submission_id: task_id,
            events: VecDeque::from([
                record(Event::TaskStarted(TaskId::new())),
                record(Event::TaskStarted(task_id)),
                record(Event::TaskCompleted(task_id, Ok(()))),
            ]),
            cancelled: Vec::new(),
            retried: Vec::new(),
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

    #[test]
    fn create_arguments_map_once_to_submission_and_runtime_config() {
        let args = create_args();

        let params = submit_params(&args, "refactor");
        let config = runtime_config(&args);

        assert_eq!(params.description, "Refactor CLI");
        assert_eq!(params.targets, ["apps/cli/src/lib.rs"]);
        assert_eq!(params.kind, "refactor");
        assert_eq!(params.llm_provider.as_deref(), Some("mock"));
        assert_eq!(params.llm_model.as_deref(), Some("test-model"));
        assert_eq!(params.retry_limit, Some(7));
        assert_eq!(config.llm_provider.as_deref(), Some("mock"));
        assert_eq!(config.llm_api_key.as_deref(), Some("secret"));
        assert_eq!(config.workers, Some(2));
        assert_eq!(config.repo_path, Some(PathBuf::from(".")));
    }

    #[test]
    fn malformed_input_is_rejected_before_gateway_access() {
        assert!(matches!(
            parse_task_id("not-a-task"),
            Err(CliError::InvalidInput(_))
        ));

        let mut args = create_args();
        args.targets = vec![PathBuf::from("../outside")];
        assert!(matches!(
            validate_create_args(&args),
            Err(CliError::InvalidInput(_))
        ));

        let mut args = create_args();
        args.targets.clear();
        assert!(matches!(
            validate_create_args(&args),
            Err(CliError::InvalidInput(_))
        ));
    }

    #[test]
    fn connected_mode_rejects_local_runtime_overrides() {
        let mut args = create_args();
        args.connect = true;

        let error = validate_create_args(&args).unwrap_err();

        assert!(matches!(error, CliError::Unsupported(_)));
    }
}
