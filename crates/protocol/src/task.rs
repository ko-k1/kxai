//! Task request and result DTOs.

use serde::{Deserialize, Serialize};

/// Parameters for task submission over the daemon protocol.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubmitTaskParams {
    #[serde(default = "default_task_description")]
    pub description: String,
    pub targets: Vec<String>,
    #[serde(default = "default_task_kind")]
    pub kind: String,
    pub llm_provider: Option<String>,
    pub llm_model: Option<String>,
    pub llm_base_url: Option<String>,
    pub llm_temperature: Option<f64>,
    pub repo_path: Option<String>,
    pub workers: Option<usize>,
    pub retry_limit: Option<u8>,
}

fn default_task_description() -> String {
    "untitled".into()
}

fn default_task_kind() -> String {
    "implement".into()
}

impl SubmitTaskParams {
    pub fn new<D, T, K, I>(description: D, targets: I, kind: K) -> Self
    where
        D: Into<String>,
        T: Into<String>,
        K: Into<String>,
        I: IntoIterator<Item = T>,
    {
        Self {
            description: description.into(),
            targets: targets.into_iter().map(Into::into).collect(),
            kind: kind.into(),
            llm_provider: None,
            llm_model: None,
            llm_base_url: None,
            llm_temperature: None,
            repo_path: None,
            workers: None,
            retry_limit: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_missing_description_and_kind_keep_their_defaults() {
        let params: SubmitTaskParams =
            serde_json::from_value(serde_json::json!({ "targets": ["README.md"] })).unwrap();

        assert_eq!(params.description, "untitled");
        assert_eq!(params.kind, "implement");
    }

    #[test]
    fn a_task_summary_without_session_or_parent_keeps_its_old_shape() {
        let old = serde_json::json!({
            "id": "task-1", "description": "work", "kind": "implement",
            "state": "Running", "created_at": "2026-10-22T00:00:00Z",
        });
        let summary: TaskSummary = serde_json::from_value(old.clone()).unwrap();
        assert_eq!(summary.session, None);
        assert_eq!(summary.parent_id, None);
        assert_eq!(serde_json::to_value(&summary).unwrap(), old);

        let owned = TaskSummary {
            session: Some("conversation-1".into()),
            parent_id: Some("task-0".into()),
            ..summary
        };
        let value = serde_json::to_value(&owned).unwrap();
        assert_eq!(value["session"], "conversation-1");
        assert_eq!(value["parent_id"], "task-0");
    }
}

/// Result returned after task creation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskCreatedResult {
    pub task_id: String,
}

/// Parameters for a task lookup, cancellation, or retry operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskIdParams {
    pub task_id: String,
}

/// Result returned after task cancellation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskCancelledResult {
    pub cancelled: String,
}

/// Result returned after task retry creates a fresh task identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskRetriedResult {
    pub retried: String,
    pub new_task_id: String,
}

/// Transport-safe immutable task summary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskSummary {
    pub id: String,
    pub description: String,
    pub kind: String,
    pub state: String,
    pub created_at: String,
    /// The chat session whose agent created the task (ADR-0012).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// The task this one was split from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
}

impl TaskSummary {
    /// Display category of [`Self::state`].
    pub fn state_category(&self) -> TaskStateCategory {
        TaskStateCategory::from_state(&self.state)
    }
}

/// Coarse display category of a task state string.
///
/// WHY: `TaskSummary::state` is the daemon's `TaskState` name (`"Running"`,
/// `"Passed"`, ...). Clients colour and count by category; matching the raw
/// string in each client drifted (lowercase literals that never matched), so
/// the mapping lives once, beside the DTO.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskStateCategory {
    /// Not started yet, or parked: pending, queued, retry, suspended.
    Waiting,
    /// An agent is working on it.
    Active,
    /// Finished and accepted: passed or merged.
    Succeeded,
    /// Finished without an accepted result.
    Failed,
    /// Stopped by a client or shutdown.
    Cancelled,
    /// A state this client does not know (a newer daemon).
    Unknown,
}

impl TaskStateCategory {
    /// Classify a state string case-insensitively, ignoring `_` separators,
    /// so legacy lowercase spellings (`in_progress`, `completed`) still map.
    pub fn from_state(state: &str) -> Self {
        let normalized: String = state
            .chars()
            .filter(|character| *character != '_')
            .map(|character| character.to_ascii_lowercase())
            .collect();
        match normalized.as_str() {
            "pending" | "queued" | "retry" | "suspended" => Self::Waiting,
            "running" | "inprogress" => Self::Active,
            "passed" | "merged" | "completed" | "success" => Self::Succeeded,
            "failed" | "retryexhausted" => Self::Failed,
            "cancelled" => Self::Cancelled,
            _ => Self::Unknown,
        }
    }
}

#[cfg(test)]
mod state_category_tests {
    use koteli_shared::task::TaskState;

    use super::TaskStateCategory;

    #[test]
    fn every_daemon_task_state_has_a_known_category() {
        // INVARIANT: the daemon formats `TaskState` with `{:?}`; each variant
        // must classify, or clients silently fall back to "unknown".
        let cases = [
            (TaskState::Pending, TaskStateCategory::Waiting),
            (TaskState::Queued, TaskStateCategory::Waiting),
            (TaskState::Running, TaskStateCategory::Active),
            (TaskState::Passed, TaskStateCategory::Succeeded),
            (TaskState::Failed, TaskStateCategory::Failed),
            (TaskState::Retry, TaskStateCategory::Waiting),
            (TaskState::RetryExhausted, TaskStateCategory::Failed),
            (TaskState::Suspended, TaskStateCategory::Waiting),
            (TaskState::Cancelled, TaskStateCategory::Cancelled),
            (TaskState::Merged, TaskStateCategory::Succeeded),
        ];
        for (state, expected) in cases {
            assert_eq!(
                TaskStateCategory::from_state(&format!("{state:?}")),
                expected,
                "{state:?}"
            );
        }
    }

    #[test]
    fn legacy_spellings_map_and_unknown_states_do_not_guess() {
        assert_eq!(
            TaskStateCategory::from_state("in_progress"),
            TaskStateCategory::Active
        );
        assert_eq!(
            TaskStateCategory::from_state("completed"),
            TaskStateCategory::Succeeded
        );
        assert_eq!(
            TaskStateCategory::from_state("Exploded"),
            TaskStateCategory::Unknown
        );
        assert_eq!(
            TaskStateCategory::from_state(""),
            TaskStateCategory::Unknown
        );
    }
}
