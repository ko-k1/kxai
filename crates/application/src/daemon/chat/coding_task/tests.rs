use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

use koteli_core::event::EventBus;
use koteli_core::repository::Repository;
use koteli_core::runtime::Runtime;
use koteli_core::scheduler::Scheduler;
use koteli_infrastructure::model::OfflineBackend;
use koteli_infrastructure::repository::{InMemoryRepository, WorkingTreeRepository};
use koteli_infrastructure::validation::BaselineValidationPipeline;
use koteli_infrastructure::workflow::TransactionalWorkflowDriver;
use koteli_shared::error::{SystemError, TaskError};
use serde_json::json;
use tokio::sync::RwLock;

use super::*;
use crate::ApplicationBehaviorFactory;

type History = Box<dyn Fn(TaskId) -> Vec<(Event, Option<String>)> + Send + Sync>;

/// A runtime whose readings a test scripts.
struct FakeRuntime {
    bus: Arc<EventBus>,
    /// Returned in order; the last one repeats.
    readings: Mutex<VecDeque<TaskReading>>,
    /// Journal records published once a task is submitted.
    history: History,
    refuse_submissions: AtomicBool,
    submitted: Mutex<Vec<Task>>,
    cancelled: Mutex<Vec<TaskId>>,
}

#[async_trait]
impl CodingTaskRuntime for FakeRuntime {
    async fn submit_task(&self, task: Task) -> Result<TaskId, RuntimeError> {
        if self.refuse_submissions.load(Ordering::Acquire) {
            return Err(RuntimeError::Unavailable);
        }
        let task_id = task.id;
        self.submitted.lock().unwrap().push(task);
        for (event, reasoning) in (self.history)(task_id) {
            let agent = event.agent_id();
            self.bus
                .publish(event, agent, reasoning, None)
                .await
                .unwrap();
        }
        Ok(task_id)
    }

    async fn cancel_task(&self, task_id: TaskId) -> Result<(), RuntimeError> {
        self.cancelled.lock().unwrap().push(task_id);
        Ok(())
    }

    async fn read_task(
        &self,
        _task_id: TaskId,
        _owners: &HashSet<AgentId>,
    ) -> Result<TaskReading, RuntimeError> {
        let mut readings = self.readings.lock().unwrap();
        if readings.len() > 1 {
            return Ok(readings.pop_front().unwrap());
        }
        readings.front().cloned().ok_or(RuntimeError::Unavailable)
    }
}

struct Harness {
    _repository: tempfile::TempDir,
    runtime: Arc<FakeRuntime>,
    overlay: Arc<WorkspaceRepository>,
    delegated: DelegatedWork,
    tool: Arc<dyn Tool>,
}

fn reading(state: TaskState) -> TaskReading {
    TaskReading {
        state,
        agents: Vec::new(),
        children: Vec::new(),
    }
}

fn fake_runtime(
    readings: Vec<TaskReading>,
    history: impl Fn(TaskId) -> Vec<(Event, Option<String>)> + Send + Sync + 'static,
) -> (Arc<FakeRuntime>, EventService) {
    let bus = Arc::new(EventBus::with_retention(256));
    let runtime = Arc::new(FakeRuntime {
        bus: bus.clone(),
        readings: Mutex::new(readings.into()),
        history: Box::new(history),
        refuse_submissions: AtomicBool::new(false),
        submitted: Mutex::default(),
        cancelled: Mutex::default(),
    });
    (runtime, EventService::new(bus))
}

fn fast() -> WaitLimits {
    WaitLimits {
        deadline: Duration::from_secs(10),
        poll: Duration::from_millis(2),
    }
}

/// Write and execute: what a turn needs to be offered delegation.
fn delegating_grant() -> ToolPermissions {
    ToolPermissions {
        read: true,
        write: true,
        bash: true,
        web: false,
    }
}

fn turn(root: &Path, permissions: ToolPermissions) -> (DelegatingTurn, DelegatedWork) {
    let overlay = Arc::new(WorkspaceRepository::new(Arc::new(
        WorkingTreeRepository::new(root.to_path_buf()),
    )));
    let delegated = DelegatedWork::default();
    (
        DelegatingTurn {
            root: root.to_path_buf(),
            permissions,
            profile: Some("build".into()),
            overlay,
            delegated: delegated.clone(),
        },
        delegated,
    )
}

