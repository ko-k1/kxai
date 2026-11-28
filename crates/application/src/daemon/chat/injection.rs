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

/// What a message that is only a control phrase asks of a running task
/// (I-074 decision 1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Control {
    Pause,
    Resume,
    /// Take this instruction instead, without pausing.
    Redirect(String),
}

const PAUSE: &[&str] = &[
    "stop",
    "wait",
    "pause",
    "hold on",
    "待って",
    "止めて",
    "ストップ",
];
const RESUME: &[&str] = &["go on", "continue", "resume", "続けて"];
const REDIRECT: &[&str] = &["instead,", "instead:", "代わりに"];

/// The control `message` asks for, or `None` when it is not only a control
/// phrase.
///
/// WHY the whole message: "stop using unwrap in src/a.rs" asks for a change,
/// and pausing the task instead would lose it.
pub(crate) fn control_of(message: &str) -> Option<Control> {
    let text = message.trim();
    let lower = text.to_lowercase();
    for prefix in REDIRECT {
        if lower.starts_with(prefix) {
            // WHY by characters: lowercasing can change a character's bytes,
            // so the original text is cut where the prefix's characters end.
            let rest: String = text.chars().skip(prefix.chars().count()).collect();
            let rest = rest.trim();
            return (!rest.is_empty()).then(|| Control::Redirect(rest.to_owned()));
        }
    }
    let bare = lower.trim_end_matches(['.', '!', '。', '！']).trim();
    if PAUSE.contains(&bare) {
        Some(Control::Pause)
    } else if RESUME.contains(&bare) {
        Some(Control::Resume)
    } else {
        None
    }
}

/// The task a control message steers.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Steered<'a> {
    One(&'a RunningTask),
    /// Several run and the message names none of them.
    Ambiguous(Vec<TaskId>),
    None,
}

/// The task a control message steers: the one injection would join, or,
/// with several running and none named, which ones to choose from.
pub(crate) fn pick_steered<'a>(running: &'a [RunningTask], named: &[String]) -> Steered<'a> {
    match pick(running, named, false) {
        Some(task) => Steered::One(task),
        None if running.len() > 1 => {
            Steered::Ambiguous(running.iter().map(|task| task.task_id).collect())
        }
        None => Steered::None,
    }
}

/// The notice the conversation keeps for a control message.
pub(crate) fn control_notice(task: TaskId, control: &Control) -> String {
    match control {
        Control::Pause => format!("Paused {task} — send \"go on\" to continue"),
        Control::Resume => format!("Resumed {task}"),
        Control::Redirect(text) => format!("Redirected {task}: \"{text}\""),
    }
}

/// The notice for a control message that named none of several tasks.
pub(crate) fn which_task_notice(tasks: &[TaskId]) -> String {
    let ids: Vec<String> = tasks.iter().map(ToString::to_string).collect();
    format!("Which task? {}: name its file", ids.join(", "))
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

    #[test]
    fn only_a_whole_control_phrase_pauses_resumes_or_redirects() {
        let cases = [
            ("stop", Some(Control::Pause)),
            ("  Wait. ", Some(Control::Pause)),
            ("hold on!", Some(Control::Pause)),
            ("待って", Some(Control::Pause)),
            ("止めて。", Some(Control::Pause)),
            ("ストップ", Some(Control::Pause)),
            ("Go on", Some(Control::Resume)),
            ("continue", Some(Control::Resume)),
            ("続けて！", Some(Control::Resume)),
            (
                "Instead, use seconds",
                Some(Control::Redirect("use seconds".into())),
            ),
            (
                "instead: Keep The Name",
                Some(Control::Redirect("Keep The Name".into())),
            ),
            (
                "代わりに秒を使って",
                Some(Control::Redirect("秒を使って".into())),
            ),
            ("instead,", None),
            ("İnstead, x", None),
            ("stop using unwrap in src/a.rs", None),
            ("wait for the build", None),
            ("please continue with the tests", None),
        ];
        for (message, expected) in cases {
            assert_eq!(control_of(message), expected, "{message:?}");
        }
    }

    #[test]
    fn a_control_message_naming_none_of_several_tasks_asks_which() {
        let one = task(&["src/a.rs"], 2);
        let two = task(&["src/b.rs"], 1);
        let both = [one.clone(), two.clone()];
        assert_eq!(
            pick_steered(&both, &["src/a.rs".into()]),
            Steered::One(&both[0])
        );
        assert_eq!(
            pick_steered(&both, &[]),
            Steered::Ambiguous(vec![one.task_id, two.task_id])
        );
        assert_eq!(pick_steered(&both[..1], &[]), Steered::One(&both[0]));
        assert_eq!(pick_steered(&[], &[]), Steered::None);
        assert!(which_task_notice(&[one.task_id]).starts_with("Which task? task-"));
    }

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
