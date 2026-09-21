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
}
