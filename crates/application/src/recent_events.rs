//! The `Recent events` a worker is given about its files (I-059 S3):
//! log-driven context from the event journal.

use std::collections::HashMap;

use koteli_shared::event::{DecisionOutcome, Event, EventRecord};
use koteli_shared::id::TaskId;

/// The most lines a worker is given.
pub const RECENT_EVENT_LINES: usize = 10;
/// The most bytes of lines a worker is given.
pub const RECENT_EVENT_BYTES: usize = 1536;
/// How many of the newest journal records are looked through.
pub const RECENT_EVENT_WINDOW: u64 = 2000;

const PREAMBLE: &str = "Recent events about these files, from koteli's event journal (what other \
    tasks did to them, newest first; a statement after `:` may quote a model or a tool):";

/// The block for a worker on `files` from `records` (oldest first), or
/// `None` when none concerns them.
///
/// WHY only events that name a file, or a task that proposed a change to
/// one: anything else in the journal is about other work and would crowd the
/// context.
pub fn recent_events(records: &[EventRecord], files: &[String]) -> Option<String> {
    let names = |text: &str| files.iter().any(|file| text.contains(file.as_str()));
    // The files each task proposed to change, from its proposals.
    let mut touched: HashMap<TaskId, Vec<String>> = HashMap::new();
    for record in records {
        let (task, paths) = match &record.event {
            Event::ChangeProposed(proposal) => (
                proposal.task_id,
                proposal
                    .changes
                    .iter()
                    .map(|change| change.path.clone())
                    .collect(),
            ),
            Event::AgentNodeToolCall {
                task_id,
                tool,
                args,
                ..
            } => match written_path(tool, args) {
                Some(path) => (*task_id, vec![path]),
                None => continue,
            },
            _ => continue,
        };
        let entry = touched.entry(task).or_default();
        for path in paths {
            if !entry.contains(&path) {
                entry.push(path);
            }
        }
    }
    // WHY one line per task and file: a worker writes a file many times
    // in one attempt; the newest write says it.
    let mut written: std::collections::HashSet<(TaskId, String)> = std::collections::HashSet::new();
    let ours = |task: &TaskId| {
        touched
            .get(task)
            .is_some_and(|paths| paths.iter().any(|path| files.contains(path)))
    };
    let mut lines = Vec::new();
    for record in records.iter().rev() {
        let at = record.timestamp.format("%Y-%m-%d %H:%M");
        let line = match &record.event {
            Event::ChangeProposed(proposal) if ours(&proposal.task_id) => {
                let paths: Vec<&str> = proposal
                    .changes
                    .iter()
                    .map(|change| change.path.as_str())
                    .collect();
                Some(format!(
                    "[{at}] {} proposed a change to {}",
                    proposal.task_id,
                    paths.join(", ")
                ))
            }
            Event::AgentNodeToolCall {
                task_id,
                tool,
                args,
                ..
            } => written_path(tool, args)
                .filter(|path| files.contains(path) && written.insert((*task_id, path.clone())))
                .map(|path| format!("[{at}] {task_id} wrote {path}")),
            Event::TaskFailed(task, error) if ours(task) => Some(format!(
                "[{at}] {task} failed: {}",
                one_line(&error.to_string())
            )),
            Event::TaskCompleted(task, Ok(())) if ours(task) => {
                Some(format!("[{at}] {task} completed"))
            }
            Event::SecurityDecision(decision) if names(&decision.subject) => Some(format!(
                "[{at}] {} {} {}: {}",
                match decision.outcome {
                    DecisionOutcome::Denied => "refused",
                    _ => "allowed",
                },
                decision.action.as_str(),
                decision.subject,
                one_line(&decision.reason)
            )),
            Event::ConflictDetected(conflict) if names(&conflict.description) => Some(format!(
                "[{at}] conflict: {}",
                one_line(&conflict.description)
            )),
            _ => None,
        };
        if let Some(line) = line {
            lines.push(line);
        }
    }
    let mut kept = Vec::new();
    let mut used = 0;
    for line in lines.into_iter().take(RECENT_EVENT_LINES) {
        if used + line.len() > RECENT_EVENT_BYTES {
            break;
        }
        used += line.len();
        kept.push(line);
    }
    (!kept.is_empty()).then(|| format!("{PREAMBLE}\n{}", kept.join("\n")))
}

