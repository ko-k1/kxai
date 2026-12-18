//! `koteli-cli audit`: the security decisions the daemon's journal keeps.

use std::io::Write;

use clap::Args;
use koteli_shared::event::{DecisionOutcome, Event, EventRecord};
use koteli_shared::id::TaskId;

use crate::commands::ids::parse_task_id;
use crate::error::{CliError, CliResult};
use crate::gateway::{AuditGateway, DaemonGateway};
use crate::output::format::{OutputFormat, write_json_line};

#[derive(Args)]
pub struct AuditCommand {
    /// Only decisions about this task
    #[arg(long)]
    pub task: Option<String>,
    /// Only denials
    #[arg(long)]
    pub denied: bool,
}

pub async fn handle_audit(args: AuditCommand, output: OutputFormat) -> CliResult<()> {
    let task = args.task.as_deref().map(parse_task_id).transpose()?;
    let gateway = DaemonGateway::connect_current_dir().await?;
    let mut stdout = std::io::stdout().lock();
    print_audit(&gateway, task, args.denied, output, &mut stdout).await
}

async fn print_audit(
    gateway: &impl AuditGateway,
    task: Option<TaskId>,
    denied_only: bool,
    output_format: OutputFormat,
    output: &mut impl Write,
) -> CliResult<()> {
    let records: Vec<EventRecord> = gateway
        .security_decisions()
        .await?
        .into_iter()
        .filter(|record| {
            let Event::SecurityDecision(decision) = &record.event else {
                return false;
            };
            task.is_none_or(|task| decision.task_id == Some(task))
                && (!denied_only || decision.outcome == DecisionOutcome::Denied)
        })
        .collect();
    match output_format {
        OutputFormat::Json => {
            for record in &records {
                write_json_line(output, record)?;
            }
        }
        // WHY no header for none: an empty list says `No <things>.` and its
        // hint, as every list does (I-101 M4).
        OutputFormat::Text if records.is_empty() => {
            writeln!(output, "No security decisions.").map_err(CliError::internal)?;
        }
        OutputFormat::Text => {
            writeln!(output, "Security decisions:").map_err(CliError::internal)?;
            for record in &records {
                writeln!(output, "  {}", line(record)).map_err(CliError::internal)?;
            }
        }
    }
    Ok(())
}

/// One decision: when, what, and the task, agent, or session it belongs to.
fn line(record: &EventRecord) -> String {
    let Event::SecurityDecision(decision) = &record.event else {
        return String::new();
    };
    let mut line = format!(
        "[{}] {}",
        record.timestamp.format("%Y-%m-%d %H:%M:%S"),
        decision.summary()
    );
    let mut about = Vec::new();
    if let Some(task) = decision.task_id {
        about.push(format!("task {task}"));
    }
    if let Some(agent) = decision.agent {
        about.push(format!("agent {agent}"));
    }
    if let Some(session) = &decision.session {
        about.push(format!("session {session}"));
    }
    if !about.is_empty() {
        line.push_str(&format!(" ({})", about.join(", ")));
    }
    line
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;
    use chrono::{TimeZone, Utc};
    use koteli_shared::event::{DecidedBy, DecisionAction, DecisionPoint, SecurityDecision};
    use koteli_shared::id::EventId;

    use super::*;

    struct Recorded(Vec<EventRecord>);

    #[async_trait]
    impl AuditGateway for Recorded {
        async fn security_decisions(&self) -> CliResult<Vec<EventRecord>> {
            Ok(self.0.clone())
        }
    }

    fn record(decision: SecurityDecision) -> EventRecord {
        EventRecord {
            id: EventId::new(),
            timestamp: Utc.with_ymd_and_hms(2026, 11, 10, 9, 30, 0).unwrap(),
            agent_id: decision.agent,
            event: Event::SecurityDecision(decision),
            reasoning: None,
            parent_id: None,
        }
    }

    fn trail(task: TaskId) -> Recorded {
        Recorded(vec![
            record(
                SecurityDecision::new(
                    DecisionOutcome::Denied,
                    DecisionPoint::Capability,
                    DecidedBy::Policy,
                    "src/b.rs",
                    DecisionAction::Write,
                )
                .with_task(task)
                .with_reason("outside the agent's capability grants"),
            ),
            record(
                SecurityDecision::new(
                    DecisionOutcome::Allowed,
                    DecisionPoint::Confirmation,
                    DecidedBy::Human,
                    "destructive tools",
                    DecisionAction::PreAllow,
                )
                .with_session("conversation-1"),
            ),
        ])
    }

    async fn printed(
        gateway: &Recorded,
        task: Option<TaskId>,
        denied: bool,
        format: OutputFormat,
    ) -> String {
        let mut out = Vec::new();
        print_audit(gateway, task, denied, format, &mut out)
            .await
            .unwrap();
        String::from_utf8(out).unwrap()
    }

    #[tokio::test]
    async fn text_lists_each_decision_with_what_it_belongs_to() {
        let task = TaskId::new();
        let text = printed(&trail(task), None, false, OutputFormat::Text).await;

        assert_eq!(
            text,
            format!(
                "Security decisions:\n  \
                 [2026-11-10 09:30:00] denied capability by policy: write src/b.rs — outside the agent's capability grants (task {task})\n  \
                 [2026-11-10 09:30:00] allowed confirmation by human: pre_allow destructive tools (session conversation-1)\n"
            )
        );
    }

    #[tokio::test]
    async fn filters_by_task_and_denial_and_says_when_nothing_matches() {
        let task = TaskId::new();
        let gateway = trail(task);

        let denied = printed(&gateway, None, true, OutputFormat::Text).await;
        assert!(
            denied.contains("src/b.rs") && !denied.contains("pre_allow"),
            "{denied}"
        );
        let other = printed(&gateway, Some(TaskId::new()), false, OutputFormat::Text).await;
        assert_eq!(other, "No security decisions.\n");
    }

    #[tokio::test]
    async fn json_prints_one_record_per_line() {
        let text = printed(&trail(TaskId::new()), None, false, OutputFormat::Json).await;

        let lines: Vec<EventRecord> = text
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(lines.len(), 2);
        assert!(text.contains(r#""point":"capability""#), "{text}");
    }
}
