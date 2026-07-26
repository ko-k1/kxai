use std::io::Write;

use clap::Args;
use kxai_shared::event::Event;

use crate::commands::status::format_status;
use crate::error::{CliError, CliResult};
use crate::gateway::{DaemonGateway, EventGateway, StatusGateway};
use crate::output::format::OutputFormat;

#[derive(Args)]
pub struct TraceCommand {
    pub task_id: String,
}

#[derive(Args)]
pub struct LogCommand {
    pub task_id: String,
}

pub async fn handle_trace(args: TraceCommand, output: OutputFormat) -> CliResult<()> {
    let task_id = parse_task_id(&args.task_id)?;
    let gateway = DaemonGateway::connect_current_dir().await?;
    let mut stdout = std::io::stdout().lock();
    stream_task_events(
        &gateway,
        &task_id.to_string(),
        StreamMode::Trace,
        output,
        &mut stdout,
    )
    .await
}

pub async fn handle_log(args: LogCommand, output: OutputFormat) -> CliResult<()> {
    let task_id = parse_task_id(&args.task_id)?;
    let gateway = DaemonGateway::connect_current_dir().await?;
    let mut stdout = std::io::stdout().lock();
    stream_task_events(
        &gateway,
        &task_id.to_string(),
        StreamMode::Log,
        output,
        &mut stdout,
    )
    .await
}

pub async fn handle_metrics(output: OutputFormat) -> CliResult<()> {
    let mut gateway = DaemonGateway::connect_current_dir().await?;
    let status = gateway.status().await?;
    print!("{}", format_status(status, false, output)?);
    Ok(())
}

#[derive(Clone, Copy)]
enum StreamMode {
    Trace,
    Log,
}

async fn stream_task_events(
    gateway: &impl EventGateway,
    task_id: &str,
    mode: StreamMode,
    output_format: OutputFormat,
    output: &mut impl Write,
) -> CliResult<()> {
    let mut events = gateway.subscribe_task(task_id).await?;
    if output_format == OutputFormat::Text {
        match mode {
            StreamMode::Trace => writeln!(output, "Events for task {task_id}:"),
            StreamMode::Log => writeln!(output, "Log for task {task_id}:"),
        }
        .map_err(CliError::internal)?;
    }

    loop {
        let Some(record) = events.recv().await? else {
            if output_format == OutputFormat::Text {
                let message = match mode {
                    StreamMode::Trace => "  (stream closed)",
                    StreamMode::Log => "  (end of log)",
                };
                writeln!(output, "{message}").map_err(CliError::internal)?;
            }
            return Ok(());
        };

        let terminal = matches!(
            record.event,
            Event::TaskFailed(_, _) | Event::TaskCompleted(_, _)
        );
        match output_format {
            OutputFormat::Json => {
                serde_json::to_writer(&mut *output, &record).map_err(CliError::internal)?;
                writeln!(output).map_err(CliError::internal)?;
            }
            OutputFormat::Text => {
                let message =
                    display_event(&record.event).unwrap_or_else(|| format!("{:?}", record.event));
                match mode {
                    StreamMode::Trace => writeln!(output, "  {message}"),
                    StreamMode::Log => {
                        let timestamp = record.timestamp.format("%H:%M:%S%.3f");
                        writeln!(output, "  [{timestamp}] {message}")
                    }
                }
                .map_err(CliError::internal)?;
            }
        }

        if matches!(mode, StreamMode::Trace) && terminal {
            return Ok(());
        }
    }
}

fn parse_task_id(value: &str) -> CliResult<kxai_shared::id::TaskId> {
    value
        .trim()
        .parse()
        .map_err(|error| CliError::InvalidInput(format!("invalid task id: {error}")))
}

