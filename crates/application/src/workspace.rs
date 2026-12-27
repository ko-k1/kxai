use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use koteli_core::audit::DecisionRecorder;
use koteli_core::event::EventBus;
use koteli_core::repository::{Repository, WorkspaceRepository, WorkspaceTurnTransaction};
use koteli_core::tool::{AgentToolRuntime, ToolDef, ToolResult, TurnTransaction};
use koteli_infrastructure::repository::CapabilityEnforcer;
use koteli_shared::capability::{Action, Capability, ResourcePattern};
use koteli_shared::id::{AgentId, TaskId};
use koteli_shared::task::{ContextKind, Scope, Task, ToolPermissions};
use serde_json::Value;
use uuid::Uuid;

const WORKSPACE_TTL: Duration = Duration::from_secs(15 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WorkspaceId(Uuid);

impl WorkspaceId {
    pub fn as_uuid(self) -> Uuid {
        self.0
    }
}

impl std::fmt::Display for WorkspaceId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(formatter)
    }
}

impl std::str::FromStr for WorkspaceId {
    type Err = uuid::Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        value.parse().map(Self)
    }
}

#[derive(Debug, Clone)]
pub struct WorkspaceOpen {
    pub id: WorkspaceId,
    pub tools: Vec<ToolDef>,
}

pub enum WorkspaceCallOutput {
    Success(String),
    Error(String),
}

struct WorkspaceEntry {
    runtime: AgentToolRuntime,
    last_access: Instant,
}

#[derive(Debug, thiserror::Error)]
pub enum WorkspaceServiceError {
    #[error("workspace is unavailable")]
    Unavailable,
    #[error("workspace tool is unavailable")]
    ToolUnavailable,
    #[error("workspace transaction failed: {0}")]
    Transaction(String),
    #[error("shell-enabled task requires the configured OCI workspace builder")]
    ShellRequiresOci,
}

/// Opaque workspace registry for in-process use and typed daemon adapters.
/// Permissions come from a trusted task rather than workspace-call input.
pub struct WorkspaceService {
    base: Arc<dyn Repository>,
    entries: Mutex<HashMap<WorkspaceId, WorkspaceEntry>>,
    audit: Option<Arc<EventBus>>,
}

impl WorkspaceService {
    /// The project repository every workspace stages over.
    pub(crate) fn base(&self) -> Arc<dyn Repository> {
        self.base.clone()
    }

    pub fn new(base: Arc<dyn Repository>) -> Self {
        Self {
            base,
            entries: Mutex::new(HashMap::new()),
            audit: None,
        }
    }

    /// Record the policy refusals of every workspace opened from here on
    /// `bus`, for the audit trail.
    pub fn with_audit(mut self, bus: Arc<EventBus>) -> Self {
        self.audit = Some(bus);
        self
    }

    pub async fn open_task(
        &self,
        task: &Task,
        agent_id: AgentId,
    ) -> Result<WorkspaceOpen, WorkspaceServiceError> {
        self.expire_inactive();
        if task.tool_permissions.bash {
            return Err(WorkspaceServiceError::ShellRequiresOci);
        }
        // WHY: a remote client drives these tools, so their refusals must reach
        // the audit trail as an in-process worker's do, not only its result.
        let recorder = self.audit.clone().map(|bus| {
            DecisionRecorder::new(bus)
                .for_task(task.id)
                .for_agent(agent_id)
        });
        let mut enforcer =
            CapabilityEnforcer::new(self.base.clone(), agent_id, task_capabilities(task));
        if let Some(recorder) = &recorder {
            enforcer = enforcer.with_recorder(recorder.clone());
        }
        let scoped: Arc<dyn Repository> = Arc::new(enforcer);
        self.open(
            scoped,
            recorder,
            task.tool_permissions,
            task.writable_paths(),
            task.id,
            agent_id,
        )
        .await
    }

    async fn open(
        &self,
        base: Arc<dyn Repository>,
        recorder: Option<DecisionRecorder>,
        permissions: ToolPermissions,
        writable_paths: Vec<PathBuf>,
        task_id: TaskId,
        agent_id: AgentId,
    ) -> Result<WorkspaceOpen, WorkspaceServiceError> {
        let workspace = Arc::new(WorkspaceRepository::new(base));
        let repository: Arc<dyn Repository> = workspace.clone();
        let tools = koteli_agents::code_repository_tools_recorded(
            repository,
            permissions.read,
            writable_paths,
            recorder,
        );
        let transaction: Arc<dyn TurnTransaction> =
            Arc::new(WorkspaceTurnTransaction::new(workspace, task_id, agent_id));
        transaction
            .begin()
            .await
            .map_err(WorkspaceServiceError::Transaction)?;
        let runtime = AgentToolRuntime::new(tools, Some(transaction));
        let definitions = runtime.iter().map(|tool| tool.def()).collect();
        let id = WorkspaceId(Uuid::now_v7());
        self.entries
            .lock()
            .map_err(|_| WorkspaceServiceError::Unavailable)?
            .insert(
                id,
                WorkspaceEntry {
                    runtime,
                    last_access: Instant::now(),
                },
            );
        Ok(WorkspaceOpen {
            id,
            tools: definitions,
        })
    }

