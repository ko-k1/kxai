//! `koteli-cli conversation`: the conversations the running daemon keeps
//! (ADR-0015).

use std::io::Write;

use clap::{Args, Subcommand};
use koteli_protocol::{ConversationListResult, ConversationOutcome};

use crate::error::{CliError, CliResult};
use crate::gateway::{ConversationGateway, DaemonGateway};
use crate::output::format::OutputFormat;

#[derive(Args)]
pub struct ConversationCommand {
    /// `list` when absent, as `koteli-cli clients` does.
    #[command(subcommand)]
    pub command: Option<ConversationSubcommand>,
}

#[derive(Subcommand)]
pub enum ConversationSubcommand {
    /// List the daemon's conversations for this project, newest first;
    /// resume one with `koteli-cli chat --resume <id>`
    List,
}

pub async fn handle_conversation(
    command: ConversationCommand,
    output: OutputFormat,
) -> CliResult<()> {
    match command.command.unwrap_or(ConversationSubcommand::List) {
        ConversationSubcommand::List => {
            let gateway = DaemonGateway::connect_current_dir().await?.into_chat();
            let listed = gateway.list_conversations().await?;
            let mut stdout = std::io::stdout().lock();
            print_conversations(&listed, output, &mut stdout)
        }
    }
}

fn print_conversations(
    listed: &ConversationListResult,
    output_format: OutputFormat,
    output: &mut impl Write,
) -> CliResult<()> {
    match output_format {
        // One object per line, as `audit --json` prints its records.
        OutputFormat::Json => {
            for summary in &listed.conversations {
                serde_json::to_writer(&mut *output, summary).map_err(CliError::internal)?;
                writeln!(output).map_err(CliError::internal)?;
            }
        }
        OutputFormat::Text => {
            writeln!(output, "Conversations:").map_err(CliError::internal)?;
            if listed.conversations.is_empty() {
                writeln!(output, "  (none)").map_err(CliError::internal)?;
            }
            for summary in &listed.conversations {
                let state = match (&summary.awaiting, summary.last_outcome) {
                    (Some(prompt), _) => format!("awaiting you: {prompt}"),
                    (None, Some(outcome)) => outcome_label(outcome).to_owned(),
                    (None, None) => "new".to_owned(),
                };
                let retry = if summary.retry_available {
                    ", retry"
                } else {
                    ""
                };
                // WHY only when chosen: absent, the daemon's default applies,
                // which this command does not know.
                let unattended = match summary.unattended {
                    Some(koteli_protocol::UnattendedMode::Wait) => ", unattended: wait",
                    Some(koteli_protocol::UnattendedMode::Automate) => ", unattended: automate",
                    None => "",
                };
                writeln!(
                    output,
                    "  {}  {}  ({} messages, {state}{retry}{unattended})",
                    summary.conversation_id,
                    summary.title.as_deref().unwrap_or("(untitled)"),
                    summary.message_count,
                )
                .map_err(CliError::internal)?;
            }
        }
    }
    // WHY on stderr: stdout stays parseable; a record the daemon could not
    // read is still worth knowing about.
    for unreadable in &listed.unreadable {
        eprintln!(
            "unreadable conversation {}: {}",
            unreadable.conversation_id, unreadable.reason
        );
    }
    Ok(())
}

fn outcome_label(outcome: ConversationOutcome) -> &'static str {
    match outcome {
        ConversationOutcome::Running => "running",
        ConversationOutcome::Completed => "completed",
        ConversationOutcome::Failed => "failed",
        ConversationOutcome::Cancelled => "cancelled",
        ConversationOutcome::Interrupted => "interrupted",
    }
}

#[cfg(test)]
mod tests {
    use koteli_protocol::ConversationSummary;

    use super::*;

    fn summary(id: &str, outcome: Option<ConversationOutcome>) -> ConversationSummary {
        ConversationSummary {
            conversation_id: id.into(),
            title: Some(format!("{id} title")),
            created_at: String::new(),
            updated_at: String::new(),
            message_count: 4,
            last_outcome: outcome,
            retry_available: false,
            unattended: None,
            size_bytes: 0,
            awaiting: None,
            destructive_allowed: false,
        }
    }

    fn listed() -> ConversationListResult {
        let mut waiting = summary("c2", Some(ConversationOutcome::Running));
        waiting.awaiting = Some("write_file".into());
        let mut interrupted = summary("c3", Some(ConversationOutcome::Interrupted));
        interrupted.retry_available = true;
        interrupted.unattended = Some(koteli_protocol::UnattendedMode::Automate);
        ConversationListResult {
            conversations: vec![
                summary("c1", Some(ConversationOutcome::Completed)),
                waiting,
                interrupted,
            ],
            unreadable: Vec::new(),
        }
    }

    #[test]
    fn the_list_says_which_conversation_awaits_the_user() {
        let mut text = Vec::new();
        print_conversations(&listed(), OutputFormat::Text, &mut text).unwrap();
        let text = String::from_utf8(text).unwrap();

        assert!(
            text.contains("c1  c1 title  (4 messages, completed)"),
            "{text}"
        );
        assert!(
            text.contains("c2  c2 title  (4 messages, awaiting you: write_file)"),
            "{text}"
        );
        assert!(
            text.contains("c3  c3 title  (4 messages, interrupted, retry, unattended: automate)"),
            "{text}"
        );
    }

    #[test]
    fn json_prints_one_parseable_summary_per_line() {
        let mut json = Vec::new();
        print_conversations(&listed(), OutputFormat::Json, &mut json).unwrap();
        let json = String::from_utf8(json).unwrap();

        let lines: Vec<serde_json::Value> = json
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[1]["awaiting"], "write_file");
    }

    #[test]
    fn an_empty_list_says_so() {
        let mut text = Vec::new();
        let empty = ConversationListResult::default();
        print_conversations(&empty, OutputFormat::Text, &mut text).unwrap();
        assert!(String::from_utf8(text).unwrap().contains("(none)"));
    }
}