fn display_event(event: &Event) -> Option<String> {
    match event {
        Event::TaskCreated(id) => Some(format!("task {id}: created")),
        Event::TaskStarted(id) => Some(format!("task {id}: started")),
        Event::TaskCompleted(id, Ok(())) => Some(format!("task {id}: completed")),
        Event::TaskCompleted(id, Err(error)) => Some(format!("task {id}: failed {error}")),
        Event::TaskFailed(id, _) => Some(format!("task {id}: failed")),
        Event::TaskBlocked(id, dependencies) => {
            Some(format!("task {id}: blocked by {dependencies:?}"))
        }
        Event::AgentSpawned(id) => Some(format!("agent {id}: spawned")),
        Event::AgentReady(id) => Some(format!("agent {id}: ready")),
        Event::AgentCompleted(id) => Some(format!("agent {id}: completed")),
        Event::AgentFailed(id, error) => Some(format!("agent {id}: failed {error}")),
        Event::AIThinkStarted {
            agent_id, model, ..
        } => Some(format!("agent {agent_id}: thinking ({model})")),
        Event::AIThinkCompleted {
            agent_id,
            latency_ms,
            ..
        } => Some(format!("agent {agent_id}: done in {latency_ms}ms")),
        Event::AIThinkToken { token, .. } => Some(token.clone()),
        Event::SnapshotCreated(_) => Some("snapshot created".into()),
        Event::CommitAccepted { id, agent } => Some(format!("commit {id} accepted by {agent}")),
        Event::CommitRejected { id, error } => Some(format!("commit {id} rejected: {error}")),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use async_trait::async_trait;
    use kxai_shared::event::EventRecord;
    use kxai_shared::id::{EventId, TaskId};

    use crate::gateway::EventSubscription;

    use super::*;

    struct FakeEventGateway {
        records: Vec<EventRecord>,
    }

    struct FakeSubscription {
        records: VecDeque<EventRecord>,
    }

    struct UnavailableEventGateway;
    struct BrokenEventGateway;
    struct BrokenSubscription;

    #[async_trait]
    impl EventSubscription for FakeSubscription {
        async fn recv(&mut self) -> CliResult<Option<EventRecord>> {
            Ok(self.records.pop_front())
        }
    }

    #[async_trait]
    impl EventGateway for FakeEventGateway {
        async fn subscribe_task(
            &self,
            _task_id: &str,
        ) -> CliResult<Box<dyn EventSubscription + Send>> {
            Ok(Box::new(FakeSubscription {
                records: self.records.clone().into(),
            }))
        }
    }

    #[async_trait]
    impl EventGateway for UnavailableEventGateway {
        async fn subscribe_task(
            &self,
            _task_id: &str,
        ) -> CliResult<Box<dyn EventSubscription + Send>> {
            Err(CliError::Unavailable("daemon offline".into()))
        }
    }

    #[async_trait]
    impl EventSubscription for BrokenSubscription {
        async fn recv(&mut self) -> CliResult<Option<EventRecord>> {
            Err(CliError::internal(anyhow::anyhow!("broken stream")))
        }
    }

    #[async_trait]
    impl EventGateway for BrokenEventGateway {
        async fn subscribe_task(
            &self,
            _task_id: &str,
        ) -> CliResult<Box<dyn EventSubscription + Send>> {
            Ok(Box::new(BrokenSubscription))
        }
    }

    fn record(event: Event) -> EventRecord {
        EventRecord {
            id: EventId::new(),
            timestamp: "2026-07-26T01:02:03Z".parse().unwrap(),
            agent_id: None,
            event,
            reasoning: None,
            parent_id: None,
        }
    }

    #[tokio::test]
    async fn fake_event_gateway_stops_trace_on_terminal_event() {
        let task_id = TaskId::new();
        let gateway = FakeEventGateway {
            records: vec![
                record(Event::TaskStarted(task_id)),
                record(Event::TaskCompleted(task_id, Ok(()))),
                record(Event::TaskStarted(TaskId::new())),
            ],
        };
        let mut output = Vec::new();

        stream_task_events(
            &gateway,
            &task_id.to_string(),
            StreamMode::Trace,
            OutputFormat::Text,
            &mut output,
        )
        .await
        .unwrap();

        let output = String::from_utf8(output).unwrap();
        assert!(output.contains("started"));
        assert!(output.contains("completed"));
        assert_eq!(output.matches("started").count(), 1);
    }

    #[tokio::test]
    async fn trace_json_is_newline_delimited_event_records() {
        let task_id = TaskId::new();
        let gateway = FakeEventGateway {
            records: vec![
                record(Event::TaskStarted(task_id)),
                record(Event::TaskCompleted(task_id, Ok(()))),
            ],
        };
        let mut output = Vec::new();

        stream_task_events(
            &gateway,
            &task_id.to_string(),
            StreamMode::Trace,
            OutputFormat::Json,
            &mut output,
        )
        .await
        .unwrap();

        let output = String::from_utf8(output).unwrap();
        let records = output
            .lines()
            .map(serde_json::from_str::<EventRecord>)
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(records.len(), 2);
    }

    #[test]
    fn completion_payload_errors_are_not_rendered_as_success() {
        let task_id = TaskId::new();
        let event = Event::TaskCompleted(
            task_id,
            Err(kxai_shared::error::SystemError::Internal(
                "worker failed".into(),
            )),
        );

        let output = display_event(&event).unwrap();

        assert!(output.contains("failed"));
        assert!(output.contains("worker failed"));
        assert!(!output.contains("completed"));
    }

    #[tokio::test]
    async fn trace_preserves_invalid_unavailable_and_internal_categories() {
        assert!(matches!(
            parse_task_id("invalid"),
            Err(CliError::InvalidInput(_))
        ));

        assert!(matches!(
            stream_task_events(
                &UnavailableEventGateway,
                &TaskId::new().to_string(),
                StreamMode::Trace,
                OutputFormat::Text,
                &mut Vec::new(),
            )
            .await,
            Err(CliError::Unavailable(_))
        ));

        assert!(matches!(
            stream_task_events(
                &BrokenEventGateway,
                &TaskId::new().to_string(),
                StreamMode::Log,
                OutputFormat::Text,
                &mut Vec::new(),
            )
            .await,
            Err(CliError::Internal(_))
        ));
    }
}
