//! `koteli-cli world`: the Semantic World (I-055).

use std::io::Write;

use clap::Subcommand;
use koteli_protocol::{WorldEntityResult, WorldStatusResult, WorldWhyResult};

use crate::error::{CliError, CliResult};
use crate::gateway::{DaemonGateway, WorldGateway};
use crate::output::format::{OutputFormat, write_json_line};

#[derive(Subcommand)]
pub enum WorldCommand {
    /// The world's version, how many entities it tracks, and its newest steps
    Status,
    /// The entities of a file and their versions
    Entity {
        /// An entity id (`file:…`, `rust:…`) or a project-relative path
        target: String,
    },
    /// Why a definition, file, or task is the way it is: the world versions
    /// that changed it, who made them, their evidence, and the assumptions
    /// they invalidated (I-079)
    Why {
        /// A definition (`<path>::<name>` or an entity id), a project-relative
        /// path, or a task id
        target: String,
        /// How many steps back to walk (default 3, at most 5)
        #[arg(long)]
        depth: Option<usize>,
    },
}

pub async fn handle_world(command: WorldCommand, output: OutputFormat) -> CliResult<()> {
    let mut gateway = DaemonGateway::connect_current_dir().await?;
    let mut stdout = std::io::stdout().lock();
    run(&mut gateway, command, output, &mut stdout).await
}

async fn run(
    gateway: &mut impl WorldGateway,
    command: WorldCommand,
    format: OutputFormat,
    output: &mut impl Write,
) -> CliResult<()> {
    match command {
        WorldCommand::Status => {
            let status = gateway.world_status().await?;
            match format {
                OutputFormat::Json => write_json_line(output, &status),
                OutputFormat::Text if gateway.runs_coding_tasks() == Some(false) => {
                    write!(output, "{}", crate::output::format::no_coding_tasks())
                        .map_err(CliError::internal)
                }
                OutputFormat::Text => text_status(output, &status),
            }
        }
        WorldCommand::Entity { target } => {
            let entity = gateway.world_entity(&target).await?;
            match format {
                OutputFormat::Json => write_json_line(output, &entity),
                OutputFormat::Text => text_entity(output, &entity),
            }
        }
        WorldCommand::Why { target, depth } => {
            let why = gateway.world_why(&target, depth).await?;
            match format {
                OutputFormat::Json => write_json_line(output, &why),
                OutputFormat::Text => text_why(output, &why),
            }
        }
    }
}

fn text_status(output: &mut impl Write, status: &WorldStatusResult) -> CliResult<()> {
    writeln!(
        output,
        "World v{}: {} entities tracked",
        status.world_version, status.entities_tracked
    )
    .map_err(CliError::internal)?;
    for version in &status.latest {
        // WHY "outside": the world's mark for an edit it observed rather than
        // a commit of koteli's (I-061 S2).
        let by = match version.session.as_deref() {
            Some(session) => format!(" (chat {session})"),
            None if version.commit == "outside" => " (outside koteli)".to_owned(),
            None => String::new(),
        };
        writeln!(
            output,
            "  v{} {}{by}: {} — {} changed",
            version.world_version,
            version.at.get(..19).unwrap_or(&version.at),
            version.files.join(", "),
            version.entities.len()
        )
        .map_err(CliError::internal)?;
    }
    Ok(())
}

/// The answer as a tree: each node under the one that reached it, with the
/// link that did.
fn text_why(output: &mut impl Write, why: &WorldWhyResult) -> CliResult<()> {
    writeln!(output, "Why {}:", why.target).map_err(CliError::internal)?;
    if why.nodes.len() <= 1 {
        writeln!(output, "  (no recorded cause)").map_err(CliError::internal)?;
    }
    for node in why.nodes.iter().skip(1) {
        let indent = "  ".repeat(node.depth);
        let via = node.via.as_deref().unwrap_or("");
        writeln!(output, "{indent}{via} {}", node.label).map_err(CliError::internal)?;
    }
    for line in &why.cut {
        writeln!(output, "  … {line}").map_err(CliError::internal)?;
    }
    Ok(())
}

