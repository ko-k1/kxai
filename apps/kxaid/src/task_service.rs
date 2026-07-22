use std::collections::HashMap;
use std::path::{Component, Path};
use std::sync::Arc;

use kxai_core::runtime::RuntimeCommand;
use kxai_shared::id::TaskId;
use kxai_shared::protocol::{DaemonStatusResult, TaskSummary};
use kxai_shared::task::{
    ContextKind, ContextRef, Scope, Task, TaskBudget, TaskState, ToolPermissions,
};
use tokio::sync::{RwLock, mpsc};
use tracing::info;

use crate::state::DaemonState;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DaemonServiceError {
    InvalidInput(String),
    NotFound(String),
    Internal(String),
}

impl DaemonServiceError {
    pub fn message(&self) -> &str {
        match self {
            Self::InvalidInput(message) | Self::NotFound(message) | Self::Internal(message) => {
                message
            }
        }
    }
}

impl std::fmt::Display for DaemonServiceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for DaemonServiceError {}

pub struct TaskService<'a> {
    cmd_tx: &'a mpsc::Sender<RuntimeCommand>,
    tasks: &'a Arc<RwLock<HashMap<TaskId, Task>>>,
}

impl<'a> TaskService<'a> {
    pub fn new(
        cmd_tx: &'a mpsc::Sender<RuntimeCommand>,
        tasks: &'a Arc<RwLock<HashMap<TaskId, Task>>>,
    ) -> Self {
        Self { cmd_tx, tasks }
    }

    pub async fn submit_task(
        &self,
        params: &serde_json::Value,
    ) -> Result<TaskId, DaemonServiceError> {
        let task = build_task_from_params(params)?;
        let task_id = task.id;
        info!("daemon submitting task: {task_id}");

        self.cmd_tx
            .send(RuntimeCommand::SubmitTask(Box::new(task)))
            .await
            .map_err(|e| DaemonServiceError::Internal(format!("failed to submit task: {e}")))?;

        Ok(task_id)
    }

    pub async fn list_tasks(&self) -> Vec<TaskSummary> {
        let tasks = self.tasks.read().await;
        let mut summaries: Vec<_> = tasks.values().map(task_summary).collect();
        summaries.sort_by(|left, right| {
            left.created_at
                .cmp(&right.created_at)
                .then_with(|| left.id.cmp(&right.id))
        });
        summaries
    }

    pub async fn get_task_summary(
        &self,
        task_id: TaskId,
    ) -> Result<TaskSummary, DaemonServiceError> {
        let tasks = self.tasks.read().await;
        tasks
            .get(&task_id)
            .map(task_summary)
            .ok_or_else(|| DaemonServiceError::NotFound(format!("task {task_id} not found")))
    }

    pub async fn cancel_task(&self, task_id: TaskId) -> Result<(), DaemonServiceError> {
        let state = self
            .tasks
            .read()
            .await
            .get(&task_id)
            .map(|task| task.state)
            .ok_or_else(|| DaemonServiceError::NotFound(format!("task {task_id} not found")))?;
        if state.is_terminal() {
            return Err(DaemonServiceError::InvalidInput(format!(
                "task {task_id} is already in terminal state {state:?}"
            )));
        }
        info!("daemon cancelling task: {task_id}");
        self.cmd_tx
            .send(RuntimeCommand::CancelTask(task_id))
            .await
            .map_err(|e| DaemonServiceError::Internal(format!("failed to cancel: {e}")))?;
        Ok(())
    }

    pub async fn retry_task(&self, task_id: TaskId) -> Result<TaskId, DaemonServiceError> {
        let orig = {
            let tasks = self.tasks.read().await;
            tasks.get(&task_id).cloned()
        }
        .ok_or_else(|| DaemonServiceError::NotFound(format!("task {task_id} not found")))?;
        let new_task = clone_for_retry(orig);
        let new_id = new_task.id;

        info!("daemon retrying task {task_id} as new task {new_id}");

        self.cmd_tx
            .send(RuntimeCommand::SubmitTask(Box::new(new_task)))
            .await
            .map_err(|e| DaemonServiceError::Internal(format!("failed to retry: {e}")))?;

        Ok(new_id)
    }
}

