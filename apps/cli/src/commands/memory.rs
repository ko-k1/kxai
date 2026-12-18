//! `koteli-cli memory`: the project memory (I-054) and what the user taught
//! (I-093 S3).

use std::io::Write;

use clap::{Args, Subcommand};
use koteli_protocol::{MemoryItemSummary, MemoryListResult, TaughtItemSummary};

use crate::error::{CliError, CliResult};
use crate::gateway::{DaemonGateway, MemoryGateway};
use crate::output::format::{OutputFormat, write_json_line};

#[derive(Subcommand)]
pub enum MemoryCommand {
    /// List what finished tasks taught, newest first, then what you taught koteli
    List(MemoryListArgs),
}

#[derive(Args)]
pub struct MemoryListArgs {
    /// Only items resting on this project-relative file
    #[arg(long)]
    pub file: Option<String>,
}

pub async fn handle_memory(command: MemoryCommand, output: OutputFormat) -> CliResult<()> {
    match command {
        MemoryCommand::List(args) => {
            let mut gateway = DaemonGateway::connect_current_dir().await?;
            let mut stdout = std::io::stdout().lock();
            print_memory(&mut gateway, args.file.as_deref(), output, &mut stdout).await
        }
    }
}

async fn print_memory(
    gateway: &mut impl MemoryGateway,
    file: Option<&str>,
    output_format: OutputFormat,
    output: &mut impl Write,
) -> CliResult<()> {
    let MemoryListResult { items, taught } = gateway.list_memory(file).await?;
    match output_format {
        OutputFormat::Json => {
            for item in &items {
                write_json_line(output, item)?;
            }
            // WHY `kind`: a script reading these lines already tells items
            // apart by it; a taught item is one more kind, not a new shape.
            for item in &taught {
                write_json_line(output, &TaughtLine::from(item))?;
            }
        }
        // WHY one line when both parts are empty: an empty list says `No
        // <things>.` and its hint, as every list does (I-101 M4); a part
        // keeps `(none)` under its header while the other has items.
        OutputFormat::Text if items.is_empty() && taught.is_empty() => {
            writeln!(
                output,
                "No memory. Ask koteli to remember something, or edit ~/.koteli/MEMORY.md."
            )
            .map_err(CliError::internal)?;
        }
        OutputFormat::Text => {
            writeln!(output, "Project memory:").map_err(CliError::internal)?;
            if items.is_empty() {
                writeln!(output, "  (none)").map_err(CliError::internal)?;
            }
            for item in &items {
                writeln!(output, "  {}", line(item)).map_err(CliError::internal)?;
            }
            writeln!(
                output,
                "Taught memory (remove one with /memory remove <n> in a chat):"
            )
            .map_err(CliError::internal)?;
            if taught.is_empty() {
                writeln!(output, "  (none)").map_err(CliError::internal)?;
            }
            for item in &taught {
                writeln!(output, "  {}. [{}] {}", item.number, item.scope, item.text)
                    .map_err(CliError::internal)?;
            }
        }
    }
    Ok(())
}

/// A taught item as one JSON line.
#[derive(serde::Serialize)]
struct TaughtLine<'a> {
    kind: &'static str,
    number: u32,
    scope: &'a str,
    text: &'a str,
}

impl<'a> From<&'a TaughtItemSummary> for TaughtLine<'a> {
    fn from(item: &'a TaughtItemSummary) -> Self {
        Self {
            kind: "taught",
            number: item.number,
            scope: &item.scope,
            text: &item.text,
        }
    }
}