fn text_entity(output: &mut impl Write, entity: &WorldEntityResult) -> CliResult<()> {
    // WHY one line: a file with nothing to show reads as an empty list does
    // (I-101 M4); with evidence or causes, an empty part keeps `(none)`.
    if entity.entities.is_empty() && entity.evidence.is_empty() && entity.causal.is_empty() {
        writeln!(output, "No entities in {}.", entity.path).map_err(CliError::internal)?;
        return Ok(());
    }
    writeln!(output, "Entities of {}:", entity.path).map_err(CliError::internal)?;
    if entity.entities.is_empty() {
        writeln!(output, "  (none)").map_err(CliError::internal)?;
    }
    for summary in &entity.entities {
        let span = summary
            .span
            .map(|[first, last]| format!(" lines {first}-{last}"))
            .unwrap_or_default();
        let changed = if summary.changed {
            ", changed since"
        } else {
            ""
        };
        let by = summary
            .changed_by
            .as_deref()
            .map(|by| match by {
                "outside koteli" => " outside koteli".to_owned(),
                by => format!(" by {by}"),
            })
            .unwrap_or_default();
        let renamed = summary
            .renamed_from
            .as_deref()
            .map(|from| format!(" (renamed from {from})"))
            .unwrap_or_default();
        writeln!(
            output,
            "  {} v{}{by}{span}{changed}{renamed}",
            summary.id, summary.version
        )
        .map_err(CliError::internal)?;
    }
    if !entity.evidence.is_empty() {
        writeln!(output, "Evidence (newest first):").map_err(CliError::internal)?;
    }
    for item in &entity.evidence {
        let by = if item.provenance == "system" {
            String::new()
        } else {
            format!(" ({})", item.provenance)
        };
        let attempt = if item.attempt > 0 {
            format!(" attempt {}", item.attempt)
        } else {
            String::new()
        };
        writeln!(
            output,
            "  [{} {} · v{} · {}{attempt}] {}{by}",
            item.kind,
            item.outcome,
            item.world_version,
            if item.task_id.is_empty() {
                item.source.as_deref().unwrap_or_default()
            } else {
                &item.task_id
            },
            item.statement
        )
        .map_err(CliError::internal)?;
    }
    if !entity.causal.is_empty() {
        writeln!(output, "Causes:").map_err(CliError::internal)?;
    }
    for edge in &entity.causal {
        writeln!(output, "  {} {} {}", edge.from, edge.kind, edge.to)
            .map_err(CliError::internal)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;
    use koteli_protocol::{WorldEntitySummary, WorldVersionSummary};

    use super::*;

    struct Fixed(Option<String>);

    #[async_trait]
    impl WorldGateway for Fixed {
        async fn world_status(&mut self) -> CliResult<WorldStatusResult> {
            Ok(WorldStatusResult {
                world_version: 2,
                entities_tracked: 3,
                latest: vec![
                    WorldVersionSummary {
                        world_version: 2,
                        at: "2026-11-26T10:00:00.123+00:00".into(),
                        commit: "c".into(),
                        session: Some("chat-1".into()),
                        files: vec!["src/lib.rs".into()],
                        entities: vec![
                            "file:src/lib.rs".into(),
                            "rust:src/lib.rs::add#function".into(),
                        ],
                    },
                    WorldVersionSummary {
                        world_version: 1,
                        at: "2026-11-26T09:00:00+00:00".into(),
                        commit: "outside".into(),
                        session: None,
                        files: vec!["src/lib.rs".into()],
                        entities: vec!["rust:src/lib.rs::add#function".into()],
                    },
                ],
            })
        }

        async fn world_entity(&mut self, target: &str) -> CliResult<WorldEntityResult> {
            self.0 = Some(target.to_owned());
            Ok(WorldEntityResult {
                path: "src/lib.rs".into(),
                entities: vec![
                    WorldEntitySummary {
                        changed_by: Some("outside koteli".into()),
                        renamed_from: None,
                        id: "file:src/lib.rs".into(),
                        kind: "file".into(),
                        span: None,
                        version: 2,
                        changed: false,
                    },
                    WorldEntitySummary {
                        changed_by: Some("task-1".into()),
                        renamed_from: None,
                        id: "rust:src/lib.rs::add#function".into(),
                        kind: "rust_symbol".into(),
                        span: Some([1, 3]),
                        version: 1,
                        changed: true,
                    },
                ],
                evidence: vec![koteli_protocol::WorldEvidenceSummary {
                    id: "t-e1".into(),
                    kind: "check".into(),
                    outcome: "failed".into(),
                    statement: "Tests: add_works".into(),
                    provenance: "system".into(),
                    task_id: "task-1".into(),
                    source: None,
                    attempt: 1,
                    world_version: 1,
                    about: vec!["file:src/lib.rs".into()],
                    at: "2026-11-26T10:00:00+00:00".into(),
                }],
                causal: vec![koteli_protocol::WorldCausalSummary {
                    from: "attempt:task-1/2".into(),
                    kind: "triggered_by".into(),
                    to: "evidence:t-e1".into(),
                }],
            })
        }

        async fn world_why(
            &mut self,
            target: &str,
            depth: Option<usize>,
        ) -> CliResult<WorldWhyResult> {
            self.0 = Some(format!("{target} depth {}", depth.unwrap_or(0)));
            let node = |id: &str, kind: &str, label: &str, depth: usize, via: Option<&str>| {
                koteli_protocol::WorldWhyNode {
                    id: id.into(),
                    kind: kind.into(),
                    label: label.into(),
                    depth,
                    via: via.map(Into::into),
                }
            };
            Ok(WorldWhyResult {
                target: "src/util.rs::helper#function".into(),
                nodes: vec![
                    node(
                        "entity:x",
                        "entity",
                        "src/util.rs::helper#function",
                        0,
                        None,
                    ),
                    node(
                        "world:2",
                        "version",
                        "world v2 at 2026-11-29 10:00:00: src/util.rs",
                        1,
                        Some("changed_in"),
                    ),
                    node(
                        "task:task-1",
                        "task",
                        "task task-1 (Merged): make helper return 2",
                        2,
                        Some("caused_by"),
                    ),
                    node(
                        "assumption:task-2-a1",
                        "assumption",
                        "assumption of task task-2 about src/util.rs::helper#function: \"returns 1\"",
                        2,
                        Some("invalidated_by"),
                    ),
                ],
                edges: Vec::new(),
                cut: vec!["3 older versions of src/util.rs::helper#function".into()],
            })
        }
    }

    #[tokio::test]
    async fn why_reads_as_a_tree_under_its_target() {
        let (text, asked) = printed(
            WorldCommand::Why {
                target: "src/util.rs::helper".into(),
                depth: Some(2),
            },
            OutputFormat::Text,
        )
        .await;
        assert_eq!(asked.as_deref(), Some("src/util.rs::helper depth 2"));
        assert_eq!(
            text,
            "Why src/util.rs::helper#function:\n  changed_in world v2 at 2026-11-29 10:00:00: src/util.rs\n    caused_by task task-1 (Merged): make helper return 2\n    invalidated_by assumption of task task-2 about src/util.rs::helper#function: \"returns 1\"\n  … 3 older versions of src/util.rs::helper#function\n"
        );
    }

    async fn printed(command: WorldCommand, format: OutputFormat) -> (String, Option<String>) {
        let mut gateway = Fixed(None);
        let mut out = Vec::new();
        run(&mut gateway, command, format, &mut out).await.unwrap();
        (String::from_utf8(out).unwrap(), gateway.0)
    }

    #[tokio::test]
    async fn status_and_entity_read_as_text() {
        let (status, _) = printed(WorldCommand::Status, OutputFormat::Text).await;
        assert_eq!(
            status,
            "World v2: 3 entities tracked\n  v2 2026-11-26T10:00:00 (chat chat-1): src/lib.rs — 2 changed\n  v1 2026-11-26T09:00:00 (outside koteli): src/lib.rs — 1 changed\n"
        );
        let (entity, asked) = printed(
            WorldCommand::Entity {
                target: "src/lib.rs".into(),
            },
            OutputFormat::Text,
        )
        .await;
        assert_eq!(asked.as_deref(), Some("src/lib.rs"));
        assert_eq!(
            entity,
            "Entities of src/lib.rs:\n  file:src/lib.rs v2 outside koteli\n  rust:src/lib.rs::add#function v1 by task-1 lines 1-3, changed since\n\
             Evidence (newest first):\n  [check failed · v1 · task-1 attempt 1] Tests: add_works\n\
             Causes:\n  attempt:task-1/2 triggered_by evidence:t-e1\n"
        );
    }

    /// A daemon that keeps no world steps and says whether it runs coding
    /// tasks.
    struct NoWorld(Option<bool>);

    #[async_trait]
    impl WorldGateway for NoWorld {
        async fn world_status(&mut self) -> CliResult<WorldStatusResult> {
            Ok(WorldStatusResult::default())
        }

        async fn world_entity(&mut self, _: &str) -> CliResult<WorldEntityResult> {
            unreachable!("the test reads the status only")
        }

        async fn world_why(&mut self, _: &str, _: Option<usize>) -> CliResult<WorldWhyResult> {
            unreachable!("the test reads the status only")
        }

        fn runs_coding_tasks(&self) -> Option<bool> {
            self.0
        }
    }

    /// I-101 M2: a daemon without coding tasks says why it keeps no world;
    /// the JSON stays the daemon's result.
    #[tokio::test]
    async fn a_daemon_without_coding_tasks_says_why_it_keeps_no_world() {
        let status = |said| async move {
            let mut out = Vec::new();
            run(
                &mut NoWorld(said),
                WorldCommand::Status,
                OutputFormat::Text,
                &mut out,
            )
            .await
            .unwrap();
            String::from_utf8(out).unwrap()
        };
        assert_eq!(
            status(Some(false)).await,
            "This daemon runs no coding tasks, so it keeps no tasks, agents, or world: start it with `[subagents] run_coding_task = true` in koteli.toml to run them.\n"
        );
        for said in [Some(true), None] {
            assert_eq!(status(said).await, "World v0: 0 entities tracked\n");
        }
        let mut json = Vec::new();
        run(
            &mut NoWorld(Some(false)),
            WorldCommand::Status,
            OutputFormat::Json,
            &mut json,
        )
        .await
        .unwrap();
        let parsed: WorldStatusResult = serde_json::from_slice(&json).unwrap();
        assert_eq!(parsed, WorldStatusResult::default());
    }

    /// I-101 M4: a file with nothing in it reads as an empty list does.
    #[test]
    fn a_file_with_no_entities_says_so() {
        let mut out = Vec::new();
        let none = WorldEntityResult {
            path: "src/empty.rs".into(),
            entities: Vec::new(),
            evidence: Vec::new(),
            causal: Vec::new(),
        };
        text_entity(&mut out, &none).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "No entities in src/empty.rs.\n"
        );
    }

    #[tokio::test]
    async fn json_is_the_daemon_result_on_one_line() {
        let (status, _) = printed(WorldCommand::Status, OutputFormat::Json).await;
        let parsed: WorldStatusResult = serde_json::from_str(status.trim()).unwrap();
        assert_eq!(parsed.world_version, 2);
        assert_eq!(status.lines().count(), 1);
    }
}