pub fn build_task_from_params(params: &serde_json::Value) -> Result<Task, DaemonServiceError> {
    let object = params.as_object().ok_or_else(|| {
        DaemonServiceError::InvalidInput("task parameters must be a JSON object".into())
    })?;
    let description = match object.get("description") {
        None => "untitled".into(),
        Some(value) => value
            .as_str()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| {
                DaemonServiceError::InvalidInput("description must be a non-empty string".into())
            })?,
    };
    if description.len() > 64 * 1024 {
        return Err(DaemonServiceError::InvalidInput(
            "description exceeds 65536 bytes".into(),
        ));
    }

    let kind = match object.get("kind") {
        None => "implement".into(),
        Some(value) => value
            .as_str()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_lowercase)
            .ok_or_else(|| {
                DaemonServiceError::InvalidInput("kind must be a non-empty string".into())
            })?,
    };
    if kind.len() > 64 {
        return Err(DaemonServiceError::InvalidInput(
            "kind exceeds 64 bytes".into(),
        ));
    }

    let target_values = object
        .get("targets")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| DaemonServiceError::InvalidInput("targets must be an array".into()))?;
    if target_values.len() > 1024 {
        return Err(DaemonServiceError::InvalidInput(
            "targets exceeds 1024 entries".into(),
        ));
    }
    let targets = target_values
        .iter()
        .enumerate()
        .map(|(index, value)| {
            let target = value
                .as_str()
                .map(str::trim)
                .filter(|target| !target.is_empty())
                .ok_or_else(|| {
                    DaemonServiceError::InvalidInput(format!(
                        "target at index {index} must be a non-empty string"
                    ))
                })?;
            if target.len() > 4096 {
                return Err(DaemonServiceError::InvalidInput(format!(
                    "target at index {index} exceeds 4096 bytes"
                )));
            }
            let path = Path::new(target);
            if path.is_absolute()
                || path.components().any(|component| {
                    matches!(component, Component::ParentDir | Component::Prefix(_))
                })
                || path.starts_with(Path::new(".kxai/store"))
            {
                return Err(DaemonServiceError::InvalidInput(format!(
                    "target at index {index} must stay within the repository"
                )));
            }
            Ok(target.to_owned())
        })
        .collect::<Result<Vec<_>, DaemonServiceError>>()?;

    if targets.is_empty() {
        return Err(DaemonServiceError::InvalidInput(
            "at least one target required".into(),
        ));
    }

    let mut budget = TaskBudget::default();
    if let Some(value) = object.get("retry_limit") {
        let retry_limit = value.as_u64().ok_or_else(|| {
            DaemonServiceError::InvalidInput("retry_limit must be an integer from 0 to 255".into())
        })?;
        budget.max_retries = u8::try_from(retry_limit).map_err(|_| {
            DaemonServiceError::InvalidInput("retry_limit must be an integer from 0 to 255".into())
        })?;
    }

    let agent_profile = match object.get("llm_provider") {
        None | Some(serde_json::Value::Null) => None,
        Some(value) => Some(
            value
                .as_str()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
                .ok_or_else(|| {
                    DaemonServiceError::InvalidInput(
                        "llm_provider must be a non-empty string".into(),
                    )
                })?,
        ),
    };

    Ok(Task {
        id: TaskId::new(),
        description,
        kind,
        state: TaskState::Pending,
        priority: 100,
        dependencies: vec![],
        owner: None,
        context_refs: targets
            .into_iter()
            .map(|t| ContextRef {
                kind: ContextKind::File,
                id: t,
                scope: Scope::ReadWrite,
            })
            .collect(),
        budget,
        created_at: chrono::Utc::now(),
        deadline: None,
        agent_profile,
        tool_permissions: ToolPermissions::default(),
        retry_feedback: Vec::new(),
    })
}

