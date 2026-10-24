use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::id::TaskId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolPermissions {
    pub write: bool,
    pub read: bool,
    #[serde(default, alias = "execute", alias = "shell")]
    pub bash: bool,
    /// Outbound network access: `web_search` and `web_fetch`.
    #[serde(default = "default_web", alias = "network")]
    pub web: bool,
}

fn default_web() -> bool {
    true
}

impl Default for ToolPermissions {
    fn default() -> Self {
        Self {
            write: true,
            read: true,
            bash: false,
            web: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TaskState {
    Pending,
    Queued,
    Running,
    Passed,
    Failed,
    Retry,
    RetryExhausted,
    Suspended,
    Cancelled,
    Merged,
}

impl TaskState {
    pub const ALL: [Self; 10] = [
        Self::Pending,
        Self::Queued,
        Self::Running,
        Self::Passed,
        Self::Failed,
        Self::Retry,
        Self::RetryExhausted,
        Self::Suspended,
        Self::Cancelled,
        Self::Merged,
    ];

    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            TaskState::Failed
                | TaskState::RetryExhausted
                | TaskState::Cancelled
                | TaskState::Merged
        )
    }

    pub fn can_transition_to(&self, next: TaskState) -> bool {
        matches!(
            (self, next),
            (TaskState::Pending, TaskState::Queued)
                | (TaskState::Queued, TaskState::Running)
                | (TaskState::Running, TaskState::Passed)
                | (TaskState::Running, TaskState::Failed)
                | (TaskState::Running, TaskState::Retry)
                | (TaskState::Running, TaskState::Suspended)
                | (TaskState::Suspended, TaskState::Running)
                | (TaskState::Retry, TaskState::Queued)
                | (TaskState::Retry, TaskState::Running)
                | (TaskState::Passed, TaskState::Merged)
                | (TaskState::Retry, TaskState::RetryExhausted)
                | (TaskState::Pending, TaskState::Cancelled)
                | (TaskState::Queued, TaskState::Cancelled)
                | (TaskState::Running, TaskState::Cancelled)
                | (TaskState::Passed, TaskState::Cancelled)
                | (TaskState::Retry, TaskState::Cancelled)
                | (TaskState::Suspended, TaskState::Cancelled)
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskBudget {
    pub max_tokens: u64,
    pub max_duration_secs: u64,
    pub max_retries: u8,
}

impl Default for TaskBudget {
    fn default() -> Self {
        Self {
            max_tokens: 4000,
            max_duration_secs: 120,
            max_retries: 3,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextRef {
    pub kind: ContextKind,
    pub id: String,
    pub scope: Scope,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ContextKind {
    File,
    Symbol,
    Module,
    Schema,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Scope {
    ReadOnly,
    ReadWrite,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Task {
    pub id: TaskId,
    pub description: String,
    pub kind: String,
    pub state: TaskState,
    pub priority: u8,
    pub dependencies: Vec<TaskId>,
    pub owner: Option<crate::id::AgentId>,
    pub context_refs: Vec<ContextRef>,
    pub budget: TaskBudget,
    pub created_at: DateTime<Utc>,
    pub deadline: Option<DateTime<Utc>>,
    pub agent_profile: Option<String>,
    #[serde(default)]
    pub tool_permissions: ToolPermissions,
    #[serde(default, skip_serializing)]
    pub retry_feedback: Vec<String>,
    /// The chat session (conversation id) whose agent created the task;
    /// a coordinator's children and a retry inherit it (ADR-0012).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// The task whose agent split this one off; set by the runtime when a
    /// child task is submitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<TaskId>,
}

impl Task {
    pub fn target_paths(&self) -> Vec<std::path::PathBuf> {
        self.context_refs
            .iter()
            .filter(|ctx| matches!(ctx.kind, ContextKind::File))
            .map(|ctx| std::path::PathBuf::from(&ctx.id))
            .collect()
    }

    pub fn writable_paths(&self) -> Vec<std::path::PathBuf> {
        self.context_refs
            .iter()
            .filter(|ctx| matches!(ctx.kind, ContextKind::File) && ctx.scope == Scope::ReadWrite)
            .map(|ctx| std::path::PathBuf::from(&ctx.id))
            .collect()
    }

    pub fn can_write_path(&self, path: &std::path::Path) -> bool {
        self.context_refs.iter().any(|ctx| {
            matches!(ctx.kind, ContextKind::File)
                && ctx.scope == Scope::ReadWrite
                && target_includes_path(&ctx.id, path)
        })
    }
}

pub fn target_includes_path(target: &str, path: &std::path::Path) -> bool {
    target == "."
        || if target.ends_with(['/', '\\']) {
            path.starts_with(std::path::Path::new(target))
        } else {
            path == std::path::Path::new(target)
        }
}

#[cfg(test)]
mod tests {
    use super::{ToolPermissions, target_includes_path};
    use std::path::Path;

    #[test]
    fn directory_and_repository_targets_include_descendants() {
        assert!(target_includes_path("src/", Path::new("src/lib.rs")));
        assert!(!target_includes_path("src/", Path::new("tests/lib.rs")));
        assert!(!target_includes_path("src/", Path::new("src-other/lib.rs")));
        assert!(target_includes_path(".", Path::new("any/path.rs")));
        assert!(!target_includes_path(
            "src/lib.rs",
            Path::new("src/other.rs")
        ));
    }

    #[test]
    fn legacy_tool_permissions_default_bash_to_false() {
        let permissions: ToolPermissions =
            serde_json::from_str(r#"{"read":true,"write":true}"#).unwrap();

        assert!(permissions.read);
        assert!(permissions.write);
        assert!(!permissions.bash);
    }
}
