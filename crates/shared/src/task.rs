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
                | (TaskState::Suspended, TaskState::Queued)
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

/// What a task must achieve beyond its description: the task descriptor of
/// adaptive orchestration (ADR-0013, slice AO1).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskBrief {
    /// Checkable statements that must hold when the task is done.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub acceptance_criteria: Vec<String>,
    /// Limits the work must respect, such as an API that must not change.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub constraints: Vec<String>,
    /// What failing at this task would put at stake, judged by rules from
    /// its targets when the task is built.
    #[serde(default)]
    pub risk: RiskAssessment,
}

/// How much a task's failure would matter, ordered from least to most.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskLevel {
    #[default]
    Low,
    Elevated,
    High,
}

impl RiskLevel {
    /// The lowercase name used in reports and logs.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Elevated => "elevated",
            Self::High => "high",
        }
    }
}

/// One reason a task's risk was raised, naming the target that raised it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "factor", content = "target", rename_all = "snake_case")]
pub enum RiskFactor {
    /// Authentication, authorization, secrets, or key material.
    SecuritySensitive(String),
    /// Persisted data shapes: migrations, schemas, SQL.
    PersistedFormat(String),
    /// Build, dependency, or release configuration.
    BuildOrRelease(String),
    /// A directory or the whole workspace rather than named files.
    BroadScope(String),
}

impl RiskFactor {
    /// The risk this factor alone puts a task at.
    pub fn level(&self) -> RiskLevel {
        match self {
            Self::SecuritySensitive(_) | Self::PersistedFormat(_) => RiskLevel::High,
            Self::BuildOrRelease(_) | Self::BroadScope(_) => RiskLevel::Elevated,
        }
    }

    /// The target that raised this factor.
    pub fn target(&self) -> &str {
        match self {
            Self::SecuritySensitive(target)
            | Self::PersistedFormat(target)
            | Self::BuildOrRelease(target)
            | Self::BroadScope(target) => target,
        }
    }

    /// A short label for reports.
    pub fn label(&self) -> &'static str {
        match self {
            Self::SecuritySensitive(_) => "security-sensitive",
            Self::PersistedFormat(_) => "persisted format",
            Self::BuildOrRelease(_) => "build or release",
            Self::BroadScope(_) => "broad scope",
        }
    }
}

/// A task's risk level and the factors that set it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RiskAssessment {
    pub level: RiskLevel,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub factors: Vec<RiskFactor>,
}

impl RiskAssessment {
    /// The assessment the given factors produce: the highest level any of
    /// them raises, or `Low` with none.
    pub fn from_factors(factors: Vec<RiskFactor>) -> Self {
        let level = factors
            .iter()
            .map(RiskFactor::level)
            .max()
            .unwrap_or_default();
        Self { level, factors }
    }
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
    /// The interrupted task this one resumes, when the daemon resumed it on
    /// its own at start (ADR-0017). WHY kept: a task that carries it is not
    /// resumed again, so work that stops every daemon never loops.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resumes: Option<TaskId>,
    /// Acceptance criteria, constraints, and risk; empty and `Low` for a
    /// task built without them.
    #[serde(default)]
    pub brief: TaskBrief,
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

/// Two writable targets can name the same file: they are equal, one is a
/// directory target (`dir/`) containing the other, or either is `.`.
pub fn targets_overlap(left: &str, right: &str) -> bool {
    fn normalized(target: &str) -> std::path::PathBuf {
        std::path::Path::new(target)
            .components()
            .filter(|component| !matches!(component, std::path::Component::CurDir))
            .collect()
    }
    let is_directory = |target: &str| target == "." || target.ends_with(['/', '\\']);
    let (left_path, right_path) = (normalized(left), normalized(right));
    left_path == right_path
        || (is_directory(left) && right_path.starts_with(&left_path))
        || (is_directory(right) && left_path.starts_with(&right_path))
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
    use super::{ToolPermissions, target_includes_path, targets_overlap};
    use std::path::Path;

    #[test]
    fn targets_overlap_when_they_can_name_the_same_file() {
        let cases = [
            ("src/lib.rs", "src/lib.rs", true),
            ("./src/lib.rs", "src/lib.rs", true),
            ("src/", "src/auth/session.rs", true),
            ("src/auth/session.rs", "src/", true),
            ("src/", "src/auth/", true),
            (".", "docs/notes.md", true),
            ("src/lib.rs", "src/main.rs", false),
            ("src/auth/", "src/authz.rs", false),
            ("src/lib.rs", "src/lib.rs/", true),
            ("docs/", "src/", false),
            // A file target names one file, never what lies under it.
            ("src/lib", "src/lib/mod.rs", false),
        ];
        for (left, right, expected) in cases {
            assert_eq!(targets_overlap(left, right), expected, "{left} vs {right}");
        }
    }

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

    #[test]
    fn a_task_without_a_brief_reads_as_empty_and_low_risk() {
        let task: super::Task = serde_json::from_str(
            r#"{"id":"00000000-0000-0000-0000-000000000001","description":"d","kind":"fix",
                "state":"Pending","priority":1,"dependencies":[],"owner":null,
                "context_refs":[],"budget":{"max_tokens":1,"max_duration_secs":1,"max_retries":0},
                "created_at":"2026-10-28T00:00:00Z","deadline":null,"agent_profile":null}"#,
        )
        .unwrap();

        assert_eq!(task.brief, super::TaskBrief::default());
        assert_eq!(task.brief.risk.level, super::RiskLevel::Low);
    }

    #[test]
    fn a_brief_round_trips_with_tagged_factors() {
        let brief = super::TaskBrief {
            acceptance_criteria: vec!["tests pass".into()],
            constraints: Vec::new(),
            risk: super::RiskAssessment::from_factors(vec![
                super::RiskFactor::SecuritySensitive("src/auth.rs".into()),
                super::RiskFactor::BroadScope("src/".into()),
            ]),
        };

        let json = serde_json::to_value(&brief).unwrap();

        assert_eq!(
            json,
            serde_json::json!({
                "acceptance_criteria": ["tests pass"],
                "risk": {
                    "level": "high",
                    "factors": [
                        { "factor": "security_sensitive", "target": "src/auth.rs" },
                        { "factor": "broad_scope", "target": "src/" }
                    ]
                }
            })
        );
        assert_eq!(
            serde_json::from_value::<super::TaskBrief>(json).unwrap(),
            brief
        );
    }
}