    pub async fn call(
        &self,
        id: WorkspaceId,
        tool_name: &str,
        arguments: Value,
    ) -> Result<WorkspaceCallOutput, WorkspaceServiceError> {
        self.expire_inactive();
        let tool = {
            let mut entries = self
                .entries
                .lock()
                .map_err(|_| WorkspaceServiceError::Unavailable)?;
            let entry = entries
                .get_mut(&id)
                .ok_or(WorkspaceServiceError::Unavailable)?;
            entry.last_access = Instant::now();
            entry
                .runtime
                .iter()
                .find(|tool| tool.def().name == tool_name)
                .cloned()
                .ok_or(WorkspaceServiceError::ToolUnavailable)?
        };
        Ok(match tool.call(arguments).await {
            ToolResult::Text(output) => WorkspaceCallOutput::Success(output),
            ToolResult::Error(output) => WorkspaceCallOutput::Error(output),
        })
    }

    pub async fn commit(&self, id: WorkspaceId) -> Result<(), WorkspaceServiceError> {
        let transaction = self.transaction(id)?;
        transaction
            .commit()
            .await
            .map_err(WorkspaceServiceError::Transaction)?;
        self.remove(id)?;
        Ok(())
    }

    pub async fn rollback(&self, id: WorkspaceId) -> Result<(), WorkspaceServiceError> {
        let transaction = self.transaction(id)?;
        transaction
            .rollback()
            .await
            .map_err(WorkspaceServiceError::Transaction)?;
        self.remove(id)?;
        Ok(())
    }

    pub fn expire_inactive(&self) -> usize {
        let Ok(mut entries) = self.entries.lock() else {
            return 0;
        };
        let before = entries.len();
        entries.retain(|_, entry| entry.last_access.elapsed() < WORKSPACE_TTL);
        before - entries.len()
    }

    fn transaction(
        &self,
        id: WorkspaceId,
    ) -> Result<Arc<dyn TurnTransaction>, WorkspaceServiceError> {
        let mut entries = self
            .entries
            .lock()
            .map_err(|_| WorkspaceServiceError::Unavailable)?;
        let entry = entries
            .get_mut(&id)
            .ok_or(WorkspaceServiceError::Unavailable)?;
        entry.last_access = Instant::now();
        entry
            .runtime
            .transaction()
            .cloned()
            .ok_or(WorkspaceServiceError::Unavailable)
    }

    fn remove(&self, id: WorkspaceId) -> Result<(), WorkspaceServiceError> {
        self.entries
            .lock()
            .map_err(|_| WorkspaceServiceError::Unavailable)?
            .remove(&id);
        Ok(())
    }
}

