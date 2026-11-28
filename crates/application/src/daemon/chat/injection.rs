//! Task injection (I-063 S2): a message sent while a conversation's turn
//! runs joins a running task that turn delegated, as a steering ask,
//! instead of being refused.

use koteli_shared::id::{AgentId, TaskId};

/// A task a running turn delegated, as the runtime sees it now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RunningTask {
    pub task_id: TaskId,
    /// Its targets, `/`-separated project paths.
    pub targets: Vec<String>,
    /// Its worker, when one runs now.
    pub agent: Option<AgentId>,
    /// When it was created, for "the newest".
    pub created_at: chrono::DateTime<chrono::Utc>,
}

/// Which running task a message joins: none for a question; the newest
/// whose targets the message names; else, with exactly one running, that
/// one (I-063 decisions 1 and 4).
pub(crate) fn pick<'a>(
    running: &'a [RunningTask],
    named: &[String],
    question: bool,
) -> Option<&'a RunningTask> {
    if question {
        return None;
    }
    let named_task = running
        .iter()
        .filter(|task| task.targets.iter().any(|target| named.contains(target)))
        .max_by_key(|task| task.created_at);
    match named_task {
        Some(task) => Some(task),
        None if running.len() == 1 => running.first(),
        None => None,
    }
}

/// The notice the conversation keeps for a message that joined `task`.
pub(crate) fn notice_text(task: TaskId, text: &str) -> String {
    format!(
        "Sent to {task}: \"{}\" (its worker reads it before its next step)",
        text.trim()
    )
}

#[cfg(test)]
mod tests {
    use chrono::{Duration, Utc};

    use super::*;

    fn task(targets: &[&str], minutes_ago: i64) -> RunningTask {
        RunningTask {
            task_id: TaskId::new(),
            targets: targets.iter().map(|target| (*target).to_owned()).collect(),
            agent: Some(AgentId::new()),
            created_at: Utc::now() - Duration::minutes(minutes_ago),
        }
    }

    #[test]
    fn a_message_joins_the_newest_task_it_names_or_the_only_one() {
        let older = task(&["src/lib.rs"], 10);
        let newer = task(&["src/lib.rs", "src/b.rs"], 1);
        let other = task(&["src/c.rs"], 5);
        let running = vec![older.clone(), newer.clone(), other.clone()];

        assert_eq!(pick(&running, &["src/lib.rs".into()], false), Some(&newer));
        assert_eq!(pick(&running, &["src/c.rs".into()], false), Some(&other));
        assert_eq!(
            pick(&running, &[], false),
            None,
            "several running, none named"
        );
        assert_eq!(
            pick(&running, &["src/lib.rs".into()], true),
            None,
            "a question is never injected"
        );
        let sole = vec![older.clone()];
        assert_eq!(
            pick(&sole, &[], false),
            Some(&older),
            "the only running task"
        );
        assert_eq!(pick(&sole, &[], true), None);
        assert_eq!(pick(&[], &["src/lib.rs".into()], false), None);
    }

    #[test]
    fn the_notice_quotes_the_message_and_names_the_task() {
        let id = TaskId::new();
        assert_eq!(
            notice_text(id, " also handle the empty case \n"),
            format!(
                "Sent to {id}: \"also handle the empty case\" (its worker reads it before its next step)"
            )
        );
    }
}
