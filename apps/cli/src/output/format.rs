use std::io::Write;

use clap::ValueEnum;
use serde::Serialize;

use crate::error::{CliError, CliResult};

/// Stable stdout representation selected at the CLI boundary.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub enum OutputFormat {
    #[default]
    Text,
    Json,
}

impl OutputFormat {
    pub fn require_text(self, command: &str) -> CliResult<()> {
        match self {
            Self::Text => Ok(()),
            Self::Json => Err(CliError::Unsupported(format!(
                "`{command}` is interactive and does not support JSON output"
            ))),
        }
    }
}

/// A delegation's progress line, labelled with its task.
///
/// WHY: delegations of one chat turn may run at once and their lines
/// interleave; the label is the end of the `Coding task task-…` id each
/// delegation's report names. Not the start: task ids are UUIDv7, whose
/// leading digits are the creation time, so tasks one turn delegates
/// together share them.
pub fn progress_line(task_id: &koteli_shared::id::TaskId, text: &str) -> String {
    let id = task_id.to_string();
    let tail = id.get(id.len().saturating_sub(8)..).unwrap_or(&id);
    format!("[task …{tail}] {text}")
}

/// Write `value` as one JSON line, the NDJSON the commands print with
/// `--output json`.
pub fn write_json_line(output: &mut impl Write, value: &impl Serialize) -> CliResult<()> {
    serde_json::to_writer(&mut *output, value).map_err(CliError::internal)?;
    writeln!(output).map_err(CliError::internal)
}

pub fn render_json(value: &impl Serialize) -> CliResult<String> {
    serde_json::to_string_pretty(value)
        .map(|mut json| {
            json.push('\n');
            json
        })
        .map_err(CliError::internal)
}

/// What a list of tasks or agents, or the world's status, prints on a daemon
/// that runs no coding tasks: the sentence the daemon refuses one with, as a
/// line (I-101 M2).
pub fn no_coding_tasks() -> String {
    let sentence = koteli_protocol::wording::NO_CODING_TASKS;
    let mut letters = sentence.chars();
    let first: String = letters
        .next()
        .map(char::to_uppercase)
        .into_iter()
        .flatten()
        .collect();
    format!("{first}{}.\n", letters.as_str())
}

pub fn render_table(headers: &[&str], rows: &[Vec<String>]) -> String {
    if rows.is_empty() {
        return "No results.\n".to_owned();
    }
    let mut col_widths: Vec<usize> = headers.iter().map(|h| h.len()).collect();
    for row in rows {
        for (i, cell) in row.iter().enumerate() {
            if i < col_widths.len() {
                col_widths[i] = col_widths[i].max(cell.len());
            }
        }
    }

    let sep: String = col_widths
        .iter()
        .map(|w| "-".repeat(*w + 2))
        .collect::<Vec<_>>()
        .join("+");

    let mut output = String::new();
    output.push_str(&sep);
    output.push('\n');
    for (i, h) in headers.iter().enumerate() {
        output.push_str(&format!(" {:width$} ", h, width = col_widths[i]));
        if i < headers.len() - 1 {
            output.push('|');
        }
    }
    output.push('\n');
    output.push_str(&sep);
    output.push('\n');

    for row in rows {
        for (i, width) in col_widths.iter().enumerate() {
            let cell = row.get(i).map_or("", String::as_str);
            output.push_str(&format!(" {:width$} ", cell, width = *width));
            if i < col_widths.len() - 1 {
                output.push('|');
            }
        }
        output.push('\n');
    }
    output.push_str(&sep);
    output.push('\n');
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_rendering_is_deterministic_and_terminal_independent() {
        assert_eq!(
            render_table(&["ID", "State"], &[vec!["task-1".into(), "Running".into()]]),
            concat!(
                "--------+---------\n",
                " ID     | State\x20\x20\x20\n",
                "--------+---------\n",
                " task-1 | Running\x20\n",
                "--------+---------\n",
            )
        );
    }

    #[test]
    fn empty_table_has_an_explicit_message() {
        assert_eq!(render_table(&["ID"], &[]), "No results.\n");
    }

    #[test]
    fn ragged_rows_are_padded_or_truncated_to_the_declared_schema() {
        assert_eq!(
            render_table(
                &["ID", "State"],
                &[
                    vec!["task-1".into()],
                    vec!["task-2".into(), "Done".into(), "ignored".into()],
                ],
            ),
            concat!(
                "--------+-------\n",
                " ID     | State\x20\n",
                "--------+-------\n",
                " task-1 |\x20\x20\x20\x20\x20\x20\x20\n",
                " task-2 | Done\x20\x20\n",
                "--------+-------\n",
            )
        );
    }

    #[test]
    fn json_output_is_pretty_and_newline_terminated() {
        assert_eq!(
            render_json(&serde_json::json!({"state": "ready"})).unwrap(),
            "{\n  \"state\": \"ready\"\n}\n"
        );
    }

    #[test]
    fn tasks_delegated_together_get_different_labels() {
        // Two ids from one live run, created in the same millisecond.
        let label = |id: &str| progress_line(&id.parse().unwrap(), "thinking");
        assert_eq!(
            label("task-01a19fca-9347-7b40-bd5d-2311269ee51d"),
            "[task …269ee51d] thinking"
        );
        assert_eq!(
            label("task-01a19fca-9347-7b40-bd5d-232a0b4688b4"),
            "[task …0b4688b4] thinking"
        );
    }
}