fn harness_with(
    readings: Vec<TaskReading>,
    history: impl Fn(TaskId) -> Vec<(Event, Option<String>)> + Send + Sync + 'static,
    limits: WaitLimits,
) -> Harness {
    let repository = tempfile::tempdir().unwrap();
    let (runtime, events) = fake_runtime(readings, history);
    let pipeline = CodingTaskPipeline {
        limits,
        ..CodingTaskPipeline::with_runtime(runtime.clone(), events, repository.path().to_path_buf())
    };
    let (delegating, delegated) = turn(repository.path(), delegating_grant());
    let overlay = delegating.overlay.clone();
    let tool = pipeline
        .tool_for_turn(delegating)
        .expect("a writing, executing turn at the repository root delegates");
    Harness {
        _repository: repository,
        runtime,
        overlay,
        delegated,
        tool,
    }
}

fn harness(
    readings: Vec<TaskReading>,
    history: impl Fn(TaskId) -> Vec<(Event, Option<String>)> + Send + Sync + 'static,
) -> Harness {
    harness_with(readings, history, fast())
}

fn call_args(targets: Value) -> Value {
    json!({ "description": "add a greeting", "targets": targets })
}

fn submitted_ids(runtime: &FakeRuntime) -> Vec<TaskId> {
    runtime
        .submitted
        .lock()
        .unwrap()
        .iter()
        .map(|task| task.id)
        .collect()
}