pub fn parse_task_id_param(params: &serde_json::Value) -> Result<TaskId, DaemonServiceError> {
    let task_id_str = match params["task_id"].as_str() {
        Some(s) if !s.is_empty() => s,
        _ => return Err(DaemonServiceError::InvalidInput("missing task_id".into())),
    };

    task_id_str
        .parse()
        .map_err(|_| DaemonServiceError::InvalidInput("invalid task_id".into()))
}

pub fn task_summary(task: &Task) -> TaskSummary {
    TaskSummary {
        id: task.id.to_string(),
        description: task.description.clone(),
        kind: task.kind.clone(),
        state: format!("{:?}", task.state),
        created_at: task.created_at.to_rfc3339(),
    }
}

pub fn task_status_summary(task: &Task) -> TaskSummary {
    task_summary(task)
}

pub fn clone_for_retry(orig: Task) -> Task {
    Task {
        id: TaskId::new(),
        description: orig.description,
        kind: orig.kind,
        state: TaskState::Pending,
        priority: orig.priority,
        dependencies: vec![],
        owner: None,
        context_refs: orig.context_refs,
        budget: orig.budget,
        created_at: chrono::Utc::now(),
        deadline: None,
        agent_profile: orig.agent_profile.clone(),
        tool_permissions: orig.tool_permissions,
        retry_feedback: Vec::new(),
    }
}

pub async fn daemon_status_snapshot(state: &DaemonState) -> DaemonStatusResult {
    let running = state.scheduler.read().await.running_count();
    let queued = state.scheduler.read().await.queued_count();
    let total_events = state.event_bus.event_count().await;
    let uptime = state.start_time.elapsed().as_secs();
    let subscriber_count = state.subs.subscriber_count().await;

    let default_status = state.provider_health.snapshot().await;
    let mut provider_statuses = state.behavior_factory.profile_statuses().await;
    provider_statuses.insert("default".into(), default_status.clone());

    DaemonStatusResult {
        running_tasks: running,
        queued_tasks: queued,
        total_events,
        uptime_secs: uptime,
        subscriber_count,
        project_root: Some(state.project_root.to_string_lossy().to_string()),
        llm_provider: Some(state.llm_provider.clone()),
        // Credentials are process-local secrets and must never cross status APIs.
        llm_api_key: None,
        llm_model: state.llm_model.clone(),
        llm_base_url: None,
        llm_temperature: None,
        provider_status: Some(default_status),
        provider_statuses,
        context_window: state.context_window,
        auto_compact: state.auto_compact,
        auto_compact_threshold: Some(state.auto_compact_threshold),
    }
}

pub async fn http_status_snapshot(state: &DaemonState) -> serde_json::Value {
    let status = daemon_status_snapshot(state).await;
    let tasks_count = state.tasks.read().await.len();
    serde_json::json!({
        "running_tasks": status.running_tasks,
        "queued_tasks": status.queued_tasks,
        "total_tasks": tasks_count,
        "total_events": status.total_events,
        "uptime_secs": status.uptime_secs,
        "subscriber_count": status.subscriber_count,
        "provider_status": status.provider_status,
        "provider_statuses": status.provider_statuses,
    })
}

