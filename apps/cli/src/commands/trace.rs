use std::io::Write;

use clap::Args;
use koteli_shared::event::Event;
use koteli_shared::id::TaskId;

use crate::commands::ids::parse_task_id;
use crate::error::{CliError, CliResult};
use crate::gateway::{DaemonGateway, EventGateway};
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
    let gateway = DaemonGateway::connect_current_dir().await?;
    let mut stdout = std::io::stdout().lock();
    stream_task_events(&gateway, task_id, StreamMode::Trace, output, &mut stdout).await
}

pub async fn handle_log(args: LogCommand, output: OutputFormat) -> CliResult<()> {
    let task_id = parse_task_id(&args.task_id)?;
    let gateway = DaemonGateway::connect_current_dir().await?;
    let mut stdout = std::io::stdout().lock();
    stream_task_events(&gateway, task_id, StreamMode::Log, output, &mut stdout).await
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
