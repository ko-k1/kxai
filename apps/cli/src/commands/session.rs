//! `koteli-cli session`: the sessions the running daemon keeps (ADR-0015).
//! `koteli-cli conversation` is its name before 2026-12, kept for one
//! migration release.

use std::io::Write;

use clap::{Args, Subcommand};
use koteli_protocol::{ConversationListResult, ConversationOutcome};

use crate::error::{CliError, CliResult};
use crate::gateway::{ConversationGateway, DaemonGateway};
use crate::output::format::OutputFormat;

/// What the old command name prints on stderr before its output.
pub(crate) const OLD_NAME_NOTICE: &str = "koteli-cli conversation is now koteli-cli session; \
     the old name works until the next release";

#[derive(Args)]
pub struct SessionCommand {
    /// `list` when absent, as `koteli-cli clients` does.
    #[command(subcommand)]
    pub command: Option<SessionSubcommand>,
}

#[derive(Subcommand)]
pub enum SessionSubcommand {
    /// List the daemon's sessions for this project, newest first; resume
    /// one with `koteli-cli chat --resume <id>`
    List,
}

/// Which name the command was called by: the old one keeps its output, so a
/// script written against it reads what it always read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalledAs {
    Session,
    /// `koteli-cli conversation`.
    OldName,
}

pub async fn handle_session(
    command: SessionCommand,
    output: OutputFormat,
    called_as: CalledAs,
) -> CliResult<()> {
    if called_as == CalledAs::OldName {
        // WHY stderr: stdout stays what a script parses.
        eprintln!("{OLD_NAME_NOTICE}");
    }
    match command.command.unwrap_or(SessionSubcommand::List) {
        SessionSubcommand::List => {
            let gateway = DaemonGateway::connect_current_dir().await?.into_chat();
            let listed = gateway.list_conversations().await?;
            let mut stdout = std::io::stdout().lock();
            print_sessions(&listed, output, called_as, &mut stdout)
        }
    }
}

fn print_sessions(
    listed: &ConversationListResult,
    output_format: OutputFormat,
    called_as: CalledAs,
    output: &mut impl Write,
) -> CliResult<()> {
    match output_format {
        // One object per line, as `audit --json` prints its records.
        OutputFormat::Json => {
            for summary in &listed.conversations {
                let mut line = serde_json::to_value(summary).map_err(CliError::internal)?;
                // WHY renamed here: the summary type keeps its wire name
                // until the Rust names move (S3d); this output says
                // `session_id`, and the old command name keeps
                // `conversation_id`.
                if called_as == CalledAs::Session
                    && let Some(object) = line.as_object_mut()
                    && let Some(id) = object.remove("conversation_id")
                {
                    object.insert("session_id".into(), id);
                }
                serde_json::to_writer(&mut *output, &line).map_err(CliError::internal)?;
                writeln!(output).map_err(CliError::internal)?;
            }
        }
        OutputFormat::Text => {
            writeln!(output, "Sessions:").map_err(CliError::internal)?;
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
            "unreadable session {}: {}",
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
    fn the_list_says_which_session_awaits_the_user() {
        let mut text = Vec::new();
        print_sessions(&listed(), OutputFormat::Text, CalledAs::Session, &mut text).unwrap();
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

    fn json_lines(called_as: CalledAs) -> Vec<serde_json::Value> {
        let mut json = Vec::new();
        print_sessions(&listed(), OutputFormat::Json, called_as, &mut json).unwrap();
        String::from_utf8(json)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    /// `session --output json` names each session `session_id`; the old
    /// command name keeps `conversation_id`, so a script on it still reads.
    #[test]
    fn json_prints_one_parseable_summary_per_line_under_either_name() {
        let lines = json_lines(CalledAs::Session);
        let old = json_lines(CalledAs::OldName);

        assert_eq!(lines.len(), 3);
        assert_eq!(lines[1]["awaiting"], "write_file");
        assert_eq!(lines[0]["session_id"], "c1");
        assert!(lines[0].get("conversation_id").is_none(), "{}", lines[0]);
        assert_eq!(old[0]["conversation_id"], "c1");
        assert!(old[0].get("session_id").is_none(), "{}", old[0]);
    }

    #[test]
    fn an_empty_list_says_so() {
        let mut text = Vec::new();
        let empty = ConversationListResult::default();
        print_sessions(&empty, OutputFormat::Text, CalledAs::Session, &mut text).unwrap();
        assert!(String::from_utf8(text).unwrap().contains("(none)"));
    }
}
