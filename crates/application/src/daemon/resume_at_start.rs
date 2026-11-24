//! Resuming at start the tasks a stopped daemon left running, and telling
//! the conversation that delegated each how it ended (ADR-0017).

use std::sync::Arc;
use std::time::Duration;

use koteli_protocol::TaskSummary;
use koteli_shared::id::TaskId;
use tokio::task::JoinHandle;
use tracing::{info, warn};

use super::DaemonApplication;
use super::tasks::StartResume;

/// How often a resumed task is read until it ends.
const POLL: Duration = Duration::from_secs(2);

/// The longest description a notice quotes.
const DESCRIPTION_CHARS: usize = 80;

/// One task resumed at start, followed until it ends.
#[derive(Debug, Clone)]
struct Followed {
    retry: TaskId,
    session: String,
}

impl DaemonApplication {
    /// Resume `candidates` (the tasks of the agent snapshots a stopped daemon
    /// left) and follow each resumed task that a conversation delegated, so
    /// that conversation gets a notice when it ends.
    ///
    /// Returns the follower, owned by the caller, or `None` when nothing
    /// resumed for a conversation.
    pub(crate) async fn resume_at_start(
        self: &Arc<Self>,
        candidates: &[TaskId],
    ) -> Option<JoinHandle<()>> {
        if candidates.is_empty() {
            return None;
        }
        let mut followed = Vec::new();
        for outcome in self.tasks().resume_at_start(candidates).await {
            match outcome {
                StartResume::Resumed {
                    original,
                    retry,
                    session,
                    note,
                } => {
                    info!(task = %original, %retry, %note, "resumed a task the previous daemon left running");
                    if let Some(session) = session {
                        followed.push(Followed { retry, session });
                    }
                }
                StartResume::Skipped { original, reason } => {
                    warn!(task = %original, %reason, "a task the previous daemon left running stays interrupted");
                }
            }
        }
        if followed.is_empty() {
            return None;
        }
        let application = self.clone();
        Some(tokio::spawn(async move {
            follow(&application, followed, POLL).await;
        }))
    }
}

/// Read each followed task until it ends, then post its notice.
///
/// WHY polling the runtime and not the event stream: the outcome comes from
/// the runtime's own record, which a lagged stream cannot lose.
async fn follow(application: &DaemonApplication, mut followed: Vec<Followed>, poll: Duration) {
    let mut ticker = tokio::time::interval(poll);
    while !followed.is_empty() {
        ticker.tick().await;
        let mut open = Vec::with_capacity(followed.len());
        for task in followed {
            match application.tasks().task_contract(task.retry).await {
                Ok(contract) if contract.state.is_terminal() => {
                    let text = match application.tasks().get_task(task.retry).await {
                        Ok(summary) => notice_text(&summary),
                        Err(error) => format!(
                            "Task {} resumed after the daemon restarted and ended; its result could not be read: {error}",
                            task.retry
                        ),
                    };
                    application
                        .chat()
                        .post_task_notice(&task.session, text)
                        .await;
                }
                Ok(_) => open.push(task),
                Err(error) => {
                    warn!(task = %task.retry, %error, "a resumed task can no longer be read; its conversation gets no notice");
                }
            }
        }
        followed = open;
    }
}

/// What the conversation is told about a resumed task that ended.
fn notice_text(summary: &TaskSummary) -> String {
    let description = summary.description.lines().next().unwrap_or_default();
    let description: String = if description.chars().count() > DESCRIPTION_CHARS {
        let cut: String = description.chars().take(DESCRIPTION_CHARS).collect();
        format!("{cut}…")
    } else {
        description.to_owned()
    };
    let failed: Vec<&str> = summary
        .checks
        .iter()
        .filter(|check| check.status == "failed")
        .map(|check| check.name.as_str())
        .collect();
    let detail = if failed.is_empty() {
        String::new()
    } else {
        format!(" (failed checks: {})", failed.join(", "))
    };
    format!(
        "Task {id} (\"{description}\") resumed after the daemon restarted and ended {state}{detail}. \
         `koteli-cli task status {id}` shows it.",
        id = summary.id,
        state = summary.state.to_lowercase(),
    )
}

#[cfg(test)]
mod tests {
    use koteli_protocol::TaskCheck;

    use super::*;

    fn summary(state: &str, description: &str, checks: Vec<TaskCheck>) -> TaskSummary {
        let mut summary: TaskSummary = serde_json::from_value(serde_json::json!({
            "id": "t-1",
            "description": description,
            "kind": "implement",
            "state": state,
            "created_at": "2026-11-24T00:00:00Z",
        }))
        .unwrap();
        summary.checks = checks;
        summary
    }

    #[test]
    fn a_notice_names_the_task_its_outcome_and_failed_checks() {
        let merged = notice_text(&summary("Merged", "Fix the parser\nmore", Vec::new()));
        assert_eq!(
            merged,
            "Task t-1 (\"Fix the parser\") resumed after the daemon restarted and ended merged. \
             `koteli-cli task status t-1` shows it."
        );

        let failed = notice_text(&summary(
            "failed",
            &"x".repeat(100),
            vec![
                TaskCheck {
                    name: "Tests".into(),
                    status: "failed".into(),
                    message: None,
                },
                TaskCheck {
                    name: "Build".into(),
                    status: "passed".into(),
                    message: None,
                },
            ],
        ));
        assert!(
            failed.contains(&format!("(\"{}…\")", "x".repeat(80))),
            "{failed}"
        );
        assert!(
            failed.contains("ended failed (failed checks: Tests)."),
            "{failed}"
        );
    }
}