pub fn response_error_message(error: DaemonServiceError) -> String {
    error.to_string()
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use kxai_agents::factory::AppBehaviorFactory;
    use kxai_core::event::EventBus;
    use kxai_core::runtime::RuntimeCommand;
    use kxai_core::scheduler::Scheduler;
    use kxai_infrastructure::llm::MockBackend;
    use kxai_infrastructure::repository::MockRepository;
    use kxai_shared::id::TaskId;
    use kxai_shared::protocol::ProviderReadinessState;
    use kxai_shared::task::{ContextKind, Scope, TaskBudget, TaskState, ToolPermissions};
    use tokio::sync::{RwLock, mpsc};

    use super::*;
    use crate::provider_health::{ProviderHealth, initial_status};
    use crate::state::DaemonState;
    use crate::subscriber::SubscriberRegistry;

    #[tokio::test]
    async fn submit_task_constructs_expected_task() {
        let (tx, mut rx) = mpsc::channel(4);
        let tasks = Arc::new(RwLock::new(HashMap::new()));
        let service = TaskService::new(&tx, &tasks);

        let task_id = service
            .submit_task(&serde_json::json!({
                "description": "Fix bug",
                "kind": "FIX",
                "targets": ["src/lib.rs", "README.md"],
                "llm_provider": "build",
                "retry_limit": 5
            }))
            .await
            .unwrap();

        let command = rx.recv().await.unwrap();
        let RuntimeCommand::SubmitTask(task) = command else {
            panic!("expected submit task command");
        };

        assert_eq!(task.id, task_id);
        assert_eq!(task.description, "Fix bug");
        assert_eq!(task.kind, "fix");
        assert_eq!(task.state, TaskState::Pending);
        assert_eq!(task.priority, 100);
        assert!(task.dependencies.is_empty());
        assert!(task.owner.is_none());
        assert_eq!(task.context_refs.len(), 2);
        assert!(matches!(task.context_refs[0].kind, ContextKind::File));
        assert_eq!(task.context_refs[0].id, "src/lib.rs");
        assert_eq!(task.context_refs[0].scope, Scope::ReadWrite);
        assert_eq!(task.context_refs[1].id, "README.md");
        assert_eq!(task.budget.max_tokens, TaskBudget::default().max_tokens);
        assert_eq!(
            task.budget.max_duration_secs,
            TaskBudget::default().max_duration_secs
        );
        assert_eq!(task.budget.max_retries, 5);
        assert_eq!(
            task.budget.complexity_limit,
            TaskBudget::default().complexity_limit
        );
        assert!(task.deadline.is_none());
        assert_eq!(task.agent_profile.as_deref(), Some("build"));
        assert_eq!(task.tool_permissions, ToolPermissions::default());
        assert!(task.retry_feedback.is_empty());
    }

    #[test]
    fn submit_task_requires_targets() {
        let err = build_task_from_params(&serde_json::json!({
            "description": "Fix bug",
            "targets": []
        }))
        .unwrap_err();

        assert_eq!(
            err,
            DaemonServiceError::InvalidInput("at least one target required".into())
        );
    }

    #[test]
    fn submit_task_rejects_malformed_and_escaping_targets() {
        for target in [serde_json::json!(12), serde_json::json!("../outside.rs")] {
            let err = build_task_from_params(&serde_json::json!({
                "description": "Fix bug",
                "targets": [target]
            }))
            .unwrap_err();

            assert!(matches!(err, DaemonServiceError::InvalidInput(_)));
        }
    }

    #[tokio::test]
    async fn retry_task_clones_expected_fields_with_fresh_identity() {
        let (tx, mut rx) = mpsc::channel(4);
        let tasks = Arc::new(RwLock::new(HashMap::new()));
        let service = TaskService::new(&tx, &tasks);

        let mut original = build_task_from_params(&serde_json::json!({
            "description": "Implement feature",
            "kind": "IMPLEMENT",
            "targets": ["src/main.rs"],
            "llm_provider": "planner"
        }))
        .unwrap();
        original.state = TaskState::Failed;
        original.priority = 42;
        original.dependencies = vec![TaskId::new()];
        original.budget.max_tokens = 999;
        original.tool_permissions = ToolPermissions {
            read: true,
            write: false,
        };
        let original_id = original.id;
        let original_created_at = original.created_at;
        tasks.write().await.insert(original_id, original.clone());

        tokio::time::sleep(Duration::from_millis(1)).await;
        let new_id = service.retry_task(original_id).await.unwrap();

        assert_ne!(new_id, original_id);
        let RuntimeCommand::SubmitTask(new_task) = rx.recv().await.unwrap() else {
            panic!("expected submit task command");
        };

        assert_eq!(new_task.id, new_id);
        assert_eq!(new_task.description, original.description);
        assert_eq!(new_task.kind, original.kind);
        assert_eq!(new_task.state, TaskState::Pending);
        assert_eq!(new_task.priority, original.priority);
        assert!(new_task.dependencies.is_empty());
        assert!(new_task.owner.is_none());
        assert_eq!(new_task.context_refs.len(), original.context_refs.len());
        assert_eq!(new_task.context_refs[0].id, original.context_refs[0].id);
        assert_eq!(new_task.budget.max_tokens, 999);
        assert!(new_task.created_at > original_created_at);
        assert!(new_task.deadline.is_none());
        assert_eq!(new_task.agent_profile, original.agent_profile);
        assert_eq!(new_task.tool_permissions, original.tool_permissions);
        assert!(new_task.retry_feedback.is_empty());
    }

    #[tokio::test]
    async fn task_summaries_and_status_snapshot_are_constructed() {
        let (tx, _rx) = mpsc::channel(4);
        let task = build_task_from_params(&serde_json::json!({
            "description": "Add tests",
            "kind": "TEST",
            "targets": ["tests/basic.rs"]
        }))
        .unwrap();
        let task_id = task.id;
        let tasks = Arc::new(RwLock::new(HashMap::from([(task_id, task.clone())])));
        let scheduler = Arc::new(RwLock::new(Scheduler::new(2)));
        scheduler.write().await.enqueue(task.clone());
        let event_bus = Arc::new(EventBus::new());
        let subs = Arc::new(SubscriberRegistry::new());
        let provider_health = Arc::new(ProviderHealth::new(initial_status(
            "mock".into(),
            Some("mock-backend".into()),
            None,
            ProviderReadinessState::Configured,
            None,
            None,
        )));
        let behavior_factory = Arc::new(AppBehaviorFactory::new(
            Arc::new(MockBackend),
            Arc::new(MockRepository::new()),
            "mock-backend".into(),
            "mock".into(),
            None,
        ));
        let state = DaemonState {
            cmd_tx: tx,
            running_agents: Arc::new(RwLock::new(HashMap::new())),
            tasks: tasks.clone(),
            scheduler,
            event_bus,
            subs,
            start_time: Instant::now(),
            project_root: PathBuf::from("/tmp/project"),
            llm_provider: "mock".into(),
            llm_model: Some("mock-backend".into()),
            context_window: None,
            auto_compact: true,
            auto_compact_threshold: 80,
            provider_health,
            behavior_factory,
        };

        let service = TaskService::new(&state.cmd_tx, &state.tasks);
        let summaries = service.list_tasks().await;
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].id, task_id.to_string());
        assert_eq!(summaries[0].description, "Add tests");
        assert_eq!(summaries[0].kind, "test");
        assert_eq!(summaries[0].state, "Pending");

        let get_summary = service.get_task_summary(task_id).await.unwrap();
        assert_eq!(get_summary.kind, "test");

        let daemon_status = daemon_status_snapshot(&state).await;
        assert_eq!(daemon_status.queued_tasks, 1);
        assert_eq!(daemon_status.running_tasks, 0);
        assert_eq!(daemon_status.subscriber_count, 0);
        assert_eq!(daemon_status.project_root.as_deref(), Some("/tmp/project"));
        assert_eq!(daemon_status.llm_provider.as_deref(), Some("mock"));

        let http_status = http_status_snapshot(&state).await;
        assert_eq!(http_status["total_tasks"], 1);
        assert_eq!(http_status["queued_tasks"], 1);
        assert!(http_status.get("project_root").is_none());
    }

    #[tokio::test]
    async fn submit_payload_behavior_is_transport_agnostic() {
        let tcp_payload = serde_json::json!({
            "description": "Work",
            "kind": "DOCS",
            "targets": ["README.md"],
            "llm_provider": "docs"
        });
        let http_payload = tcp_payload.clone();

        let tcp_task = build_task_from_params(&tcp_payload).unwrap();
        let http_task = build_task_from_params(&http_payload).unwrap();

        assert_eq!(tcp_task.description, http_task.description);
        assert_eq!(tcp_task.kind, http_task.kind);
        assert_eq!(tcp_task.context_refs[0].id, http_task.context_refs[0].id);
        assert_eq!(tcp_task.agent_profile, http_task.agent_profile);
        assert_eq!(tcp_task.priority, http_task.priority);
        assert_eq!(tcp_task.tool_permissions, http_task.tool_permissions);
    }
}
