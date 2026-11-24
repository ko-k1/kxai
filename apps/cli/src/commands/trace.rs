use std::io::Write;

use clap::Args;
use koteli_shared::event::Event;
use koteli_shared::id::TaskId;

use crate::commands::ids::parse_task_id;
use crate::error::{CliError, CliResult};
use crate::gateway::{DaemonGateway, EventGateway, TaskGateway};
use crate::output::events::{format_event_message as display_event, is_terminal_event};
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
    let mut gateway = DaemonGateway::connect_current_dir().await?;
    let mut stdout = std::io::stdout().lock();
    follow_task(
        &mut gateway,
        task_id,
        StreamMode::Trace,
        output,
        &mut stdout,
    )
    .await
}

pub async fn handle_log(args: LogCommand, output: OutputFormat) -> CliResult<()> {
    let task_id = parse_task_id(&args.task_id)?;
    let mut gateway = DaemonGateway::connect_current_dir().await?;
    let mut stdout = std::io::stdout().lock();
    follow_task(&mut gateway, task_id, StreamMode::Log, output, &mut stdout).await
}

/// Streams a task the daemon knows. WHY ask first: an unknown task never
/// sends an event, so its subscription would wait forever.
async fn follow_task(
    gateway: &mut (impl TaskGateway + EventGateway),
    task_id: TaskId,
    mode: StreamMode,
    output_format: OutputFormat,
    output: &mut impl Write,
) -> CliResult<()> {
    gateway.get_task(&task_id).await?;
    stream_task_events(gateway, task_id, mode, output_format, output).await
}

#[derive(Clone, Copy)]
enum StreamMode {
    Trace,
    Log,
}

