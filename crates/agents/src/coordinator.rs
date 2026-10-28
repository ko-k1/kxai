//! Reliable multi-file task decomposition and child outcome reconciliation.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use koteli_core::agent::{AgentBehavior, AgentOutput};
use koteli_core::event::EventBus;
use koteli_core::message::Mailbox;
use koteli_core::runtime::{RuntimeError, RuntimeHandle};
use koteli_shared::error::{AgentError, RepoError, SystemError};
use koteli_shared::id::{AgentId, TaskId};
use koteli_shared::message::Message as MailboxMessage;
use koteli_shared::task::{ContextKind, ContextRef, Scope, Task, TaskState};

use crate::task_shape::{FileContextError, validate_file_context_refs};
use tracing::{info, warn};

const OUTCOME_RECONCILE_INTERVAL: Duration = Duration::from_millis(50);

/// Runtime operations required by coordinator behavior.
///
/// Child completion is read from the runtime's reliable task snapshot rather
/// than inferred from the lossy observation event bus.
#[async_trait]
pub trait ChildTaskRuntime: Send + Sync {
    async fn submit_child_task(
        &self,
        parent_agent: AgentId,
        task: Task,
    ) -> Result<TaskId, RuntimeError>;
    async fn task_states(
        &self,
        task_ids: &[TaskId],
    ) -> Result<HashMap<TaskId, TaskState>, RuntimeError>;
    async fn cancel_task(&self, task_id: TaskId) -> Result<(), RuntimeError>;
}

#[async_trait]
impl ChildTaskRuntime for RuntimeHandle {
    async fn submit_child_task(
        &self,
        parent_agent: AgentId,
        task: Task,
    ) -> Result<TaskId, RuntimeError> {
        RuntimeHandle::submit_child_task(self, parent_agent, task).await
    }

    async fn task_states(
        &self,
        task_ids: &[TaskId],
    ) -> Result<HashMap<TaskId, TaskState>, RuntimeError> {
        let snapshot = self.snapshot().await?;
        task_ids
            .iter()
            .map(|task_id| {
                snapshot
                    .task(*task_id)
                    .map(|task| (*task_id, task.state))
                    .ok_or(RuntimeError::TaskNotFound(*task_id))
            })
            .collect()
    }