/// The project path a worker's `write_file` or `edit_file` call named.
fn written_path(tool: &str, args: &str) -> Option<String> {
    if tool != "write_file" && tool != "edit_file" {
        return None;
    }
    let args: serde_json::Value = serde_json::from_str(args).ok()?;
    args.get("path")?
        .as_str()
        .map(|path| path.replace('\\', "/"))
}

fn one_line(text: &str) -> String {
    let joined: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    joined.chars().take(200).collect()
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use koteli_shared::event::{
        ChangeProposal, ChangeType, DecidedBy, DecisionAction, DecisionPoint, FileChange,
        SecurityDecision,
    };
    use koteli_shared::id::{AgentId, EventId, ProposalId, SnapshotId};

    use super::*;

    fn record(event: Event) -> EventRecord {
        EventRecord {
            id: EventId::new(),
            timestamp: Utc::now(),
            agent_id: None,
            event,
            reasoning: None,
            parent_id: None,
        }
    }

    fn proposed(task: TaskId, path: &str) -> EventRecord {
        record(Event::ChangeProposed(ChangeProposal {
            id: ProposalId::new(),
            task_id: task,
            agent_id: AgentId::new(),
            based_on_snapshot: SnapshotId::new(),
            changes: vec![FileChange {
                path: path.into(),
                old_hash: None,
                new_content: Vec::new(),
                change_type: ChangeType::Modify,
            }],
            reasoning: String::new(),
        }))
    }

    #[test]
    fn a_worker_is_told_what_other_tasks_did_to_its_files_newest_first() {
        let (mine, other) = (TaskId::new(), TaskId::new());
        let wrote = |task: TaskId, tool: &str, path: &str| {
            record(Event::AgentNodeToolCall {
                id: AgentId::new(),
                task_id: task,
                tool: tool.into(),
                args: serde_json::json!({ "path": path, "content": "x" }).to_string(),
                result: String::new(),
                duration_ms: None,
            })
        };
        let written = TaskId::new();
        let records = vec![
            wrote(written, "write_file", "src/lib.rs"),
            wrote(written, "write_file", "src/lib.rs"),
            wrote(written, "read_file", "src/lib.rs"),
            record(Event::TaskCompleted(written, Ok(()))),
            proposed(mine, "src/lib.rs"),
            proposed(other, "src/other.rs"),
            record(Event::TaskFailed(
                other,
                koteli_shared::error::SystemError::Internal("x".into()),
            )),
            record(Event::TaskCompleted(mine, Ok(()))),
            record(Event::SecurityDecision(
                SecurityDecision::new(
                    DecisionOutcome::Denied,
                    DecisionPoint::Capability,
                    DecidedBy::Policy,
                    "src/lib.rs",
                    DecisionAction::Write,
                )
                .with_reason("outside the agent's capability grants"),
            )),
        ];

        let block = recent_events(&records, &["src/lib.rs".into()]).unwrap();

        let lines: Vec<&str> = block.lines().skip(1).collect();
        assert_eq!(lines.len(), 5, "{block}");
        assert!(
            lines[0].contains("refused write src/lib.rs: outside the agent's capability grants"),
            "{block}"
        );
        assert!(lines[1].ends_with(&format!("{mine} completed")), "{block}");
        assert!(
            lines[2].contains(&format!("{mine} proposed a change to src/lib.rs")),
            "{block}"
        );
        assert!(
            lines[3].ends_with(&format!("{written} completed")),
            "{block}"
        );
        assert!(
            lines[4].ends_with(&format!("{written} wrote src/lib.rs")),
            "{block}"
        );
        assert!(
            !block.contains(&other.to_string()),
            "another file's task is left out"
        );
        assert_eq!(recent_events(&records, &["src/none.rs".into()]), None);
    }

    #[test]
    fn the_block_is_bounded() {
        let task = TaskId::new();
        let records: Vec<EventRecord> = (0..50).map(|_| proposed(task, "src/lib.rs")).collect();
        let block = recent_events(&records, &["src/lib.rs".into()]).unwrap();
        assert_eq!(block.lines().count(), 1 + RECENT_EVENT_LINES);
        assert!(block.len() <= PREAMBLE.len() + 1 + RECENT_EVENT_BYTES + RECENT_EVENT_LINES);
    }
}