/// `[failure · unverified · 2026-11-25 · task-…] statement — src/a.rs`,
/// with `stale` and a model's provenance shown when they apply.
fn line(item: &MemoryItemSummary) -> String {
    let status = if item.stale {
        format!("{}, stale", item.status)
    } else {
        item.status.clone()
    };
    let date = item.recorded_at.get(..10).unwrap_or(&item.recorded_at);
    // WHY the whole id: a task id begins with its creation time, so a
    // prefix names every task of a day alike, and `task status` needs it.
    let mut line = format!(
        "[{} · {status} · {date} · {}] {}",
        item.kind, item.task_id, item.statement
    );
    if item.provenance != "system" {
        line.push_str(&format!(" ({})", item.provenance));
    }
    if !item.files.is_empty() {
        line.push_str(&format!(" — {}", item.files.join(", ")));
    }
    if !item.entities.is_empty() {
        let names: Vec<&str> = item
            .entities
            .iter()
            .map(|id| {
                let body = id.split('#').next().unwrap_or(id);
                body.rsplit("::").next().unwrap_or(body)
            })
            .collect();
        line.push_str(&format!(" · about {}", names.join(", ")));
    }
    line
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;

    use super::*;

    struct Remembered(
        Vec<MemoryItemSummary>,
        Option<String>,
        Vec<TaughtItemSummary>,
    );

    #[async_trait]
    impl MemoryGateway for Remembered {
        async fn list_memory(&mut self, file: Option<&str>) -> CliResult<MemoryListResult> {
            self.1 = file.map(str::to_owned);
            Ok(MemoryListResult {
                items: self.0.clone(),
                taught: self.2.clone(),
            })
        }
    }

    fn taught(number: u32, scope: &str, text: &str) -> TaughtItemSummary {
        TaughtItemSummary {
            number,
            scope: scope.into(),
            text: text.into(),
        }
    }

    #[tokio::test]
    async fn the_taught_items_follow_the_project_memory_in_text_and_json() {
        let mut gateway = Remembered(
            Vec::new(),
            None,
            vec![
                taught(1, "user", "use tabs"),
                taught(2, "project", "run cargo fmt"),
            ],
        );
        let mut text = Vec::new();
        print_memory(&mut gateway, None, OutputFormat::Text, &mut text)
            .await
            .unwrap();
        assert_eq!(
            String::from_utf8(text).unwrap(),
            "Project memory:\n  (none)\nTaught memory (remove one with /memory remove <n> in a chat):\n  1. [user] use tabs\n  2. [project] run cargo fmt\n"
        );
        let mut json = Vec::new();
        print_memory(&mut gateway, None, OutputFormat::Json, &mut json)
            .await
            .unwrap();
        let lines: Vec<serde_json::Value> = String::from_utf8(json)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(
            lines,
            vec![
                serde_json::json!({"kind": "taught", "number": 1, "scope": "user", "text": "use tabs"}),
                serde_json::json!({"kind": "taught", "number": 2, "scope": "project", "text": "run cargo fmt"}),
            ]
        );
    }

    fn item(status: &str, stale: bool, provenance: &str) -> MemoryItemSummary {
        MemoryItemSummary {
            id: "task-1-1".into(),
            kind: "failure".into(),
            status: status.into(),
            stale,
            statement: "Tests failed: sub(5, 3) was 8".into(),
            provenance: provenance.into(),
            files: vec!["src/lib.rs".into()],
            task_id: "task-01a212e9-82e2-7cd1".into(),
            recorded_at: "2026-11-26T10:00:00+00:00".into(),
            entities: Vec::new(),
        }
    }

    #[tokio::test]
    async fn text_lists_each_item_with_its_status_staleness_and_provenance() {
        let mut gateway = Remembered(
            vec![item("unverified", true, "system"), {
                let mut about = item("superseded", false, "model:reviewer");
                about.entities = vec!["rust:src/lib.rs::Calc::add#method".into()];
                about
            }],
            None,
            Vec::new(),
        );
        let mut out = Vec::new();

        print_memory(
            &mut gateway,
            Some("src/lib.rs"),
            OutputFormat::Text,
            &mut out,
        )
        .await
        .unwrap();

        let text = String::from_utf8(out).unwrap();
        assert_eq!(
            gateway.1.as_deref(),
            Some("src/lib.rs"),
            "the filter is sent"
        );
        assert_eq!(
            text,
            "Project memory:\n  [failure · unverified, stale · 2026-11-26 · task-01a212e9-82e2-7cd1] Tests \
             failed: sub(5, 3) was 8 — src/lib.rs\n  [failure · superseded · 2026-11-26 · \
             task-01a212e9-82e2-7cd1] Tests failed: sub(5, 3) was 8 (model:reviewer) — src/lib.rs · about add\n\
             Taught memory (remove one with /memory remove <n> in a chat):\n  (none)\n"
        );
    }

    #[tokio::test]
    async fn json_is_one_item_per_line_and_an_empty_memory_says_none() {
        let mut gateway = Remembered(vec![item("verified", false, "system")], None, Vec::new());
        let mut out = Vec::new();
        print_memory(&mut gateway, None, OutputFormat::Json, &mut out)
            .await
            .unwrap();
        let parsed: MemoryItemSummary =
            serde_json::from_str(String::from_utf8(out).unwrap().trim()).unwrap();
        assert_eq!(parsed.status, "verified");

        let mut empty = Remembered(Vec::new(), None, Vec::new());
        let mut out = Vec::new();
        print_memory(&mut empty, None, OutputFormat::Text, &mut out)
            .await
            .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "No memory. Ask koteli to remember something, or edit ~/.koteli/MEMORY.md.\n"
        );
    }
}
