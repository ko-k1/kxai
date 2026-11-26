//! `koteli-cli memory`: the project memory (I-054).

use std::io::Write;

use clap::{Args, Subcommand};
use koteli_protocol::{MemoryItemSummary, MemoryListResult};

use crate::error::{CliError, CliResult};
use crate::gateway::{DaemonGateway, MemoryGateway};
use crate::output::format::OutputFormat;

#[derive(Subcommand)]
pub enum MemoryCommand {
    /// List what finished tasks taught, newest first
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
    let MemoryListResult { items } = gateway.list_memory(file).await?;
    match output_format {
        OutputFormat::Json => {
            for item in &items {
                serde_json::to_writer(&mut *output, item).map_err(CliError::internal)?;
                writeln!(output).map_err(CliError::internal)?;
            }
        }
        OutputFormat::Text => {
            writeln!(output, "Project memory:").map_err(CliError::internal)?;
            if items.is_empty() {
                writeln!(output, "  (none)").map_err(CliError::internal)?;
            }
            for item in &items {
                writeln!(output, "  {}", line(item)).map_err(CliError::internal)?;
            }
        }
    }
    Ok(())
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

    struct Remembered(Vec<MemoryItemSummary>, Option<String>);

    #[async_trait]
    impl MemoryGateway for Remembered {
        async fn list_memory(&mut self, file: Option<&str>) -> CliResult<MemoryListResult> {
            self.1 = file.map(str::to_owned);
            Ok(MemoryListResult {
                items: self.0.clone(),
            })
        }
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
             task-01a212e9-82e2-7cd1] Tests failed: sub(5, 3) was 8 (model:reviewer) — src/lib.rs · about add\n"
        );
    }

    #[tokio::test]
    async fn json_is_one_item_per_line_and_an_empty_memory_says_none() {
        let mut gateway = Remembered(vec![item("verified", false, "system")], None);
        let mut out = Vec::new();
        print_memory(&mut gateway, None, OutputFormat::Json, &mut out)
            .await
            .unwrap();
        let parsed: MemoryItemSummary =
            serde_json::from_str(String::from_utf8(out).unwrap().trim()).unwrap();
        assert_eq!(parsed.status, "verified");

        let mut empty = Remembered(Vec::new(), None);
        let mut out = Vec::new();
        print_memory(&mut empty, None, OutputFormat::Text, &mut out)
            .await
            .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "Project memory:\n  (none)\n"
        );
    }
}