    async fn cancel_task(&self, task_id: TaskId) -> Result<(), RuntimeError> {
        RuntimeHandle::cancel_task(self, task_id).await
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CoordinatorBuildError {
    #[error("coordinator requires at least two distinct writable file contexts, found {count}")]
    InsufficientWritableTargets { count: usize },
    #[error("coordinator does not support {kind:?} context {id:?}")]
    UnsupportedContextKind { kind: ContextKind, id: String },
    #[error("coordinator context path {path} is invalid: {source}")]
    InvalidContextPath {
        path: PathBuf,
        #[source]
        source: Box<RepoError>,
    },
}

#[derive(Debug, thiserror::Error)]
enum CoordinatorExecutionError {
    #[error("failed to submit child task: {0}")]
    Submit(#[source] RuntimeError),
    #[error("failed to query child task outcomes: {0}")]
    Query(#[source] RuntimeError),
    #[error("runtime returned {actual} child outcomes; expected {expected}")]
    IncompleteOutcomeSnapshot { expected: usize, actual: usize },
    #[error("coordinator mailbox is unavailable")]
    MailboxUnavailable,
    #[error("coordinator was cancelled")]
    Cancelled,
    #[error("child tasks did not complete successfully: {0:?}")]
    ChildFailures(Vec<(TaskId, TaskState)>),
}

/// Coordinates one child code task per writable file context.
pub struct CoordinatorAgent {
    task: Task,
    agent_id: AgentId,
    runtime: Arc<dyn ChildTaskRuntime>,
    sub_tasks: Arc<[Task]>,
}

impl CoordinatorAgent {
    pub fn new(
        task: Task,
        agent_id: AgentId,
        runtime: RuntimeHandle,
    ) -> Result<Self, CoordinatorBuildError> {
        Self::with_runtime(task, agent_id, Arc::new(runtime))
    }

    pub fn with_runtime(
        task: Task,
        agent_id: AgentId,
        runtime: Arc<dyn ChildTaskRuntime>,
    ) -> Result<Self, CoordinatorBuildError> {
        let sub_tasks = decompose(&task, agent_id)?;
        Ok(Self {
            task,
            agent_id,
            runtime,
            sub_tasks: sub_tasks.into(),
        })
    }

    async fn cancel_children(&self, task_ids: &[TaskId]) {
        for task_id in task_ids {
            match self.runtime.cancel_task(*task_id).await {
                Ok(())
                | Err(RuntimeError::TaskAlreadyTerminal { .. })
                | Err(RuntimeError::TaskNotFound(_)) => {}
                Err(error) => {
                    warn!(
                        agent = %self.agent_id,
                        child_task = %task_id,
                        "failed to cancel coordinator child: {error}"
                    );
                }
            }
        }
    }

    async fn execute_inner(
        &self,
        mailbox: &mut Mailbox,
    ) -> Result<AgentOutput, CoordinatorExecutionError> {
        let mut mailbox_rx = mailbox
            .receiver()
            .ok_or(CoordinatorExecutionError::MailboxUnavailable)?;
        let mut submitted = Vec::with_capacity(self.sub_tasks.len());

        for sub_task in self.sub_tasks.iter() {
            info!(
                agent = %self.agent_id,
                sub_task = %sub_task.id,
                "coordinator submitting child task"
            );
            match self
                .runtime
                .submit_child_task(self.agent_id, sub_task.clone())
                .await
            {
                Ok(task_id) => submitted.push(task_id),
                Err(error) => {
                    self.cancel_children(&submitted).await;
                    return Err(CoordinatorExecutionError::Submit(error));
                }
            }
        }

        let mut interval = tokio::time::interval(OUTCOME_RECONCILE_INTERVAL);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let terminal_states = loop {
            tokio::select! {
                message = mailbox_rx.recv() => {
                    match message {
                        Some(MailboxMessage::Shutdown) | None => {
                            self.cancel_children(&submitted).await;
                            return Err(CoordinatorExecutionError::Cancelled);
                        }
                        Some(_) => {}
                    }
                }
                _ = interval.tick() => {
                    let states = match self.runtime.task_states(&submitted).await {
                        Ok(states) => states,
                        Err(error) => {
                            self.cancel_children(&submitted).await;
                            return Err(CoordinatorExecutionError::Query(error));
                        }
                    };
                    if states.len() != submitted.len()
                        || submitted.iter().any(|task_id| !states.contains_key(task_id))
                    {
                        self.cancel_children(&submitted).await;
                        return Err(CoordinatorExecutionError::IncompleteOutcomeSnapshot {
                            expected: submitted.len(),
                            actual: states.len(),
                        });
                    }
                    let failed: Vec<_> = submitted
                        .iter()
                        .filter_map(|task_id| {
                            let state = states[task_id];
                            (state.is_terminal() && state != TaskState::Merged)
                                .then_some((*task_id, state))
                        })
                        .collect();
                    if !failed.is_empty() {
                        let unfinished: Vec<_> = submitted
                            .iter()
                            .filter(|task_id| !states[*task_id].is_terminal())
                            .copied()
                            .collect();
                        self.cancel_children(&unfinished).await;
                        return Err(CoordinatorExecutionError::ChildFailures(failed));
                    }
                    if submitted
                        .iter()
                        .all(|task_id| states[task_id] == TaskState::Merged)
                    {
                        break states;
                    }
                }
            }
        };

        info!(
            agent = %self.agent_id,
            task = %self.task.id,
            completed = terminal_states.len(),
            "coordinator reconciled all child outcomes"
        );
        Ok(AgentOutput {
            task_id: self.task.id,
            agent_id: self.agent_id,
            changes: Vec::new(),
            reasoning: format!(
                "Coordinated {} child tasks; all merged successfully",
                terminal_states.len()
            ),
            token_usage: 0,
            latency_ms: 0,
            model: String::new(),
            snapshot_id: koteli_shared::id::SnapshotId::new(),
        })
    }
}

#[async_trait]
impl AgentBehavior for CoordinatorAgent {
    async fn execute(
        &self,
        mailbox: &mut Mailbox,
        _bus: &EventBus,
    ) -> Result<AgentOutput, SystemError> {
        self.execute_inner(mailbox)
            .await
            .map_err(|error| AgentError::SpawnFailed(error.to_string()).into())
    }
}

fn decompose(task: &Task, owner: AgentId) -> Result<Vec<Task>, CoordinatorBuildError> {
    validate_file_context_refs(task).map_err(|error| match error {
        FileContextError::UnsupportedKind { kind, id } => {
            CoordinatorBuildError::UnsupportedContextKind { kind, id }
        }
        FileContextError::InvalidPath { path, source } => {
            CoordinatorBuildError::InvalidContextPath { path, source }
        }
    })?;

    let writable_paths: BTreeSet<PathBuf> = task.writable_paths().into_iter().collect();
    if writable_paths.len() < 2 {
        return Err(CoordinatorBuildError::InsufficientWritableTargets {
            count: writable_paths.len(),
        });
    }
    let shared_read_only: Vec<ContextRef> = task
        .context_refs
        .iter()
        .filter(|context| context.scope == Scope::ReadOnly)
        .cloned()
        .collect();

    Ok(writable_paths
        .into_iter()
        .map(|path| {
            let mut context_refs = Vec::with_capacity(shared_read_only.len() + 1);
            context_refs.push(ContextRef {
                kind: ContextKind::File,
                id: path.to_string_lossy().to_string(),
                scope: Scope::ReadWrite,
            });
            context_refs.extend(shared_read_only.clone());
            Task {
                id: TaskId::new(),
                description: format!("{} — {}", task.description, path.display()),
                kind: task.kind.clone(),
                state: TaskState::Pending,
                priority: task.priority,
                dependencies: Vec::new(),
                owner: Some(owner),
                context_refs,
                budget: task.budget.clone(),
                created_at: task.created_at,
                deadline: task.deadline,
                agent_profile: task.agent_profile.clone(),
                tool_permissions: task.tool_permissions,
                retry_feedback: task.retry_feedback.clone(),
                brief: task.brief.clone(),
                session: task.session.clone(),
                parent: None,
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use chrono::Utc;
    use koteli_core::agent::AgentBehavior;
    use koteli_shared::message::Message;
    use koteli_shared::task::{TaskBudget, ToolPermissions};

    use super::*;

    struct FakeChildRuntime {
        submitted: Mutex<Vec<Task>>,
        cancelled: Mutex<Vec<TaskId>>,
        states: Vec<TaskState>,
        fail_submission_at: Option<usize>,
        query_error: bool,
        incomplete_query: bool,
    }

    impl FakeChildRuntime {
        fn new(terminal_state: TaskState) -> Self {
            Self {
                submitted: Mutex::new(Vec::new()),
                cancelled: Mutex::new(Vec::new()),
                states: vec![terminal_state],
                fail_submission_at: None,
                query_error: false,
                incomplete_query: false,
            }
        }

        fn with_states(states: Vec<TaskState>) -> Self {
            Self {
                states,
                ..Self::new(TaskState::Running)
            }
        }

        fn failing_submission_at(index: usize) -> Self {
            Self {
                fail_submission_at: Some(index),
                ..Self::new(TaskState::Running)
            }
        }

        fn failing_queries() -> Self {
            Self {
                query_error: true,
                ..Self::new(TaskState::Running)
            }
        }

        fn with_incomplete_query() -> Self {
            Self {
                incomplete_query: true,
                ..Self::new(TaskState::Running)
            }
        }
    }

    #[async_trait]
    impl ChildTaskRuntime for FakeChildRuntime {
        async fn submit_child_task(
            &self,
            parent_agent: AgentId,
            task: Task,
        ) -> Result<TaskId, RuntimeError> {
            assert_eq!(task.owner, Some(parent_agent));
            let submitted_count = self.submitted.lock().unwrap().len();
            if self.fail_submission_at == Some(submitted_count) {
                return Err(RuntimeError::Invariant(
                    "scripted child submission failure".into(),
                ));
            }
            let task_id = task.id;
            self.submitted.lock().unwrap().push(task);
            Ok(task_id)
        }

        async fn task_states(
            &self,
            task_ids: &[TaskId],
        ) -> Result<HashMap<TaskId, TaskState>, RuntimeError> {
            if self.query_error {
                return Err(RuntimeError::Invariant(
                    "scripted child outcome query failure".into(),
                ));
            }
            let take = task_ids
                .len()
                .saturating_sub(usize::from(self.incomplete_query));
            Ok(task_ids
                .iter()
                .take(take)
                .enumerate()
                .map(|(index, task_id)| {
                    let state = self
                        .states
                        .get(index)
                        .or_else(|| self.states.last())
                        .copied()
                        .unwrap_or(TaskState::Running);
                    (*task_id, state)
                })
                .collect())
        }

        async fn cancel_task(&self, task_id: TaskId) -> Result<(), RuntimeError> {
            self.cancelled.lock().unwrap().push(task_id);
            Ok(())
        }
    }

    fn multi_file_task() -> Task {
        Task {
            id: TaskId::new(),
            description: "update both modules".into(),
            kind: "implement".into(),
            state: TaskState::Running,
            priority: 3,
            dependencies: Vec::new(),
            owner: None,
            context_refs: vec![
                ContextRef {
                    kind: ContextKind::File,
                    id: "src/a.rs".into(),
                    scope: Scope::ReadWrite,
                },
                ContextRef {
                    kind: ContextKind::File,
                    id: "src/b.rs".into(),
                    scope: Scope::ReadWrite,
                },
                ContextRef {
                    kind: ContextKind::File,
                    id: "Cargo.toml".into(),
                    scope: Scope::ReadOnly,
                },
            ],
            budget: TaskBudget::default(),
            created_at: Utc::now(),
            deadline: None,
            agent_profile: Some("build".into()),
            tool_permissions: ToolPermissions {
                read: true,
                write: true,
                bash: false,
                web: true,
            },
            retry_feedback: vec!["preserve API".into()],
            brief: koteli_shared::task::TaskBrief {
                acceptance_criteria: vec!["both files compile".into()],
                constraints: vec!["no new dependency".into()],
                risk: koteli_shared::task::RiskAssessment::from_factors(vec![
                    koteli_shared::task::RiskFactor::BuildOrRelease("Cargo.toml".into()),
                ]),
            },
            session: None,
            parent: None,
        }
    }

    #[tokio::test]
    async fn completion_uses_runtime_snapshot_without_observation_events() {
        let runtime = Arc::new(FakeChildRuntime::new(TaskState::Merged));
        let agent_id = AgentId::new();
        let agent =
            CoordinatorAgent::with_runtime(multi_file_task(), agent_id, runtime.clone()).unwrap();
        let mut mailbox = Mailbox::new(agent_id);

        let output = agent.execute(&mut mailbox, &EventBus::new()).await.unwrap();

        assert!(output.reasoning.contains("all merged successfully"));
        assert_eq!(runtime.submitted.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn decomposition_preserves_shared_context_budget_profile_and_permissions() {
        let runtime = Arc::new(FakeChildRuntime::new(TaskState::Merged));
        let task = multi_file_task();
        let expected_budget = task.budget.clone();
        let expected_permissions = task.tool_permissions;
        let expected_brief = task.brief.clone();
        let agent_id = AgentId::new();
        let agent = CoordinatorAgent::with_runtime(task, agent_id, runtime.clone()).unwrap();
        let mut mailbox = Mailbox::new(agent_id);

        agent.execute(&mut mailbox, &EventBus::new()).await.unwrap();

        let submitted = runtime.submitted.lock().unwrap();
        for child in submitted.iter() {
            assert_eq!(child.writable_paths().len(), 1);
            assert!(child.target_paths().contains(&PathBuf::from("Cargo.toml")));
            assert_eq!(child.budget.max_tokens, expected_budget.max_tokens);
            assert_eq!(child.agent_profile.as_deref(), Some("build"));
            assert_eq!(child.tool_permissions, expected_permissions);
            assert_eq!(child.retry_feedback, vec!["preserve API"]);
            // A child keeps its parent's, more conservative, risk.
            assert_eq!(child.brief, expected_brief);
        }
    }

    #[tokio::test]
    async fn child_failure_fails_coordinator() {
        let runtime = Arc::new(FakeChildRuntime::new(TaskState::RetryExhausted));
        let agent_id = AgentId::new();
        let agent = CoordinatorAgent::with_runtime(multi_file_task(), agent_id, runtime).unwrap();
        let mut mailbox = Mailbox::new(agent_id);

        let error = agent
            .execute(&mut mailbox, &EventBus::new())
            .await
            .unwrap_err();

        assert!(error.to_string().contains("did not complete successfully"));
        assert!(error.to_string().contains("RetryExhausted"));
    }

    #[tokio::test]
    async fn child_failure_cancels_unfinished_siblings() {
        let runtime = Arc::new(FakeChildRuntime::with_states(vec![
            TaskState::Failed,
            TaskState::Running,
        ]));
        let agent_id = AgentId::new();
        let agent =
            CoordinatorAgent::with_runtime(multi_file_task(), agent_id, runtime.clone()).unwrap();
        let mut mailbox = Mailbox::new(agent_id);

        let error = agent
            .execute(&mut mailbox, &EventBus::new())
            .await
            .unwrap_err();

        assert!(error.to_string().contains("Failed"));
        assert_eq!(runtime.cancelled.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn partial_submission_failure_cancels_submitted_children() {
        let runtime = Arc::new(FakeChildRuntime::failing_submission_at(1));
        let agent_id = AgentId::new();
        let agent =
            CoordinatorAgent::with_runtime(multi_file_task(), agent_id, runtime.clone()).unwrap();
        let mut mailbox = Mailbox::new(agent_id);

        let error = agent
            .execute(&mut mailbox, &EventBus::new())
            .await
            .unwrap_err();

        assert!(error.to_string().contains("failed to submit child task"));
        assert_eq!(runtime.submitted.lock().unwrap().len(), 1);
        assert_eq!(runtime.cancelled.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn outcome_query_failure_cancels_submitted_children() {
        let runtime = Arc::new(FakeChildRuntime::failing_queries());
        let agent_id = AgentId::new();
        let agent =
            CoordinatorAgent::with_runtime(multi_file_task(), agent_id, runtime.clone()).unwrap();
        let mut mailbox = Mailbox::new(agent_id);

        let error = agent
            .execute(&mut mailbox, &EventBus::new())
            .await
            .unwrap_err();

        assert!(
            error
                .to_string()
                .contains("failed to query child task outcomes")
        );
        assert_eq!(runtime.cancelled.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn incomplete_outcome_query_cannot_report_false_completion() {
        let runtime = Arc::new(FakeChildRuntime::with_incomplete_query());
        let agent_id = AgentId::new();
        let agent =
            CoordinatorAgent::with_runtime(multi_file_task(), agent_id, runtime.clone()).unwrap();
        let mut mailbox = Mailbox::new(agent_id);

        let error = agent
            .execute(&mut mailbox, &EventBus::new())
            .await
            .unwrap_err();

        assert!(error.to_string().contains("expected 2"));
        assert_eq!(runtime.cancelled.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn parent_shutdown_cancels_submitted_children() {
        let runtime = Arc::new(FakeChildRuntime::new(TaskState::Running));
        let agent_id = AgentId::new();
        let agent =
            CoordinatorAgent::with_runtime(multi_file_task(), agent_id, runtime.clone()).unwrap();
        let mut mailbox = Mailbox::new(agent_id);
        let sender = mailbox.sender();
        let execute = tokio::spawn(async move {
            agent
                .execute(&mut mailbox, &EventBus::new())
                .await
                .unwrap_err()
        });

        tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                if runtime.submitted.lock().unwrap().len() == 2 {
                    return;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        sender.send(Message::Shutdown).await.unwrap();

        let error = execute.await.unwrap();
        assert!(error.to_string().contains("cancelled"));
        assert_eq!(runtime.cancelled.lock().unwrap().len(), 2);
    }

    #[test]
    fn unsupported_task_shape_is_typed_at_construction() {
        let runtime = Arc::new(FakeChildRuntime::new(TaskState::Merged));
        let mut task = multi_file_task();
        task.context_refs[0].kind = ContextKind::Schema;

        let error = match CoordinatorAgent::with_runtime(task, AgentId::new(), runtime) {
            Ok(_) => panic!("unsupported coordinator task unexpectedly constructed"),
            Err(error) => error,
        };

        assert!(matches!(
            error,
            CoordinatorBuildError::UnsupportedContextKind {
                kind: ContextKind::Schema,
                ..
            }
        ));
    }

    #[test]
    fn invalid_child_path_is_typed_at_construction() {
        let runtime = Arc::new(FakeChildRuntime::new(TaskState::Merged));
        let mut task = multi_file_task();
        task.context_refs[0].id = "../outside.rs".into();

        let error = match CoordinatorAgent::with_runtime(task, AgentId::new(), runtime) {
            Ok(_) => panic!("invalid coordinator path unexpectedly constructed"),
            Err(error) => error,
        };

        assert!(matches!(
            error,
            CoordinatorBuildError::InvalidContextPath { .. }
        ));
    }
}