fn task_capabilities(task: &Task) -> Vec<Capability> {
    let mut capabilities: Vec<_> = task
        .context_refs
        .iter()
        .filter(|context| matches!(context.kind, ContextKind::File))
        .filter_map(|context| {
            let mut actions = Vec::new();
            if task.tool_permissions.read {
                actions.push(Action::Read);
            }
            if task.tool_permissions.write && context.scope == Scope::ReadWrite {
                actions.push(Action::Write);
            }
            (!actions.is_empty()).then(|| Capability {
                resource: ResourcePattern(if context.id == "." {
                    "**".into()
                } else if context.id.ends_with(['/', '\\']) {
                    format!("{}*", context.id)
                } else {
                    context.id.clone()
                }),
                actions,
            })
        })
        .collect();
    if task.tool_permissions.read {
        capabilities.push(Capability {
            resource: ResourcePattern("**".into()),
            actions: vec![Action::Read],
        });
    }
    capabilities
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use koteli_infrastructure::repository::InMemoryRepository;
    use koteli_shared::event::{DecisionOutcome, DecisionPoint, SecurityDecision};
    use koteli_shared::id::TaskId;
    use koteli_shared::task::{ContextRef, TaskBudget, TaskState};

    fn task() -> Task {
        Task {
            id: TaskId::new(),
            description: "workspace service".into(),
            kind: "implement".into(),
            state: TaskState::Running,
            priority: 0,
            dependencies: Vec::new(),
            owner: None,
            context_refs: vec![ContextRef {
                kind: ContextKind::File,
                id: ".".into(),
                scope: Scope::ReadWrite,
            }],
            budget: TaskBudget::default(),
            created_at: Utc::now(),
            deadline: None,
            agent_profile: None,
            model: None,
            model_profile: None,
            tool_permissions: ToolPermissions {
                read: true,
                write: true,
                bash: false,
                web: true,
            },
            retry_feedback: Vec::new(),
            brief: Default::default(),
            session: None,
            parent: None,
            resumes: None,
        }
    }

    #[tokio::test]
    async fn opaque_workspaces_stage_until_commit_and_are_independent() {
        let base = Arc::new(InMemoryRepository::new());
        let repository: Arc<dyn Repository> = base.clone();
        let service = WorkspaceService::new(repository);
        let first = service.open_task(&task(), AgentId::new()).await.unwrap();
        let second = service.open_task(&task(), AgentId::new()).await.unwrap();

        let result = service
            .call(
                first.id,
                "write_file",
                serde_json::json!({"path":"value.txt","content":"first"}),
            )
            .await
            .unwrap();
        assert!(matches!(result, WorkspaceCallOutput::Success(_)));
        assert!(
            !base
                .exists(std::path::Path::new("value.txt"))
                .await
                .unwrap()
        );

        service.commit(first.id).await.unwrap();
        assert_eq!(
            base.read_file(std::path::Path::new("value.txt"))
                .await
                .unwrap(),
            b"first\n"
        );
        service.rollback(second.id).await.unwrap();
    }

    async fn decisions(bus: &EventBus) -> Vec<SecurityDecision> {
        bus.replay(koteli_core::event::EventCursor::START)
            .await
            .unwrap()
            .records
            .into_iter()
            .filter_map(|record| match record.event {
                koteli_shared::event::Event::SecurityDecision(decision) => Some(decision),
                _ => None,
            })
            .collect()
    }

    fn scoped_task() -> Task {
        let mut task = task();
        task.context_refs = vec![ContextRef {
            kind: ContextKind::File,
            id: "src/".into(),
            scope: Scope::ReadWrite,
        }];
        task
    }

    #[tokio::test]
    async fn a_refused_workspace_call_is_recorded_for_the_audit_trail() {
        let bus = Arc::new(EventBus::new());
        let repository: Arc<dyn Repository> = Arc::new(InMemoryRepository::new());
        let service = WorkspaceService::new(repository).with_audit(bus.clone());
        let task = scoped_task();
        let agent = AgentId::new();
        let open = service.open_task(&task, agent).await.unwrap();

        let outside = service
            .call(
                open.id,
                "write_file",
                serde_json::json!({"path":"Cargo.toml","content":"x"}),
            )
            .await
            .unwrap();
        let escape = service
            .call(
                open.id,
                "read_file",
                serde_json::json!({"path":"../secret"}),
            )
            .await
            .unwrap();
        assert!(matches!(outside, WorkspaceCallOutput::Error(_)));
        assert!(matches!(escape, WorkspaceCallOutput::Error(_)));

        let recorded = decisions(&bus).await;
        let points: Vec<_> = recorded
            .iter()
            .map(|decision| (decision.point, decision.subject.as_str()))
            .collect();
        assert_eq!(
            points,
            vec![
                (DecisionPoint::Capability, "Cargo.toml"),
                (DecisionPoint::ProjectPath, "../secret"),
            ]
        );
        for decision in &recorded {
            assert_eq!(decision.outcome, DecisionOutcome::Denied);
            assert_eq!(decision.task_id, Some(task.id));
            assert_eq!(decision.agent, Some(agent));
        }
    }

    #[tokio::test]
    async fn an_allowed_workspace_call_records_nothing() {
        let bus = Arc::new(EventBus::new());
        let repository: Arc<dyn Repository> = Arc::new(InMemoryRepository::new());
        let service = WorkspaceService::new(repository).with_audit(bus.clone());
        let open = service
            .open_task(&scoped_task(), AgentId::new())
            .await
            .unwrap();

        let written = service
            .call(
                open.id,
                "write_file",
                serde_json::json!({"path":"src/lib.rs","content":"x"}),
            )
            .await
            .unwrap();
        assert!(matches!(written, WorkspaceCallOutput::Success(_)));
        service.commit(open.id).await.unwrap();
        assert!(decisions(&bus).await.is_empty());
    }
}