async fn stream_task_events(
    gateway: &impl EventGateway,
    task_id: TaskId,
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

    let mut previous = None;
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

        // WHY: termination shares the unified terminal predicate with the
        // task-create wait loop so both stop on the same events.
        let terminal = is_terminal_event(&record.event);
        match output_format {
            OutputFormat::Json => {
                serde_json::to_writer(&mut *output, &record).map_err(CliError::internal)?;
                writeln!(output).map_err(CliError::internal)?;
            }
            OutputFormat::Text => {
                let message =
                    display_event(&record.event).unwrap_or_else(|| record.event.format_readable());
                // WHY: a worker's reply and the step it makes of it are two
                // events with the same words when the model gives no
                // separate reasoning.
                let repeated = matches!(record.event, Event::AgentNodeThinking { .. })
                    && previous.as_ref() == Some(&message);
                if !repeated {
                    match mode {
                        StreamMode::Trace => writeln!(output, "  {message}"),
                        StreamMode::Log => {
                            let timestamp = record.timestamp.format("%H:%M:%S%.3f");
                            writeln!(output, "  [{timestamp}] {message}")
                        }
                    }
                    .map_err(CliError::internal)?;
                }
                previous = Some(message);
            }
        }

        if terminal {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use async_trait::async_trait;
    use koteli_shared::event::{Event, EventRecord};
    use koteli_shared::id::{EventId, TaskId};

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
            _task_id: TaskId,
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
            _task_id: TaskId,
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
            _task_id: TaskId,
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

    /// A daemon that knows at most one task; subscribing to another is a
    /// test failure, since that subscription would never end.
    struct OneTaskDaemon {
        known: Option<TaskId>,
        records: Vec<EventRecord>,
    }

    #[async_trait]
    impl TaskGateway for OneTaskDaemon {
        async fn list_tasks(&mut self) -> CliResult<Vec<koteli_protocol::TaskSummary>> {
            unreachable!("trace lists no tasks")
        }

        async fn get_task(&mut self, task_id: &TaskId) -> CliResult<koteli_protocol::TaskSummary> {
            if self.known != Some(*task_id) {
                return Err(CliError::InvalidInput(format!("task {task_id} not found")));
            }
            Ok(koteli_protocol::TaskSummary {
                id: task_id.to_string(),
                description: "tidy".into(),
                kind: "implement".into(),
                state: "Running".into(),
                created_at: "now".into(),
                session: None,
                parent_id: None,
                ..Default::default()
            })
        }

        async fn cancel_task(&mut self, _task_id: &TaskId) -> CliResult<()> {
            unreachable!("trace cancels nothing")
        }

        async fn retry_task(
            &mut self,
            _task_id: &TaskId,
            _fresh: bool,
        ) -> CliResult<crate::gateway::Retry> {
            unreachable!("trace retries nothing")
        }

        async fn approve_task(&mut self, _task_id: &TaskId, _deny: bool) -> CliResult<bool> {
            unreachable!("trace approves nothing")
        }
    }

    #[async_trait]
    impl EventGateway for OneTaskDaemon {
        async fn subscribe_task(
            &self,
            task_id: TaskId,
        ) -> CliResult<Box<dyn EventSubscription + Send>> {
            assert_eq!(self.known, Some(task_id), "subscribed to an unknown task");
            Ok(Box::new(FakeSubscription {
                records: self.records.clone().into(),
            }))
        }
    }

    #[tokio::test]
    async fn an_unknown_task_fails_at_once_instead_of_waiting_for_events() {
        for mode in [StreamMode::Trace, StreamMode::Log] {
            let mut daemon = OneTaskDaemon {
                known: None,
                records: Vec::new(),
            };
            let mut output = Vec::new();

            let result = follow_task(
                &mut daemon,
                TaskId::new(),
                mode,
                OutputFormat::Text,
                &mut output,
            )
            .await;

            assert!(
                matches!(&result, Err(CliError::InvalidInput(message)) if message.contains("not found")),
                "{result:?}"
            );
            assert!(output.is_empty());
        }

        let task_id = TaskId::new();
        let mut daemon = OneTaskDaemon {
            known: Some(task_id),
            records: vec![record(Event::TaskCompleted(task_id, Ok(())))],
        };
        let mut output = Vec::new();
        follow_task(
            &mut daemon,
            task_id,
            StreamMode::Trace,
            OutputFormat::Text,
            &mut output,
        )
        .await
        .unwrap();
        assert!(String::from_utf8(output).unwrap().contains("completed"));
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
            task_id,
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
            task_id,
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

    #[tokio::test]
    async fn a_log_ends_with_its_task_and_a_reply_and_its_step_print_once() {
        use koteli_shared::event::AgentMessageRole;
        use koteli_shared::id::AgentId;

        let task_id = TaskId::new();
        let id = AgentId::new();
        let reply = |content: &str| Event::AgentNodeMessage {
            id,
            task_id,
            role: AgentMessageRole::Assistant,
            content: content.into(),
        };
        let step = |step: &str| Event::AgentNodeThinking {
            id,
            task_id,
            step: step.into(),
        };
        let gateway = FakeEventGateway {
            records: vec![
                record(reply("Let me read the file first.")),
                record(step("Let me read the file first.")),
                record(reply("Done.")),
                record(step("The file was short, so I stopped.")),
                record(Event::LLMCallCompleted {
                    agent_id: id,
                    task_id,
                    telemetry: Default::default(),
                }),
                record(Event::TaskFailed(
                    task_id,
                    koteli_shared::error::SystemError::Internal("boom".into()),
                )),
                // A finished task's log ends at its end, not when the
                // daemon closes the stream.
                record(Event::TaskStarted(TaskId::new())),
            ],
        };
        let mut output = Vec::new();

        stream_task_events(
            &gateway,
            task_id,
            StreamMode::Log,
            OutputFormat::Text,
            &mut output,
        )
        .await
        .unwrap();

        let output = String::from_utf8(output).unwrap();
        assert_eq!(output.matches("Let me read the file first.").count(), 1);
        assert!(output.contains("Done."), "{output}");
        assert!(output.contains("The file was short"), "{output}");
        assert!(output.contains("model call, ~0 tokens"), "{output}");
        assert!(!output.contains("LlmCallTelemetry"), "{output}");
        assert!(output.contains("failed"), "{output}");
        assert!(!output.contains("started"), "{output}");
        assert!(!output.contains("end of log"), "{output}");
    }

    #[test]
    fn trace_shares_the_unified_event_renderer() {
        let task_id = TaskId::new();
        let event = Event::TaskCompleted(
            task_id,
            Err(koteli_shared::error::SystemError::Internal(
                "worker failed".into(),
            )),
        );

        let output = display_event(&event).unwrap();

        assert!(output.contains("failed"));
        assert!(output.contains("worker failed"));
        assert!(!output.contains("completed"));
    }

    #[tokio::test]
    async fn trace_preserves_unavailable_and_internal_categories() {
        assert!(matches!(
            stream_task_events(
                &UnavailableEventGateway,
                TaskId::new(),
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
                TaskId::new(),
                StreamMode::Log,
                OutputFormat::Text,
                &mut Vec::new(),
            )
            .await,
            Err(CliError::Internal(_))
        ));
    }
}
