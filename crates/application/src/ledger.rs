//! The conversation's ledger (I-069): what a chat conversation delegated
//! and how it ended, derived each turn from the runtime's records, so it
//! survives compaction of the conversation itself.

use std::collections::HashMap;

use koteli_protocol::TaskSummary;

/// The most tasks the ledger lists.
pub const LEDGER_TASKS: usize = 20;

const PREAMBLE: &str = "Conversation ledger: the coding tasks this conversation delegated, newest first, \
    from koteli's task records and Semantic World (kept even when the conversation is compacted; a \
    description quotes the request):";

/// A definition a task's commit changed, at that world version, and its
/// current version when its block changed since.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub entity: String,
    pub version: u64,
    pub now: Option<u64>,
}

/// The ledger of the conversation `conversation` from `tasks` (every task
/// the runtime knows) and the `changes` of its merged tasks, by task id;
/// `None` when it delegated nothing.
pub fn ledger(
    tasks: &[TaskSummary],
    changes: &HashMap<String, Vec<Change>>,
    conversation: &str,
) -> Option<String> {
    let mut ours: Vec<&TaskSummary> = tasks
        .iter()
        .filter(|task| task.session.as_deref() == Some(conversation) && task.parent_id.is_none())
        .collect();
    if ours.is_empty() {
        return None;
    }
    // WHY by creation: RFC 3339 times sort as text, newest first.
    ours.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    ours.truncate(LEDGER_TASKS);
    let mut lines = Vec::new();
    let mut open = Vec::new();
    for task in &ours {
        let verification = task.verification.as_deref().unwrap_or("not verified");
        let description: String = task
            .description
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(80)
            .collect();
        let mut line = format!(
            "{} {} ({verification}): {description}",
            task.id,
            task.state.to_lowercase()
        );
        if let Some(changed) = changes.get(&task.id).filter(|changed| !changed.is_empty()) {
            let parts: Vec<String> = changed
                .iter()
                .map(|change| {
                    let since = change
                        .now
                        .map(|now| format!(", changed since at v{now}"))
                        .unwrap_or_default();
                    format!(
                        "{} at v{}{since}",
                        crate::world_facts::display(&change.entity),
                        change.version
                    )
                })
                .collect();
            line.push_str(&format!(" — {}", parts.join("; ")));
        }
        lines.push(line);
        let finished_well =
            task.state == "Merged" && task.verification.as_deref() == Some("VERIFIED");
        if !finished_well {
            let why = match task.state.as_str() {
                "Failed" | "Cancelled" => task.state.to_lowercase(),
                "Merged" => format!("merged {verification}"),
                other => other.to_lowercase(),
            };
            open.push(format!("Open: {} is {why}", task.id));
        }
    }
    lines.extend(open);
    Some(format!("{PREAMBLE}\n{}", lines.join("\n")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(
        id: &str,
        state: &str,
        verification: Option<&str>,
        created: &str,
        session: &str,
        parent: Option<&str>,
    ) -> TaskSummary {
        let mut task: TaskSummary = serde_json::from_value(serde_json::json!({
            "id": id, "description": format!("do {id}"), "kind": "implement", "state": state,
            "created_at": created
        }))
        .unwrap();
        task.verification = verification.map(str::to_owned);
        task.session = Some(session.to_owned());
        task.parent_id = parent.map(str::to_owned);
        task
    }

    #[test]
    fn the_ledger_lists_the_conversation_s_tasks_newest_first_with_changes_and_what_is_open() {
        let tasks = vec![
            summary(
                "t1",
                "Merged",
                Some("VERIFIED"),
                "2026-11-28T09:00:00Z",
                "c1",
                None,
            ),
            summary("t2", "Failed", None, "2026-11-28T10:00:00Z", "c1", None),
            summary(
                "t2-step",
                "Failed",
                None,
                "2026-11-28T10:00:01Z",
                "c1",
                Some("t2"),
            ),
            summary(
                "t3",
                "Merged",
                Some("PARTIAL"),
                "2026-11-28T11:00:00Z",
                "c1",
                None,
            ),
            summary(
                "other",
                "Merged",
                Some("VERIFIED"),
                "2026-11-28T12:00:00Z",
                "c2",
                None,
            ),
        ];
        let mut changes = HashMap::new();
        changes.insert(
            "t1".to_owned(),
            vec![Change {
                entity: "rust:src/lib.rs::add#function".into(),
                version: 12,
                now: Some(15),
            }],
        );

        let text = ledger(&tasks, &changes, "c1").unwrap();

        let lines: Vec<&str> = text.lines().skip(1).collect();
        assert_eq!(
            lines,
            [
                "t3 merged (PARTIAL): do t3",
                "t2 failed (not verified): do t2",
                "t1 merged (VERIFIED): do t1 — function src/lib.rs::add at v12, changed since at v15",
                "Open: t3 is merged PARTIAL",
                "Open: t2 is failed",
            ]
        );
        assert_eq!(ledger(&tasks, &changes, "c3"), None);
    }

    #[test]
    fn at_most_twenty_tasks() {
        let tasks: Vec<TaskSummary> = (0..25)
            .map(|index| {
                summary(
                    &format!("t{index:02}"),
                    "Merged",
                    Some("VERIFIED"),
                    &format!("2026-11-28T10:{index:02}:00Z"),
                    "c1",
                    None,
                )
            })
            .collect();
        let text = ledger(&tasks, &HashMap::new(), "c1").unwrap();
        assert_eq!(text.lines().count(), 1 + LEDGER_TASKS);
        assert!(
            text.lines().nth(1).unwrap().starts_with("t24 "),
            "newest first"
        );
    }
}