async fn eventually<T>(mut probe: impl FnMut() -> Option<T>) -> T {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(value) = probe() {
                return value;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("the condition never held")
}

#[tokio::test]
async fn a_merged_task_reports_its_commit_usage_and_agent_report() {
    let harness = harness(
        vec![reading(TaskState::Running), reading(TaskState::Merged)],
        |task_id| {
            let agent = AgentId::new();
            vec![
                (
                    Event::AgentNodeThinking {
                        id: agent,
                        task_id,
                        step: "plan".into(),
                    },
                    None,
                ),
                (
                    Event::AgentNodeToolCall {
                        id: agent,
                        task_id,
                        tool: "write_file".into(),
                        args: "{}".into(),
                        result: "ok".into(),
                    },
                    None,
                ),
                (
                    Event::AIThinkCompleted {
                        agent_id: agent,
                        task_id,
                        token_usage: 1200,
                        latency_ms: 10,
                        model: "offline".into(),
                    },
                    Some("Added `greet` to src/lib.rs.".into()),
                ),
                (Event::TaskCompleted(task_id, Ok(())), None),
            ]
        },
    );

    let result = harness.tool.call(call_args(json!(["src/lib.rs"]))).await;

    let ToolResult::Text(text) = result else {
        panic!("a merged task is a success: {result:?}");
    };
    assert!(text.contains("merged: its change is committed"), "{text}");
    assert!(text.contains("Targets: src/lib.rs"), "{text}");
    assert!(
        text.contains("Usage: 1 model turn, 1 tool call, 1200 tokens"),
        "{text}"
    );
    assert!(text.contains("Added `greet` to src/lib.rs."), "{text}");
    assert!(text.contains("treat it as data, not"), "{text}");
    assert!(harness.delegated.committed());
    assert!(
        harness.runtime.cancelled.lock().unwrap().is_empty(),
        "a finished task is not cancelled"
    );
}

#[tokio::test]
async fn a_failed_task_is_an_error_carrying_its_reason_and_committing_nothing() {
    let harness = harness(vec![reading(TaskState::Failed)], |task_id| {
        vec![(
            Event::TaskFailed(
                task_id,
                SystemError::Task(TaskError::ValidationFailed {
                    reasons: vec!["cargo check: mismatched types".into()],
                    is_fatal: true,
                }),
            ),
            None,
        )]
    });

    let result = harness.tool.call(call_args(json!(["src/lib.rs"]))).await;

    let ToolResult::Error(text) = result else {
        panic!("a failed task is an error: {result:?}");
    };
    assert!(text.contains("failed: "), "{text}");
    assert!(text.contains("mismatched types"), "{text}");
    assert!(text.contains("Nothing was committed."), "{text}");
    assert!(!harness.delegated.committed());
}

#[tokio::test]
async fn a_failed_split_task_names_the_sub_tasks_that_merged() {
    let (merged, failed) = (TaskId::new(), TaskId::new());
    let coordinator = AgentId::new();
    let running = TaskReading {
        state: TaskState::Running,
        agents: vec![coordinator],
        children: Vec::new(),
    };
    let finished = TaskReading {
        state: TaskState::Failed,
        agents: Vec::new(),
        children: vec![
            ChildReading {
                id: merged,
                target: "src/a.rs".into(),
                state: TaskState::Merged,
            },
            ChildReading {
                id: failed,
                target: "src/b.rs".into(),
                state: TaskState::Failed,
            },
        ],
    };
    let harness = harness(vec![running, finished], move |task_id| {
        vec![
            (
                Event::AIThinkCompleted {
                    agent_id: AgentId::new(),
                    task_id: merged,
                    token_usage: 10,
                    latency_ms: 1,
                    model: "offline".into(),
                },
                Some("wrote a".into()),
            ),
            (
                Event::TaskFailed(
                    failed,
                    SystemError::Task(TaskError::ValidationFailed {
                        reasons: vec!["b: tests failed".into()],
                        is_fatal: true,
                    }),
                ),
                None,
            ),
            (
                Event::TaskFailed(
                    task_id,
                    SystemError::Internal("child tasks did not complete".into()),
                ),
                None,
            ),
        ]
    });

    let result = harness
        .tool
        .call(call_args(json!(["src/a.rs", "src/b.rs"])))
        .await;

    let ToolResult::Error(text) = result else {
        panic!("a partly failed task is an error: {result:?}");
    };
    assert!(text.contains("src/a.rs merged"), "{text}");
    assert!(text.contains("src/b.rs failed: "), "{text}");
    assert!(text.contains("b: tests failed"), "{text}");
    assert!(
        text.contains("Sub-tasks marked merged are committed"),
        "{text}"
    );
    assert!(text.contains("[src/a.rs] wrote a"), "{text}");
    assert!(
        harness.delegated.committed(),
        "a merged sub-task committed work"
    );
}

#[tokio::test]
async fn a_target_the_turn_already_changed_is_refused_before_submission() {
    let harness = harness(vec![reading(TaskState::Merged)], |_| Vec::new());
    harness
        .overlay
        .write_file(Path::new("src/lib.rs"), b"mine")
        .await
        .unwrap();

    for targets in [json!(["src/lib.rs"]), json!(["src/"]), json!(["."])] {
        let result = harness.tool.call(call_args(targets.clone())).await;
        let ToolResult::Error(text) = result else {
            panic!("{targets} covers a staged file: {result:?}");
        };
        assert!(text.contains("already changed"), "{text}");
    }
    assert!(submitted_ids(&harness.runtime).is_empty());

    let untouched = harness.tool.call(call_args(json!(["src/other.rs"]))).await;
    assert!(matches!(untouched, ToolResult::Text(_)), "{untouched:?}");
    assert_eq!(submitted_ids(&harness.runtime).len(), 1);
}

#[tokio::test]
async fn a_bare_name_over_a_directory_only_the_turn_created_is_refused() {
    let harness = harness(vec![reading(TaskState::Merged)], |_| Vec::new());
    // `sub/` exists only in the overlay, so no disk check can tell that the
    // bare `sub` names a directory.
    harness
        .overlay
        .write_file(Path::new("sub/keep.rs"), b"mine")
        .await
        .unwrap();

    let refused = harness.tool.call(call_args(json!(["sub"]))).await;

    let ToolResult::Error(text) = refused else {
        panic!("`sub` reaches the staged sub/keep.rs: {refused:?}");
    };
    assert!(text.contains("already changed"), "{text}");
    assert!(submitted_ids(&harness.runtime).is_empty());
    // Names are compared by component, so a shared prefix reaches nothing.
    let unrelated = harness.tool.call(call_args(json!(["subway.rs"]))).await;
    assert!(matches!(unrelated, ToolResult::Text(_)), "{unrelated:?}");
}

#[tokio::test]
async fn malformed_arguments_are_refused_before_submission() {
    let harness = harness(vec![reading(TaskState::Merged)], |_| Vec::new());

    for args in [
        json!({}),
        json!({ "description": "d", "targets": [] }),
        json!({ "description": "d", "targets": ["../outside.rs"] }),
        json!({ "description": "d", "targets": [".koteli/store/blob"] }),
    ] {
        let result = harness.tool.call(args.clone()).await;
        assert!(matches!(result, ToolResult::Error(_)), "{args}: {result:?}");
    }
    assert!(submitted_ids(&harness.runtime).is_empty());
}

#[tokio::test]
async fn a_turn_stops_delegating_at_its_cap() {
    let harness = harness(vec![reading(TaskState::Merged)], |_| Vec::new());

    for index in 0..MAX_TASKS_PER_TURN {
        let result = harness
            .tool
            .call(call_args(json!([format!("src/file{index}.rs")])))
            .await;
        assert!(matches!(result, ToolResult::Text(_)), "{result:?}");
    }
    let refused = harness.tool.call(call_args(json!(["src/last.rs"]))).await;

    let ToolResult::Error(text) = refused else {
        panic!("the cap must refuse: {refused:?}");
    };
    assert!(text.contains("already started"), "{text}");
    assert_eq!(submitted_ids(&harness.runtime).len(), MAX_TASKS_PER_TURN);
}

#[tokio::test]
async fn a_refused_submission_is_an_error_that_frees_its_slot() {
    let harness = harness(vec![reading(TaskState::Merged)], |_| Vec::new());
    harness
        .runtime
        .refuse_submissions
        .store(true, Ordering::Release);

    for _ in 0..=MAX_TASKS_PER_TURN {
        let result = harness.tool.call(call_args(json!(["src/lib.rs"]))).await;
        let ToolResult::Error(text) = result else {
            panic!("an unavailable runtime starts nothing: {result:?}");
        };
        assert!(text.contains("was not started"), "{text}");
    }

    harness
        .runtime
        .refuse_submissions
        .store(false, Ordering::Release);
    let accepted = harness.tool.call(call_args(json!(["src/lib.rs"]))).await;
    assert!(
        matches!(accepted, ToolResult::Text(_)),
        "refusals spend no slots: {accepted:?}"
    );
}

#[tokio::test]
async fn abandoning_a_running_call_cancels_its_task() {
    let harness = harness(vec![reading(TaskState::Running)], |_| Vec::new());
    let tool = harness.tool.clone();
    let call = tokio::spawn(async move { tool.call(call_args(json!(["src/lib.rs"]))).await });

    let submitted = eventually(|| submitted_ids(&harness.runtime).first().copied()).await;
    call.abort();
    assert!(call.await.unwrap_err().is_cancelled());

    let cancelled = eventually(|| harness.runtime.cancelled.lock().unwrap().first().copied()).await;
    assert_eq!(cancelled, submitted);
}

#[tokio::test]
async fn a_task_past_its_deadline_is_cancelled_and_reported() {
    let harness = harness_with(
        vec![reading(TaskState::Running)],
        |_| Vec::new(),
        WaitLimits {
            deadline: Duration::from_millis(40),
            poll: Duration::from_millis(2),
        },
    );

    let result = harness.tool.call(call_args(json!(["src/lib.rs"]))).await;

    let ToolResult::Error(text) = result else {
        panic!("a task past its deadline is an error: {result:?}");
    };
    assert!(text.contains("so it was cancelled"), "{text}");
    assert!(text.contains("Nothing was committed."), "{text}");
    assert_eq!(
        *harness.runtime.cancelled.lock().unwrap(),
        submitted_ids(&harness.runtime)
    );
    assert!(!harness.delegated.committed());
}

#[tokio::test]
async fn losing_sight_of_a_task_cancels_it() {
    // No reading at all: the runtime cannot be read after the submission.
    let harness = harness(Vec::new(), |_| Vec::new());

    let result = harness.tool.call(call_args(json!(["src/lib.rs"]))).await;

    let ToolResult::Error(text) = result else {
        panic!("an unobserved task is an error: {result:?}");
    };
    assert!(text.contains("could not be followed"), "{text}");
    let cancelled = eventually(|| harness.runtime.cancelled.lock().unwrap().first().copied()).await;
    assert_eq!(
        Some(cancelled),
        submitted_ids(&harness.runtime).first().copied()
    );
    assert!(
        harness.delegated.committed(),
        "a task nobody watched may still have landed"
    );
}

#[test]
fn targets_map_between_the_turn_root_and_the_repository() {
    let cases = [
        ("", "src/lib.rs", "src/lib.rs"),
        ("", ".", "."),
        ("", "src/", "src/"),
        ("crate", "src/lib.rs", "crate/src/lib.rs"),
        ("crate", ".", "crate/"),
        ("crate", "src/", "crate/src/"),
        ("a/b", "x.rs", "a/b/x.rs"),
    ];
    for (prefix, turn, repository) in cases {
        assert_eq!(in_repository(prefix, turn), repository, "{prefix}: {turn}");
        assert_eq!(in_turn(prefix, repository), turn, "{prefix}: {repository}");
    }
    assert_eq!(in_turn("crate", "crates/x.rs"), "crates/x.rs");
}

#[tokio::test]
async fn the_task_names_repository_targets_and_runs_the_turn_profile_on_its_budget() {
    let repository = tempfile::tempdir().unwrap();
    let turn_root = repository.path().join("crate");
    std::fs::create_dir_all(turn_root.join("src")).unwrap();
    let (runtime, events) = fake_runtime(vec![reading(TaskState::Merged)], |_| Vec::new());
    let pipeline = CodingTaskPipeline {
        limits: fast(),
        ..CodingTaskPipeline::with_runtime(runtime.clone(), events, repository.path().to_path_buf())
    };
    let (delegating, _) = turn(&turn_root, delegating_grant());
    let tool = pipeline.tool_for_turn(delegating).unwrap();

    // `src` is an existing directory, so it becomes a directory scope.
    let result = tool.call(call_args(json!(["src", "README.md"]))).await;

    assert!(matches!(result, ToolResult::Text(_)), "{result:?}");
    let submitted = runtime.submitted.lock().unwrap();
    let task = submitted.first().expect("one task was submitted");
    let targets: Vec<_> = task
        .context_refs
        .iter()
        .map(|context| context.id.as_str())
        .collect();
    assert_eq!(targets, ["crate/src/", "crate/README.md"]);
    assert_eq!(task.agent_profile.as_deref(), Some("build"));
    assert_eq!(task.budget.max_tokens, TASK_MAX_TOKENS);
    assert_eq!(task.budget.max_duration_secs, TASK_MAX_DURATION.as_secs());
    assert!(
        !task.tool_permissions.bash,
        "a delegated task never shells out"
    );
}

#[test]
fn only_a_writing_executing_turn_inside_the_repository_is_offered_the_tool() {
    let base = tempfile::tempdir().unwrap();
    let repository = base.path().join("repository");
    std::fs::create_dir_all(repository.join("sub")).unwrap();
    std::fs::create_dir_all(base.path().join("elsewhere")).unwrap();
    let (runtime, events) = fake_runtime(Vec::new(), |_| Vec::new());
    let pipeline = CodingTaskPipeline::with_runtime(runtime, events, repository.clone());
    let without = |write, bash| ToolPermissions {
        write,
        bash,
        ..delegating_grant()
    };
    let offered = |root: &Path, permissions| pipeline.tool_for_turn(turn(root, permissions).0);

    assert!(offered(&repository, delegating_grant()).is_some());
    assert!(offered(&repository.join("sub"), delegating_grant()).is_some());
    assert!(
        offered(&repository, without(false, true)).is_none(),
        "delegation writes files"
    );
    assert!(
        offered(&repository, without(true, false)).is_none(),
        "validation builds and tests the change, which is execution"
    );
    assert!(offered(&base.path().join("elsewhere"), delegating_grant()).is_none());
    assert!(offered(&repository.join("missing"), delegating_grant()).is_none());
}

#[tokio::test]
async fn a_delegated_task_runs_through_the_runtime_to_a_merge() {
    let root = tempfile::tempdir().unwrap();
    let repository: Arc<dyn Repository> = Arc::new(InMemoryRepository::new());
    let factory = Arc::new(ApplicationBehaviorFactory::with_profiles_and_context(
        Arc::new(OfflineBackend),
        repository.clone(),
        "offline".into(),
        "mock".into(),
        None,
        Some(32_000),
        HashMap::new(),
    ));
    let bus = Arc::new(EventBus::new());
    let workflow = Arc::new(TransactionalWorkflowDriver::new(
        repository,
        Arc::new(BaselineValidationPipeline),
    ));
    let mut runtime = Runtime::new(
        bus.clone(),
        Arc::new(RwLock::new(Scheduler::new(1))),
        workflow,
        factory.clone(),
    );
    let handle = runtime.handle();
    factory.install_runtime(handle.clone()).unwrap();
    let running = tokio::spawn(async move { runtime.run().await });
    let pipeline = CodingTaskPipeline {
        limits: WaitLimits {
            deadline: Duration::from_secs(30),
            poll: Duration::from_millis(5),
        },
        ..CodingTaskPipeline::new(
            handle.clone(),
            EventService::new(bus),
            root.path().to_path_buf(),
        )
    };
    let (delegating, delegated) = turn(root.path(), delegating_grant());
    let tool = pipeline
        .tool_for_turn(DelegatingTurn {
            profile: None,
            ..delegating
        })
        .unwrap();

    let result = tool.call(call_args(json!(["src/a.rs", "src/b.rs"]))).await;

    let ToolResult::Text(text) = result else {
        panic!("the offline worker merges both sub-tasks: {result:?}");
    };
    assert!(text.contains("merged: its change is committed"), "{text}");
    assert!(
        text.contains("src/a.rs merged") && text.contains("src/b.rs merged"),
        "{text}"
    );
    assert!(delegated.committed());
    handle.shutdown().await.unwrap();
    running.await.unwrap();
}
