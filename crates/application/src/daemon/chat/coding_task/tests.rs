use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

use koteli_core::chat::ChatEvent;
use koteli_core::event::EventBus;
use koteli_core::repository::Repository;
use koteli_core::runtime::Runtime;
use koteli_core::scheduler::Scheduler;
use koteli_core::validation::{ValidationResult, ValidationStatus};
use koteli_infrastructure::model::OfflineBackend;
use koteli_infrastructure::repository::{InMemoryRepository, WorkingTreeRepository};
use koteli_infrastructure::validation::BaselineValidationPipeline;
use koteli_infrastructure::workflow::TransactionalWorkflowDriver;
use koteli_shared::error::{SystemError, TaskError};
use koteli_shared::id::CommitId;
use serde_json::json;
use tokio::sync::RwLock;
use tokio::sync::mpsc;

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
    /// Steering sent to workers, and asks, in order (I-074 S2).
    steered: Mutex<Vec<(AgentId, koteli_shared::message::AgentSteer)>>,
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

    async fn steer(
        &self,
        agent: AgentId,
        steer: koteli_shared::message::AgentSteer,
    ) -> Result<(), RuntimeError> {
        self.steered.lock().unwrap().push((agent, steer));
        Ok(())
    }

    async fn ask(&self, agent: AgentId, text: String) -> Result<(), RuntimeError> {
        self.steered
            .lock()
            .unwrap()
            .push((agent, koteli_shared::message::AgentSteer::Ask { text }));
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
        stopped: None,
        state,
        agents: Vec::new(),
        children: Vec::new(),
        checks: Vec::new(),
    }
}

fn check(name: &str, status: ValidationStatus, message: Option<&str>) -> ValidationResult {
    ValidationResult {
        check_name: name.into(),
        status,
        is_hard: true,
        message: message.map(Into::into),
        run: None,
    }
}

fn fake_runtime(
    readings: Vec<TaskReading>,
    history: impl Fn(TaskId) -> Vec<(Event, Option<String>)> + Send + Sync + 'static,
) -> (Arc<FakeRuntime>, EventService) {
    fake_runtime_with_retention(256, readings, history)
}

fn fake_runtime_with_retention(
    retention: usize,
    readings: Vec<TaskReading>,
    history: impl Fn(TaskId) -> Vec<(Event, Option<String>)> + Send + Sync + 'static,
) -> (Arc<FakeRuntime>, EventService) {
    let bus = Arc::new(EventBus::with_retention(retention));
    let runtime = Arc::new(FakeRuntime {
        bus: bus.clone(),
        readings: Mutex::new(readings.into()),
        history: Box::new(history),
        refuse_submissions: AtomicBool::new(false),
        submitted: Mutex::default(),
        cancelled: Mutex::default(),
        steered: Mutex::default(),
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
pub(super) fn delegating_grant() -> ToolPermissions {
    ToolPermissions {
        read: true,
        write: true,
        bash: true,
        web: false,
    }
}

pub(super) fn turn(root: &Path, permissions: ToolPermissions) -> (DelegatingTurn, DelegatedWork) {
    let overlay = Arc::new(WorkspaceRepository::new(Arc::new(
        WorkingTreeRepository::new(root.to_path_buf()),
    )));
    let delegated = DelegatedWork::default();
    (
        DelegatingTurn {
            root: root.to_path_buf(),
            permissions,
            profile: Some("build".into()),
            model: None,
            model_profile: None,
            local_model: false,
            overlay,
            delegated: delegated.clone(),
            progress: ProgressSink::default(),
            session: CONVERSATION.into(),
        },
        delegated,
    )
}

/// The conversation every test turn belongs to.
const CONVERSATION: &str = "conversation-1";

fn harness_with(
    readings: Vec<TaskReading>,
    history: impl Fn(TaskId) -> Vec<(Event, Option<String>)> + Send + Sync + 'static,
    limits: WaitLimits,
) -> Harness {
    let repository = tempfile::tempdir().unwrap();
    // WHY a file: most delegations change existing code, and one whose every
    // target is new is treated differently (I-083 S6).
    std::fs::create_dir_all(repository.path().join("src")).unwrap();
    std::fs::write(repository.path().join("src/lib.rs"), "pub fn f() {}\n").unwrap();
    let (runtime, events) = fake_runtime(readings, history);
    let pipeline = CodingTaskPipeline {
        limits,
        // WHY none by default: a scripted failure must not wait out real
        // cooldowns; the resuming tests set their own.
        provider_cooldowns: Vec::new(),
        // WHY off: this checks what runs once a delegation is accepted;
        // the guard that refuses one (I-087 S3) has tests of its own.
        guard: false,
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

/// A harness whose delegation streams progress into a fresh channel.
///
/// Production wires the turn's event channel here in `run_turn`; tests set it
/// directly. The sender is returned too, so a test can saturate the channel
/// first and prove a full channel only drops lines, never the delegation.
async fn harness_with_sink(
    readings: Vec<TaskReading>,
    history: impl Fn(TaskId) -> Vec<(Event, Option<String>)> + Send + Sync + 'static,
    retention: usize,
    capacity: usize,
) -> (Harness, mpsc::Sender<ChatEvent>, mpsc::Receiver<ChatEvent>) {
    let repository = tempfile::tempdir().unwrap();
    let (runtime, events) = fake_runtime_with_retention(retention, readings, history);
    let pipeline = CodingTaskPipeline {
        limits: fast(),
        provider_cooldowns: Vec::new(),
        // WHY off: this checks what runs once a delegation is accepted;
        // the guard that refuses one (I-087 S3) has tests of its own.
        guard: false,
        ..CodingTaskPipeline::with_runtime(runtime.clone(), events, repository.path().to_path_buf())
    };
    let (delegating, delegated) = turn(repository.path(), delegating_grant());
    let (sender, receiver) = mpsc::channel(capacity);
    delegating.progress.set(sender.clone()).await;
    let overlay = delegating.overlay.clone();
    let tool = pipeline
        .tool_for_turn(delegating)
        .expect("a writing, executing turn at the repository root delegates");
    (
        Harness {
            _repository: repository,
            runtime,
            overlay,
            delegated,
            tool,
        },
        sender,
        receiver,
    )
}

/// Every progress line still waiting, asserting nothing else streams here.
fn drain_progress(receiver: &mut mpsc::Receiver<ChatEvent>) -> Vec<(TaskId, String)> {
    let mut lines = Vec::new();
    while let Ok(event) = receiver.try_recv() {
        let ChatEvent::ToolProgress { task_id, text, .. } = event else {
            panic!("only delegation progress streams here: {event:?}");
        };
        lines.push((task_id, text));
    }
    lines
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

/// I-083 R4: a model delegated a new project as target `jump` while its
/// description named `jump/Cargo.toml`, so every write was refused until
/// the budget ran out. Such a target is a directory; one the description
/// names only as itself stays a file.
#[tokio::test]
async fn a_new_target_whose_description_names_files_under_it_is_a_directory() {
    for (description, granted) in [
        (
            "Create the Rust CLI jump: write jump/Cargo.toml and jump/src/main.rs.",
            "jump/",
        ),
        (
            "Write the shell script jump that cds to a bookmark.",
            "jump",
        ),
    ] {
        let harness = harness(vec![reading(TaskState::Merged)], |task_id| {
            vec![(Event::TaskCompleted(task_id, Ok(())), None)]
        });

        harness
            .tool
            .call(json!({ "description": description, "targets": ["jump"] }))
            .await;

        let submitted = harness.runtime.submitted.lock().unwrap();
        let targets: Vec<_> = submitted[0]
            .context_refs
            .iter()
            .map(|context| context.id.as_str())
            .collect();
        assert_eq!(targets, [granted], "{description}");
    }
}

/// WHY (I-083 F34, the user's choice of 2026-12-03): live, a task whose
/// only target was a new `Cargo.toml` failed every check ("can't find bin")
/// because its worker could not write the crate's entry file. A manifest
/// with no entry file on disk or among the targets brings one; the harness
/// root already has `src/lib.rs`, so its own manifest brings none.
#[tokio::test]
async fn a_manifest_without_an_entry_file_brings_one_as_a_target() {
    for (description, given, granted) in [
        (
            "Create the CLI tool.",
            vec!["tool/Cargo.toml"],
            vec!["tool/Cargo.toml", "tool/src/main.rs"],
        ),
        (
            "Create the library: tool/Cargo.toml and tool/src/lib.rs.",
            vec!["tool/Cargo.toml"],
            vec!["tool/Cargo.toml", "tool/src/lib.rs"],
        ),
        ("Add a dependency.", vec!["Cargo.toml"], vec!["Cargo.toml"]),
        (
            "Create the CLI tool.",
            vec!["tool/Cargo.toml", "tool/src/"],
            vec!["tool/Cargo.toml", "tool/src/"],
        ),
        (
            "Create the CLI tool.",
            vec!["tool/Cargo.toml", "tool/src/main.rs"],
            vec!["tool/Cargo.toml", "tool/src/main.rs"],
        ),
    ] {
        let harness = harness(vec![reading(TaskState::Merged)], |task_id| {
            vec![(Event::TaskCompleted(task_id, Ok(())), None)]
        });

        harness
            .tool
            .call(json!({ "description": description, "targets": given }))
            .await;

        let submitted = harness.runtime.submitted.lock().unwrap();
        let targets: Vec<_> = submitted[0]
            .context_refs
            .iter()
            .map(|context| context.id.as_str())
            .collect();
        assert_eq!(targets, granted, "{given:?}: {description}");
    }
}

/// I-083 S6: on a delegation whose every target is new, the chat model
/// named tests (`test: qol::tests::…`) the worker never wrote, and each
/// attempt failed Criteria; such a criterion is kept as prose there. A
/// delegation that changes existing code keeps it checkable.
#[tokio::test]
async fn a_test_criterion_for_code_that_does_not_exist_yet_is_prose() {
    let harness = harness(vec![reading(TaskState::Merged)], |task_id| {
        vec![(Event::TaskCompleted(task_id, Ok(())), None)]
    });

    harness
        .tool
        .call(json!({
            "description": "create the qol crate",
            "targets": ["qol/Cargo.toml", "qol/src/main.rs"],
            "acceptance_criteria": ["test: qol::tests::adds", "file: qol/Cargo.toml"],
        }))
        .await;

    let submitted = harness.runtime.submitted.lock().unwrap();
    let criteria = &submitted[0].brief.acceptance_criteria;
    assert_eq!(
        criteria[1], "file: qol/Cargo.toml",
        "other forms stay checkable"
    );
    assert!(
        koteli_core::criteria::parse(&criteria[0]).is_none(),
        "a test of new code is not checked: {criteria:?}"
    );
    assert!(criteria[0].contains("qol::tests::adds"), "{criteria:?}");
}

#[tokio::test]
async fn a_delegated_task_belongs_to_the_turns_conversation() {
    let harness = harness(vec![reading(TaskState::Merged)], |task_id| {
        vec![(Event::TaskCompleted(task_id, Ok(())), None)]
    });

    harness.tool.call(call_args(json!(["src/lib.rs"]))).await;

    let submitted = harness.runtime.submitted.lock().unwrap();
    assert_eq!(submitted.len(), 1);
    assert_eq!(submitted[0].session.as_deref(), Some(CONVERSATION));
    assert_eq!(submitted[0].parent, None, "a delegated task is a root task");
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
                        duration_ms: None,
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
    assert!(
        text.contains("merged: its change is applied to the working tree"),
        "{text}"
    );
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

/// WHY (I-083 F35): live, an attempt stopped by its token budget reported
/// "0 tokens": its worker never completes, so no `AIThinkCompleted` carries
/// what it spent, but the budget error does.
#[tokio::test]
async fn a_task_stopped_by_its_token_budget_reports_what_it_spent() {
    let harness = harness(vec![reading(TaskState::Failed)], |task_id| {
        vec![
            (
                Event::AgentNodeThinking {
                    id: AgentId::new(),
                    task_id,
                    step: "plan".into(),
                },
                None,
            ),
            (
                Event::TaskFailed(
                    task_id,
                    SystemError::Task(TaskError::BudgetExceeded {
                        kind: koteli_shared::error::BudgetKind::Tokens,
                        limit: 600_000,
                        actual: 606_672,
                    }),
                ),
                None,
            ),
        ]
    });

    let result = harness.tool.call(call_args(json!(["src/lib.rs"]))).await;

    let ToolResult::Error(text) = result else {
        panic!("a failed task is an error: {result:?}");
    };
    assert!(
        text.contains("Usage: 1 model turn, 0 tool calls, 606672 tokens"),
        "{text}"
    );
}

#[tokio::test]
async fn a_task_stopped_by_its_time_limit_adds_no_tokens() {
    let harness = harness(vec![reading(TaskState::Failed)], |task_id| {
        vec![(
            Event::TaskFailed(
                task_id,
                SystemError::Task(TaskError::BudgetExceeded {
                    kind: koteli_shared::error::BudgetKind::Duration,
                    limit: 600,
                    actual: 601,
                }),
            ),
            None,
        )]
    });

    let result = harness.tool.call(call_args(json!(["src/lib.rs"]))).await;

    let ToolResult::Error(text) = result else {
        panic!("a failed task is an error: {result:?}");
    };
    assert!(!text.contains("Usage:"), "seconds are no tokens: {text}");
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
    assert!(text.contains("Nothing was applied."), "{text}");
    assert!(!harness.delegated.committed());
}

#[tokio::test]
async fn a_provider_outage_reads_as_resumable_not_as_a_bad_change() {
    let unavailable = harness(vec![reading(TaskState::Failed)], |task_id| {
        vec![(
            Event::TaskFailed(
                task_id,
                SystemError::LLM(koteli_shared::error::LLMError::provider_error(
                    "inferx",
                    koteli_shared::error::ProviderErrorKind::RateLimit,
                    Some(429),
                    None,
                    "all replicas at capacity",
                )),
            ),
            None,
        )]
    });

    let ToolResult::Error(text) = unavailable
        .tool
        .call(call_args(json!(["src/lib.rs"])))
        .await
    else {
        panic!("a failed task is an error");
    };
    assert!(text.contains("model provider was unavailable"), "{text}");
    assert!(text.contains("koteli-cli task retry task-"), "{text}");

    // Any other failure says nothing about resuming.
    let other = harness(vec![reading(TaskState::Failed)], |task_id| {
        vec![(
            Event::TaskFailed(
                task_id,
                SystemError::Task(TaskError::Timeout(std::time::Duration::from_secs(1))),
            ),
            None,
        )]
    });
    let ToolResult::Error(text) = other.tool.call(call_args(json!(["src/lib.rs"]))).await else {
        panic!("a failed task is an error");
    };
    assert!(!text.contains("model provider was unavailable"), "{text}");
}

/// A harness that resumes provider failures after `cooldowns` zero waits.
fn resuming_harness(
    readings: Vec<TaskReading>,
    history: impl Fn(TaskId) -> Vec<(Event, Option<String>)> + Send + Sync + 'static,
    cooldowns: usize,
) -> Harness {
    let repository = tempfile::tempdir().unwrap();
    let (runtime, events) = fake_runtime(readings, history);
    let pipeline = CodingTaskPipeline {
        limits: fast(),
        provider_cooldowns: vec![Duration::ZERO; cooldowns],
        // WHY off: this checks what runs once a delegation is accepted;
        // the guard that refuses one (I-087 S3) has tests of its own.
        guard: false,
        ..CodingTaskPipeline::with_runtime(runtime.clone(), events, repository.path().to_path_buf())
    };
    let (delegating, delegated) = turn(repository.path(), delegating_grant());
    let overlay = delegating.overlay.clone();
    let tool = pipeline.tool_for_turn(delegating).unwrap();
    Harness {
        _repository: repository,
        runtime,
        overlay,
        delegated,
        tool,
    }
}

fn rate_limited(task_id: TaskId) -> Vec<(Event, Option<String>)> {
    vec![(
        Event::TaskFailed(
            task_id,
            SystemError::LLM(koteli_shared::error::LLMError::provider_error(
                "inferx",
                koteli_shared::error::ProviderErrorKind::RateLimit,
                Some(429),
                None,
                "all replicas at capacity",
            )),
        ),
        None,
    )]
}

#[tokio::test]
async fn a_provider_failure_is_resumed_by_the_delegation_itself() {
    let first = Arc::new(Mutex::new(None::<TaskId>));
    let seen = first.clone();
    let harness = resuming_harness(
        // Each attempt reads twice: the poll that sees it end, and a re-read.
        vec![
            reading(TaskState::Failed),
            reading(TaskState::Failed),
            reading(TaskState::Merged),
        ],
        move |task_id| {
            // Only the first attempt meets the outage.
            if *seen.lock().unwrap().get_or_insert(task_id) == task_id {
                rate_limited(task_id)
            } else {
                Vec::new()
            }
        },
        1,
    );

    let result = harness.tool.call(call_args(json!(["src/lib.rs"]))).await;

    let ToolResult::Text(text) = result else {
        panic!("the resumed attempt merged: {result:?}");
    };
    let submitted = harness.runtime.submitted.lock().unwrap();
    assert_eq!(submitted.len(), 2);
    assert_ne!(submitted[0].id, submitted[1].id);
    assert_eq!(submitted[0].description, submitted[1].description);
    assert_eq!(submitted[0].brief, submitted[1].brief);
    let first = first.lock().unwrap().unwrap();
    assert!(
        text.contains(&format!(
            "Resumed by the system after the model provider was unavailable once: {first} → {}",
            submitted[1].id
        )),
        "{text}"
    );
    assert!(
        text.starts_with(&format!("Coding task {} merged", submitted[1].id)),
        "{text}"
    );
}

#[tokio::test]
async fn an_outage_that_outlasts_the_cooldowns_fails_the_delegation() {
    let harness = resuming_harness(vec![reading(TaskState::Failed)], rate_limited, 2);

    let ToolResult::Error(text) = harness.tool.call(call_args(json!(["src/lib.rs"]))).await else {
        panic!("every attempt failed");
    };

    assert_eq!(harness.runtime.submitted.lock().unwrap().len(), 3);
    assert!(text.contains("unavailable 2 times"), "{text}");
    assert!(
        text.contains("The model provider was unavailable"),
        "{text}"
    );
}

#[tokio::test]
async fn only_a_provider_failure_is_resumed() {
    let harness = resuming_harness(
        vec![reading(TaskState::Failed)],
        |task_id| {
            vec![(
                Event::TaskFailed(
                    task_id,
                    SystemError::Task(TaskError::Timeout(std::time::Duration::from_secs(1))),
                ),
                None,
            )]
        },
        3,
    );

    let ToolResult::Error(text) = harness.tool.call(call_args(json!(["src/lib.rs"]))).await else {
        panic!("the task failed");
    };

    assert_eq!(harness.runtime.submitted.lock().unwrap().len(), 1);
    assert!(!text.contains("Resumed by the system"), "{text}");
}

/// I-012 S3: a coordinator's steps staged their changes, so its own checks
/// ran on them together and count, though its steps covered its targets.
#[tokio::test]
async fn a_coordinator_whose_steps_staged_answers_for_its_own_checks() {
    let staged = |id, target: &str| ChildReading {
        id,
        targets: vec![target.into()],
        state: TaskState::Merged,
        checks: vec![
            check("TypeCheck", ValidationStatus::Passed, None),
            check(
                koteli_core::staging::STAGED_CHECK,
                ValidationStatus::Passed,
                Some("staged in the parent task's work"),
            ),
        ],
    };
    let running = TaskReading {
        stopped: None,
        state: TaskState::Running,
        agents: vec![AgentId::new()],
        children: Vec::new(),
        checks: Vec::new(),
    };
    let finished = TaskReading {
        stopped: None,
        state: TaskState::Failed,
        agents: Vec::new(),
        children: vec![
            staged(TaskId::new(), "src/a.rs"),
            staged(TaskId::new(), "src/b.rs"),
        ],
        checks: vec![check(
            "TypeCheck",
            ValidationStatus::Failed,
            Some("a and b disagree"),
        )],
    };
    let harness = harness(vec![running, finished], move |task_id| {
        vec![(
            Event::TaskFailed(
                task_id,
                SystemError::Task(TaskError::ValidationFailed {
                    reasons: vec!["TypeCheck: a and b disagree".into()],
                    is_fatal: true,
                }),
            ),
            None,
        )]
    });

    let result = harness
        .tool
        .call(call_args(json!(["src/a.rs", "src/b.rs"])))
        .await;

    let ToolResult::Error(text) = result else {
        panic!("a failed task is an error: {result:?}");
    };
    assert!(
        text.contains("Verification (by the system): FAILED (failed: TypeCheck)"),
        "{text}"
    );
    assert!(
        text.contains("[src/a.rs, src/b.rs] `TypeCheck` failed (a and b disagree)"),
        "{text}"
    );
}

/// I-012: an implementer's sub-task staged its change in the implementer's
/// work, so when the implementer fails nothing of it landed.
#[tokio::test]
async fn a_failed_task_whose_merged_sub_task_was_staged_says_nothing_landed() {
    let staged = TaskId::new();
    let running = TaskReading {
        stopped: None,
        state: TaskState::Running,
        agents: vec![AgentId::new()],
        children: Vec::new(),
        checks: Vec::new(),
    };
    let finished = TaskReading {
        stopped: None,
        state: TaskState::Failed,
        agents: Vec::new(),
        children: vec![ChildReading {
            id: staged,
            targets: vec!["src/a.rs".into()],
            state: TaskState::Merged,
            checks: vec![
                check("TypeCheck", ValidationStatus::Passed, None),
                check(
                    koteli_core::staging::STAGED_CHECK,
                    ValidationStatus::Passed,
                    Some("staged in the parent task's work"),
                ),
            ],
        }],
        checks: vec![check(
            "TypeCheck",
            ValidationStatus::Failed,
            Some("b: type error"),
        )],
    };
    let harness = harness(vec![running, finished], move |task_id| {
        vec![(
            Event::TaskFailed(
                task_id,
                SystemError::Task(TaskError::ValidationFailed {
                    reasons: vec!["b: type error".into()],
                    is_fatal: true,
                }),
            ),
            None,
        )]
    });

    let result = harness
        .tool
        .call(call_args(json!(["src/a.rs", "src/b.rs"])))
        .await;

    let ToolResult::Error(text) = result else {
        panic!("a failed task is an error: {result:?}");
    };
    assert!(!text.contains("Applied by sub-tasks"), "{text}");
    assert!(
        text.contains(
            "Sub-tasks' changes were staged in this task's work and discarded with it, \
             so nothing was applied."
        ),
        "{text}"
    );
}

#[tokio::test]
async fn a_failed_split_task_names_the_sub_tasks_that_merged_with_all_their_targets() {
    let (merged, failed) = (TaskId::new(), TaskId::new());
    let coordinator = AgentId::new();
    let running = TaskReading {
        stopped: None,
        state: TaskState::Running,
        agents: vec![coordinator],
        children: Vec::new(),
        checks: Vec::new(),
    };
    let finished = TaskReading {
        stopped: None,
        state: TaskState::Failed,
        agents: Vec::new(),
        children: vec![
            ChildReading {
                id: merged,
                targets: vec!["src/a.rs".into(), "src/c.rs".into()],
                state: TaskState::Merged,
                checks: vec![check("TypeCheck", ValidationStatus::Passed, None)],
            },
            ChildReading {
                id: failed,
                targets: vec!["src/b.rs".into()],
                state: TaskState::Failed,
                checks: vec![check(
                    "Tests",
                    ValidationStatus::Failed,
                    Some("b: tests failed"),
                )],
            },
        ],
        checks: Vec::new(),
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
        .call(call_args(json!(["src/a.rs", "src/b.rs", "src/c.rs"])))
        .await;

    let ToolResult::Error(text) = result else {
        panic!("a partly failed task is an error: {result:?}");
    };
    assert!(text.contains("src/a.rs, src/c.rs merged"), "{text}");
    assert!(text.contains("src/b.rs failed: "), "{text}");
    assert!(text.contains("b: tests failed"), "{text}");
    assert!(
        text.contains(
            "Applied by sub-tasks: src/a.rs, src/c.rs; nothing else of this task landed."
        ),
        "a failed task names the files its sub-tasks committed: {text}"
    );
    assert!(text.contains("[src/a.rs, src/c.rs] wrote a"), "{text}");
    assert!(
        text.contains(
            "Checks (run by the system): [src/a.rs, src/c.rs] `TypeCheck` passed; \
             [src/b.rs] `Tests` failed (b: tests failed)"
        ),
        "{text}"
    );
    assert!(
        text.contains("Verification (by the system): FAILED (failed: Tests)"),
        "a split task is as verified as its weakest sub-task: {text}"
    );
    assert!(
        harness.delegated.committed(),
        "a merged sub-task committed work"
    );
}

#[tokio::test]
async fn a_re_planned_task_reads_merged_with_its_superseded_sub_tasks_marked() {
    let (failed, cancelled, joined, other) =
        (TaskId::new(), TaskId::new(), TaskId::new(), TaskId::new());
    let coordinator = AgentId::new();
    let running = TaskReading {
        stopped: None,
        state: TaskState::Running,
        agents: vec![coordinator],
        children: Vec::new(),
        checks: Vec::new(),
    };
    let passed = vec![check("TypeCheck", ValidationStatus::Passed, None)];
    let finished = TaskReading {
        stopped: None,
        state: TaskState::Merged,
        agents: Vec::new(),
        children: vec![
            ChildReading {
                id: failed,
                targets: vec!["src/a.rs".into()],
                state: TaskState::Failed,
                checks: vec![check(
                    "TypeCheck",
                    ValidationStatus::Failed,
                    Some(" --> src/b.rs:3:5"),
                )],
            },
            ChildReading {
                id: joined,
                targets: vec!["src/a.rs".into(), "src/b.rs".into()],
                state: TaskState::Merged,
                checks: passed.clone(),
            },
            ChildReading {
                id: cancelled,
                targets: vec!["src/b.rs".into()],
                state: TaskState::Cancelled,
                checks: Vec::new(),
            },
            ChildReading {
                id: other,
                targets: vec!["src/c.rs".into()],
                state: TaskState::Merged,
                checks: passed,
            },
        ],
        checks: Vec::new(),
    };
    let harness = harness(vec![running, finished], move |task_id| {
        vec![
            (
                Event::TaskFailed(
                    failed,
                    SystemError::Task(TaskError::ValidationFailed {
                        reasons: vec!["TypeCheck: --> src/b.rs:3:5".into()],
                        is_fatal: true,
                    }),
                ),
                None,
            ),
            (Event::TaskCompleted(task_id, Ok(())), None),
        ]
    });

    let result = harness
        .tool
        .call(call_args(json!(["src/a.rs", "src/b.rs", "src/c.rs"])))
        .await;

    let ToolResult::Text(text) = result else {
        panic!("the re-planned task merged: {result:?}");
    };
    assert!(
        text.contains("merged: its change is applied to the working tree (verification VERIFIED)"),
        "the superseded failure does not weaken the outcome: {text}"
    );
    assert!(
        text.contains("src/a.rs superseded by a re-planned sub-task (it failed): "),
        "{text}"
    );
    assert!(
        text.contains("src/b.rs superseded by a re-planned sub-task (it was cancelled)"),
        "{text}"
    );
    assert!(text.contains("src/a.rs, src/b.rs merged"), "{text}");
    assert!(
        text.contains(
            "Plan re-evaluated by the system: a sub-task's failed checks named another \
             sub-task's file, so [src/a.rs, src/b.rs] ran as one sub-task."
        ),
        "{text}"
    );
    assert!(
        !text.contains("[src/a.rs] `TypeCheck` failed"),
        "a superseded sub-task's checks are not the outcome's: {text}"
    );
}

#[tokio::test]
async fn a_merged_report_says_which_checks_ran_and_which_were_skipped() {
    let merged = TaskReading {
        stopped: None,
        checks: vec![
            check("UTF-8", ValidationStatus::Passed, None),
            check(
                "TypeCheck",
                ValidationStatus::Skipped,
                Some("no Cargo.toml: not a Rust workspace"),
            ),
        ],
        ..reading(TaskState::Merged)
    };
    let harness = harness(vec![merged], |_| Vec::new());

    let result = harness.tool.call(call_args(json!(["notes.md"]))).await;

    let ToolResult::Text(text) = result else {
        panic!("a merged task is a success: {result:?}");
    };
    assert!(
        text.contains(
            "Checks (run by the system): `UTF-8` passed, `TypeCheck` skipped (no Cargo.toml: \
             not a Rust workspace)"
        ),
        "{text}"
    );
    assert!(
        text.contains("merged: its change is applied to the working tree (verification PARTIAL)."),
        "{text}"
    );
    assert!(
        text.contains("Verification (by the system): PARTIAL (skipped: TypeCheck)"),
        "{text}"
    );
    assert!(
        !text.contains("High-risk") && !text.contains("acceptance criteria"),
        "a low-risk task without criteria earns no notes: {text}"
    );
}

#[tokio::test]
async fn an_implementer_that_handed_files_off_answers_for_its_own_checks_too() {
    let child = TaskId::new();
    let merged = TaskReading {
        stopped: None,
        children: vec![ChildReading {
            id: child,
            targets: vec!["src/parser.rs".into()],
            state: TaskState::Merged,
            checks: vec![check("TypeCheck", ValidationStatus::Passed, None)],
        }],
        checks: vec![check(
            "Tests",
            ValidationStatus::Skipped,
            Some("no Cargo.toml"),
        )],
        ..reading(TaskState::Merged)
    };
    let harness = harness(vec![merged], |_| Vec::new());

    let result = harness.tool.call(call_args(json!(["src/"]))).await;

    let ToolResult::Text(text) = result else {
        panic!("a merged task is a success: {result:?}");
    };
    assert!(
        text.contains("(verification PARTIAL)."),
        "the parent's own skipped check counts beside its sub-task's: {text}"
    );
    assert!(
        text.contains(
            "Checks (run by the system): [src/] `Tests` skipped (no Cargo.toml); \
             [src/parser.rs] `TypeCheck` passed"
        ),
        "{text}"
    );
}

#[tokio::test]
async fn a_failed_task_whose_sub_tasks_merged_nothing_says_nothing_landed() {
    let finished = TaskReading {
        stopped: None,
        children: vec![ChildReading {
            id: TaskId::new(),
            targets: vec!["src/a.rs".into()],
            state: TaskState::Cancelled,
            checks: Vec::new(),
        }],
        ..reading(TaskState::Failed)
    };
    let harness = harness(vec![finished], |_| Vec::new());

    let result = harness.tool.call(call_args(json!(["src/a.rs"]))).await;

    let ToolResult::Error(text) = result else {
        panic!("a failed task is an error: {result:?}");
    };
    assert!(
        text.contains("No sub-task merged, so nothing was applied."),
        "{text}"
    );
}

#[tokio::test]
async fn a_task_whose_every_check_passed_is_verified() {
    let merged = TaskReading {
        stopped: None,
        checks: vec![
            check("TypeCheck", ValidationStatus::Passed, None),
            check("Tests", ValidationStatus::Passed, None),
        ],
        ..reading(TaskState::Merged)
    };
    let harness = harness(vec![merged], |_| Vec::new());

    let result = harness.tool.call(call_args(json!(["src/lib.rs"]))).await;

    let ToolResult::Text(text) = result else {
        panic!("a merged task is a success: {result:?}");
    };
    assert!(text.contains("(verification VERIFIED)."), "{text}");
    assert!(
        text.contains("Verification (by the system): VERIFIED\n"),
        "{text}"
    );
}

#[tokio::test]
async fn only_a_merge_whose_tests_ran_says_not_to_re_run_them() {
    const NO_RERUN: &str = "do not re-run the build or tests";
    let report = |checks: Vec<ValidationResult>, state| async move {
        let harness = harness(
            vec![TaskReading {
                stopped: None,
                checks,
                ..reading(state)
            }],
            |_| Vec::new(),
        );
        match harness.tool.call(call_args(json!(["src/lib.rs"]))).await {
            ToolResult::Text(text) | ToolResult::Error(text) => text,
        }
    };

    let tested = report(
        vec![
            check("TypeCheck", ValidationStatus::Passed, None),
            check("Tests", ValidationStatus::Passed, None),
        ],
        TaskState::Merged,
    )
    .await;
    assert!(tested.contains(NO_RERUN), "{tested}");

    // Merged on content checks alone: the project was never built.
    let untested = report(
        vec![
            check("UTF-8", ValidationStatus::Passed, None),
            check("Tests", ValidationStatus::Skipped, Some("no Cargo.toml")),
        ],
        TaskState::Merged,
    )
    .await;
    assert!(!untested.contains(NO_RERUN), "{untested}");

    let failed = report(
        vec![check("Tests", ValidationStatus::Failed, Some("boom"))],
        TaskState::Failed,
    )
    .await;
    assert!(!failed.contains(NO_RERUN), "{failed}");
}

#[tokio::test]
async fn a_task_without_recorded_checks_has_no_checks_line() {
    let harness = harness(vec![reading(TaskState::Merged)], |_| Vec::new());

    let result = harness.tool.call(call_args(json!(["src/lib.rs"]))).await;

    let ToolResult::Text(text) = result else {
        panic!("a merged task is a success: {result:?}");
    };
    assert!(!text.contains("Checks"), "{text}");
    assert!(
        text.contains("Verification (by the system): UNVERIFIED"),
        "no recorded check verifies nothing: {text}"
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
async fn a_high_risk_task_without_acceptance_criteria_is_refused_before_submission() {
    let harness = harness(vec![reading(TaskState::Merged)], |_| Vec::new());

    for targets in [json!(["src/auth/session.rs"]), json!(["db/migrations/"])] {
        let result = harness.tool.call(call_args(targets.clone())).await;
        let ToolResult::Error(text) = result else {
            panic!("{targets} is high risk: {result:?}");
        };
        assert!(text.contains("high-risk"), "{text}");
        assert!(text.contains("acceptance_criteria"), "{text}");
    }
    assert!(submitted_ids(&harness.runtime).is_empty());
}

#[tokio::test]
async fn a_high_risk_task_with_acceptance_criteria_carries_them_and_reports_its_risk() {
    let harness = harness(vec![reading(TaskState::Merged)], |task_id| {
        vec![(Event::TaskCompleted(task_id, Ok(())), None)]
    });

    let result = harness
        .tool
        .call(json!({
            "description": "expire sessions after an hour",
            "targets": ["src/auth/session.rs"],
            "acceptance_criteria": ["a session older than an hour is rejected"],
            "constraints": ["keep the cookie name"]
        }))
        .await;

    let ToolResult::Text(text) = result else {
        panic!("criteria were given: {result:?}");
    };
    assert!(
        text.contains("Risk: high (security-sensitive: src/auth/session.rs)"),
        "{text}"
    );
    assert!(
        text.contains("High-risk change merged without full verification (UNVERIFIED)"),
        "a high-risk merge below VERIFIED says so: {text}"
    );
    assert!(
        text.contains("The acceptance criteria were not checked by the system"),
        "{text}"
    );
    let submitted = harness.runtime.submitted.lock().unwrap();
    assert_eq!(
        submitted[0].brief.acceptance_criteria,
        ["a session older than an hour is rejected"]
    );
    assert_eq!(submitted[0].brief.constraints, ["keep the cookie name"]);
    assert_eq!(
        submitted[0].brief.risk.level,
        koteli_shared::task::RiskLevel::High
    );
}

#[tokio::test]
async fn a_reviewed_high_risk_merge_says_the_review_is_no_verification() {
    let merged = TaskReading {
        stopped: None,
        checks: vec![
            check("TypeCheck", ValidationStatus::Passed, None),
            check(
                koteli_core::review::REVIEW_CHECK,
                ValidationStatus::Passed,
                Some("1 of 1 criteria met"),
            ),
            check(
                koteli_core::claims::CLAIMS_CHECK,
                ValidationStatus::Passed,
                Some("1. reviewed: a session older than an hour is rejected"),
            ),
        ],
        ..reading(TaskState::Merged)
    };
    let harness = harness(vec![merged], |task_id| {
        vec![(Event::TaskCompleted(task_id, Ok(())), None)]
    });

    let result = harness
        .tool
        .call(json!({
            "description": "expire sessions after an hour",
            "targets": ["src/auth/session.rs"],
            "acceptance_criteria": ["a session older than an hour is rejected"]
        }))
        .await;

    let ToolResult::Text(text) = result else {
        panic!("the reviewed change merged: {result:?}");
    };
    assert!(
        text.contains("(verification VERIFIED)"),
        "the review neither raised nor lowered it: {text}"
    );
    assert!(
        text.contains(
            "`Review` passed (independent model review, not verification: 1 of 1 criteria met)"
        ),
        "{text}"
    );
    assert!(
        text.contains("reviewed by an independent model, which is not verification"),
        "{text}"
    );
    assert!(
        text.contains(
            "Claims per acceptance criterion (proven only by a check the system ran; reviewed is a model's opinion):\n1. reviewed: a session older than an hour is rejected"
        ),
        "each criterion's claim is listed: {text}"
    );
    assert!(
        !text.contains("`Claims` passed"),
        "a claim is no check: {text}"
    );
}

/// A low-risk delegation whose recorded checks are `checks`, with
/// `criteria`: the report it gets back.
async fn report_with_criteria(checks: Vec<ValidationResult>, criteria: &[&str]) -> String {
    let merged = TaskReading {
        stopped: None,
        checks,
        ..reading(TaskState::Merged)
    };
    let harness = harness(vec![merged], |task_id| {
        vec![(Event::TaskCompleted(task_id, Ok(())), None)]
    });
    let result = harness
        .tool
        .call(json!({
            "description": "double the value",
            "targets": ["src/lib.rs"],
            "acceptance_criteria": criteria
        }))
        .await;
    let ToolResult::Text(text) = result else {
        panic!("the change merged: {result:?}");
    };
    text
}

/// WHY (I-085 S2): `Tests` passes over tests that failed without the
/// change too, and the chat must hear which, not only "passed".
#[tokio::test]
async fn tests_that_passed_over_earlier_failures_name_them_in_the_report() {
    let note = "already failing without this change, so they do not fail it: \
                tests::already_fails (`-p legacy --lib`)";
    let text = report_with_criteria(
        vec![
            check("Tests", ValidationStatus::Passed, Some(note)),
            check("Lint", ValidationStatus::Passed, None),
        ],
        &[],
    )
    .await;
    assert!(
        text.contains("`Tests` passed (already failing without this change")
            && text.contains("tests::already_fails"),
        "{text}"
    );
    // A passed check with no message stays bare.
    assert!(
        text.contains("`Lint` passed") && !text.contains("`Lint` passed ("),
        "{text}"
    );
}

#[tokio::test]
async fn criteria_the_system_checked_and_met_are_reported_as_its_check() {
    let text = report_with_criteria(
        vec![
            check("Tests", ValidationStatus::Passed, None),
            check(
                koteli_core::criteria::CRITERIA_CHECK,
                ValidationStatus::Passed,
                Some("met: `test: tests::doubles`"),
            ),
        ],
        &["test: tests::doubles"],
    )
    .await;
    assert!(text.contains("(verification VERIFIED)"), "{text}");
    assert!(
        text.contains("`Criteria` passed (met: `test: tests::doubles`)"),
        "{text}"
    );
    assert!(
        text.contains("The acceptance criteria were met, as the system checked (`Criteria`)."),
        "{text}"
    );
    assert!(!text.contains("not checked by the system"), "{text}");
}

#[tokio::test]
async fn an_unmet_checked_criterion_and_unchecked_prose_are_both_reported() {
    let text = report_with_criteria(
        vec![
            check("Tests", ValidationStatus::Passed, None),
            check(
                koteli_core::criteria::CRITERIA_CHECK,
                ValidationStatus::Failed,
                Some("unmet: `test: halves` (no test is named `halves`)"),
            ),
        ],
        &["test: halves", "the value doubles"],
    )
    .await;
    assert!(
        text.contains(
            "1 of 2 acceptance criteria were checked by the system, and not all were met \
             (`Criteria` failed); the others were not checked by the system"
        ),
        "{text}"
    );
    assert!(text.contains("no test is named `halves`"), "{text}");
}

#[tokio::test]
async fn a_contested_finding_is_quoted_with_both_sides() {
    let contested = "criterion contested: a session older than an hour is rejected — reviewer \
        src/auth/session.rs: `pub const TTL: u64 = 7200;` (two hours, not one); implementer \
        src/auth/session.rs: `pub const TTL: u64 = 7200;` (the constant is in half-seconds); \
        a human decides";
    let merged = TaskReading {
        stopped: None,
        checks: vec![
            check("TypeCheck", ValidationStatus::Passed, None),
            check(
                koteli_core::dispute::DISPUTE_CHECK,
                ValidationStatus::Skipped,
                Some(contested),
            ),
        ],
        ..reading(TaskState::Merged)
    };
    let harness = harness(vec![merged], |task_id| {
        vec![(Event::TaskCompleted(task_id, Ok(())), None)]
    });

    let result = harness
        .tool
        .call(json!({
            "description": "expire sessions after an hour",
            "targets": ["src/auth/session.rs"],
            "acceptance_criteria": ["a session older than an hour is rejected"]
        }))
        .await;

    let ToolResult::Text(text) = result else {
        panic!("the approved change merged: {result:?}");
    };
    assert!(
        text.contains(&format!("`ReviewDispute` skipped ({contested})")),
        "the implementer's side is not cut off: {text}"
    );
    assert!(
        text.contains("(verification CONFLICT)"),
        "a contest is contradicting evidence, not a partial check: {text}"
    );
}

#[tokio::test]
async fn a_low_risk_report_has_no_risk_line() {
    let harness = harness(vec![reading(TaskState::Merged)], |task_id| {
        vec![(Event::TaskCompleted(task_id, Ok(())), None)]
    });

    let result = harness.tool.call(call_args(json!(["src/lib.rs"]))).await;

    let ToolResult::Text(text) = result else {
        panic!("a merged task is a success: {result:?}");
    };
    assert!(!text.contains("Risk:"), "{text}");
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
    assert!(text.contains("Nothing was applied."), "{text}");
    assert_eq!(
        *harness.runtime.cancelled.lock().unwrap(),
        submitted_ids(&harness.runtime)
    );
    assert!(!harness.delegated.committed());
}

/// A task the runtime suspended for an unavailable provider waits off the
/// deadline, so the delegation does not cancel it (ADR-0017 Decision 4).
#[tokio::test]
async fn a_suspended_task_outlasts_the_deadline_and_is_not_cancelled() {
    let mut readings: Vec<TaskReading> = std::iter::repeat_with(|| reading(TaskState::Suspended))
        .take(60)
        .collect();
    readings.push(reading(TaskState::Merged));
    let harness = harness_with(
        readings,
        |_| Vec::new(),
        WaitLimits {
            deadline: Duration::from_millis(40),
            poll: Duration::from_millis(2),
        },
    );

    let result = harness.tool.call(call_args(json!(["src/lib.rs"]))).await;

    let (ToolResult::Text(text) | ToolResult::Error(text)) = &result;
    assert!(!text.contains("so it was cancelled"), "{text}");
    assert!(
        harness.runtime.cancelled.lock().unwrap().is_empty(),
        "{text}"
    );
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
fn a_report_names_targets_as_the_turn_does_and_outside_ones_as_they_are() {
    assert_eq!(in_turn("crate", "crate/src/lib.rs"), "src/lib.rs");
    assert_eq!(in_turn("crate", "crate/"), ".");
    // The mapping itself is `chat_tools::paths`'; a report never drops a
    // sub-task just because it lies outside the turn root.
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
        provider_cooldowns: Vec::new(),
        // WHY off: this checks what runs once a delegation is accepted;
        // the guard that refuses one (I-087 S3) has tests of its own.
        guard: false,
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

/// WHY (I-083 F31, the user's choice of 2026-12-02): live, a whole-crate
/// attempt on LM Studio wrote six files in nine minutes and was discarded at
/// the 600 s limit; a local model is slower and costs nothing per token.
#[tokio::test]
async fn a_turn_on_a_local_provider_delegates_with_the_longer_budget() {
    let repository = tempfile::tempdir().unwrap();
    let (runtime, events) = fake_runtime(vec![reading(TaskState::Merged)], |_| Vec::new());
    let pipeline = CodingTaskPipeline {
        limits: fast(),
        provider_cooldowns: Vec::new(),
        // WHY off: this checks what runs once a delegation is accepted;
        // the guard that refuses one (I-087 S3) has tests of its own.
        guard: false,
        ..CodingTaskPipeline::with_runtime(runtime.clone(), events, repository.path().to_path_buf())
    };
    let (mut delegating, _) = turn(repository.path(), delegating_grant());
    delegating.local_model = true;
    let tool = pipeline.tool_for_turn(delegating).unwrap();

    let result = tool.call(call_args(json!(["README.md"]))).await;

    assert!(matches!(result, ToolResult::Text(_)), "{result:?}");
    let submitted = runtime.submitted.lock().unwrap();
    let task = submitted.first().expect("one task was submitted");
    assert_eq!(task.budget.max_tokens, LOCAL_TASK_MAX_TOKENS);
    assert_eq!(
        task.budget.max_duration_secs,
        LOCAL_TASK_MAX_DURATION.as_secs()
    );
    const { assert!(LOCAL_TASK_MAX_DURATION.as_secs() > TASK_MAX_DURATION.as_secs()) };
    const { assert!(LOCAL_TASK_MAX_TOKENS > TASK_MAX_TOKENS) };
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

/// Delegate a change of `targets` through a real runtime whose workers ask
/// `model`; returns the tool result and whether the delegating turn was told
/// a change was committed.
async fn delegate_through_the_runtime(
    model: Arc<dyn koteli_core::model::SamplingBackend>,
    targets: serde_json::Value,
) -> (ToolResult, bool) {
    let root = tempfile::tempdir().unwrap();
    let repository: Arc<dyn Repository> = Arc::new(InMemoryRepository::new());
    let factory = Arc::new(ApplicationBehaviorFactory::with_profiles_and_context(
        model,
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
        // WHY off: this checks what runs once a delegation is accepted;
        // the guard that refuses one (I-087 S3) has tests of its own.
        guard: false,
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

    let result = tool.call(call_args(targets)).await;

    handle.shutdown().await.unwrap();
    running.await.unwrap();
    (result, delegated.committed())
}

#[tokio::test]
async fn a_delegated_task_runs_through_the_runtime_to_a_merge() {
    let (result, committed) = delegate_through_the_runtime(
        Arc::new(crate::test_support::WritesWhenPushedBack),
        json!(["src/a.rs", "src/b.rs"]),
    )
    .await;

    let ToolResult::Text(text) = result else {
        panic!("both sub-tasks write their targets once pushed back: {result:?}");
    };
    assert!(
        text.contains("merged: its change is applied to the working tree"),
        "{text}"
    );
    assert!(
        text.contains("src/a.rs merged") && text.contains("src/b.rs merged"),
        "{text}"
    );
    assert!(committed);
}

#[tokio::test]
async fn a_delegated_task_whose_worker_writes_no_file_is_not_reported_merged() {
    // The offline model answers in prose every time, the push-back included.
    let (result, committed) =
        delegate_through_the_runtime(Arc::new(OfflineBackend), json!(["src/a.rs"])).await;

    let ToolResult::Error(text) = result else {
        panic!("a task that wrote no file did not merge: {result:?}");
    };
    assert!(
        !text.contains("merged: its change is applied to the working tree"),
        "{text}"
    );
    assert!(
        text.contains("`files_written` failed (no file was written"),
        "{text}"
    );
    assert!(text.contains("Retry exhausted"), "{text}");
    assert!(!committed);
}

#[tokio::test]
async fn a_split_task_does_not_merge_when_a_step_writes_no_file() {
    let (result, committed) =
        delegate_through_the_runtime(Arc::new(OfflineBackend), json!(["src/a.rs", "src/b.rs"]))
            .await;

    let ToolResult::Error(text) = result else {
        panic!("no step wrote a file, so the parent did not merge: {result:?}");
    };
    assert!(
        text.contains("[src/a.rs] `files_written` failed")
            && text.contains("[src/b.rs] `files_written` failed"),
        "{text}"
    );
    assert!(text.contains("nothing was applied"), "{text}");
    assert!(!committed);
}

/// A model that writes as [`crate::test_support::WritesWhenPushedBack`]
/// does, but answers the first push-back naming `src/b.rs` as a provider at
/// capacity would, so that step fails on the provider, once.
struct OutageOnceAtB {
    failed: AtomicBool,
}

#[async_trait]
impl koteli_core::model::SamplingBackend for OutageOnceAtB {
    async fn think(
        &self,
        conversation: koteli_core::model::Conversation,
    ) -> Result<koteli_core::model::Response, koteli_shared::error::LLMError> {
        let pushed_back_at_b = conversation.messages.last().is_some_and(|last| {
            last.content.starts_with("You have not written any file")
                && last.content.contains("(src/b.rs)")
        });
        if pushed_back_at_b && !self.failed.swap(true, Ordering::AcqRel) {
            return Err(koteli_shared::error::LLMError::provider_error(
                "inferx",
                koteli_shared::error::ProviderErrorKind::RateLimit,
                Some(429),
                None,
                "all replicas at capacity",
            ));
        }
        crate::test_support::WritesWhenPushedBack
            .think(conversation)
            .await
    }
}

/// Delegate `targets` through a real runtime that stages sub-tasks' changes,
/// as `kotelid` does, and resumes a provider outage after one zero wait.
/// Returns the tool result, each target's contents (`None` when absent), and
/// the commits the journal holds.
async fn delegate_staged_through_the_runtime(
    model: Arc<dyn koteli_core::model::SamplingBackend>,
    targets: &[&str],
) -> (ToolResult, Vec<Option<String>>, usize) {
    let root = tempfile::tempdir().unwrap();
    let repository: Arc<dyn Repository> = Arc::new(InMemoryRepository::new());
    let staging = Arc::new(koteli_core::staging::StagingRegistry::default());
    let factory = Arc::new(
        ApplicationBehaviorFactory::with_profiles_and_context(
            model,
            repository.clone(),
            "offline".into(),
            "mock".into(),
            None,
            Some(32_000),
            HashMap::new(),
        )
        .with_staging(staging.clone()),
    );
    let bus = Arc::new(EventBus::new());
    let workflow = Arc::new(
        TransactionalWorkflowDriver::new(repository.clone(), Arc::new(BaselineValidationPipeline))
            .with_staging(staging),
    );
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
        provider_cooldowns: vec![Duration::ZERO],
        // WHY off: this checks what runs once a delegation is accepted;
        // the guard that refuses one (I-087 S3) has tests of its own.
        guard: false,
        ..CodingTaskPipeline::new(
            handle.clone(),
            EventService::new(bus.clone()),
            root.path().to_path_buf(),
        )
    };
    let (delegating, _delegated) = turn(root.path(), delegating_grant());
    let tool = pipeline
        .tool_for_turn(DelegatingTurn {
            profile: None,
            ..delegating
        })
        .unwrap();

    let result = tool.call(call_args(json!(targets))).await;

    handle.shutdown().await.unwrap();
    running.await.unwrap();
    let mut files = Vec::new();
    for target in targets {
        files.push(
            repository
                .read_file(Path::new(target))
                .await
                .ok()
                .map(|bytes| String::from_utf8(bytes).unwrap()),
        );
    }
    let replay = bus.replay(bus.oldest_cursor().await).await.unwrap();
    let commits = replay
        .records
        .iter()
        .filter(|record| matches!(record.event, Event::CommitAccepted { .. }))
        .count();
    (result, files, commits)
}

/// I-026: a split task's steps stage their changes, so one an outage failed
/// landed nothing and the delegation resumes it; the resumed attempt lands
/// both files in one commit.
#[tokio::test]
async fn a_split_task_a_provider_outage_failed_is_resumed_and_lands_once() {
    let (result, files, commits) = delegate_staged_through_the_runtime(
        Arc::new(OutageOnceAtB {
            failed: AtomicBool::new(false),
        }),
        &["src/a.rs", "src/b.rs"],
    )
    .await;

    let ToolResult::Text(text) = result else {
        panic!("the resumed split task merged: {result:?}");
    };
    assert!(
        text.contains("Resumed by the system after the model provider was unavailable once: task-"),
        "{text}"
    );
    assert!(
        text.contains("merged: its change is applied to the working tree"),
        "{text}"
    );
    assert!(
        text.contains("src/a.rs merged") && text.contains("src/b.rs merged"),
        "the resumed attempt split again: {text}"
    );
    let written = Some(crate::test_support::WritesWhenPushedBack::CONTENT.to_owned());
    assert_eq!(files, [written.clone(), written]);
    assert_eq!(
        commits, 1,
        "only the resumed attempt committed, once for both files"
    );
}

/// I-026: a step that failed its checks would fail them again, so a split
/// task with one is not resumed, though another of its steps met an outage.
#[tokio::test]
async fn a_split_task_whose_step_failed_its_checks_is_not_resumed() {
    let (outage, checked) = (TaskId::new(), TaskId::new());
    let harness = resuming_harness(
        vec![TaskReading {
            stopped: None,
            children: vec![
                ChildReading {
                    id: outage,
                    targets: vec!["src/a.rs".into()],
                    state: TaskState::Failed,
                    checks: Vec::new(),
                },
                ChildReading {
                    id: checked,
                    targets: vec!["src/b.rs".into()],
                    state: TaskState::RetryExhausted,
                    checks: vec![check(
                        "TypeCheck",
                        ValidationStatus::Failed,
                        Some("mismatched types"),
                    )],
                },
            ],
            ..reading(TaskState::Failed)
        }],
        move |_| {
            let mut history = rate_limited(outage);
            history.push((
                Event::TaskFailed(
                    checked,
                    SystemError::Task(TaskError::RetryExhausted {
                        attempts: 4,
                        last_error: Box::new(SystemError::Task(TaskError::ValidationFailed {
                            reasons: vec!["TypeCheck: mismatched types".into()],
                            is_fatal: false,
                        })),
                    }),
                ),
                None,
            ));
            history
        },
        3,
    );

    let ToolResult::Error(text) = harness
        .tool
        .call(call_args(json!(["src/a.rs", "src/b.rs"])))
        .await
    else {
        panic!("the split task failed");
    };

    assert_eq!(harness.runtime.submitted.lock().unwrap().len(), 1);
    assert!(!text.contains("Resumed by the system"), "{text}");
}

/// I-026: without staging a merged step committed on its own, so its change
/// landed and a resumption would make it again: such a split task is not
/// resumed, though its other step met an outage.
#[tokio::test]
async fn a_split_task_whose_merged_step_committed_is_not_resumed() {
    let outage = TaskId::new();
    let harness = resuming_harness(
        vec![TaskReading {
            stopped: None,
            children: vec![
                ChildReading {
                    id: TaskId::new(),
                    targets: vec!["src/a.rs".into()],
                    state: TaskState::Merged,
                    checks: vec![check("TypeCheck", ValidationStatus::Passed, None)],
                },
                ChildReading {
                    id: outage,
                    targets: vec!["src/b.rs".into()],
                    state: TaskState::Failed,
                    checks: Vec::new(),
                },
            ],
            ..reading(TaskState::Failed)
        }],
        move |_| rate_limited(outage),
        3,
    );

    let ToolResult::Error(text) = harness
        .tool
        .call(call_args(json!(["src/a.rs", "src/b.rs"])))
        .await
    else {
        panic!("the split task failed");
    };

    assert_eq!(harness.runtime.submitted.lock().unwrap().len(), 1);
    assert!(!text.contains("Resumed by the system"), "{text}");
}

/// Delegate a high-risk change through a real runtime whose workflow asks
/// the delegating turn, answering every question with `allow`; returns the
/// tool result and the questions' names.
///
/// What reached the repository is read from the report's merged or
/// discarded lines.
async fn delegate_high_risk_answering(allow: bool) -> (ToolResult, Vec<String>) {
    let root = tempfile::tempdir().unwrap();
    let repository: Arc<dyn Repository> = Arc::new(InMemoryRepository::new());
    let factory = Arc::new(ApplicationBehaviorFactory::with_profiles_and_context(
        Arc::new(crate::test_support::WritesWhenPushedBack),
        repository.clone(),
        "offline".into(),
        "mock".into(),
        None,
        Some(32_000),
        HashMap::new(),
    ));
    let bus = Arc::new(EventBus::new());
    let approvals = ChatApprovals::default();
    let workflow = Arc::new(
        TransactionalWorkflowDriver::new(repository.clone(), Arc::new(BaselineValidationPipeline))
            .with_gate(Arc::new(approvals.clone())),
    );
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
        // WHY off: this checks what runs once a delegation is accepted;
        // the guard that refuses one (I-087 S3) has tests of its own.
        guard: false,
        ..CodingTaskPipeline::new(
            handle.clone(),
            EventService::new(bus),
            root.path().to_path_buf(),
        )
        .with_approvals(approvals)
    };
    let (delegating, _delegated) = turn(root.path(), delegating_grant());
    let (sender, mut receiver) = mpsc::channel(64);
    delegating.progress.set(sender).await;
    let tool = pipeline
        .tool_for_turn(DelegatingTurn {
            profile: None,
            ..delegating
        })
        .unwrap();
    let human = tokio::spawn(async move {
        let mut asked = Vec::new();
        while let Some(event) = receiver.recv().await {
            if let ChatEvent::ConfirmRequest { name, response, .. } = event {
                asked.push(name);
                let _ = response.send(match allow {
                    true => koteli_core::chat::ConfirmationAction::AllowOnce,
                    false => koteli_core::chat::ConfirmationAction::Deny,
                });
            }
        }
        asked
    });

    let result = tool
        .call(json!({
            "description": "expire sessions after an hour",
            "targets": ["src/auth/session.rs"],
            "acceptance_criteria": ["a session older than an hour is rejected"]
        }))
        .await;

    // WHY dropped first: the tool holds the turn's sender, and the human
    // stops listening only once the channel closes.
    drop(tool);
    handle.shutdown().await.unwrap();
    running.await.unwrap();
    let asked = tokio::time::timeout(Duration::from_secs(5), human)
        .await
        .expect("the turn's channel closes with the tool")
        .unwrap();
    (result, asked)
}

#[tokio::test]
async fn a_high_risk_change_below_verified_merges_once_the_human_approves() {
    let (result, asked) = delegate_high_risk_answering(true).await;

    assert_eq!(asked, [approval::GATE_CONFIRMATION], "asked once");

    let ToolResult::Text(text) = result else {
        panic!("the human approved the merge: {result:?}");
    };
    assert!(
        text.contains("merged: its change is applied to the working tree (verification PARTIAL)"),
        "{text}"
    );
    assert!(
        text.contains("`CompletionGate` passed (approved by the human in chat session conversation-1 at PARTIAL)"),
        "{text}"
    );
    assert!(
        text.contains("merged at PARTIAL because a human approved it (approve:unverified-merge)"),
        "{text}"
    );
}

#[tokio::test]
async fn a_high_risk_change_below_verified_is_discarded_when_the_human_denies() {
    let (result, asked) = delegate_high_risk_answering(false).await;

    assert_eq!(asked, [approval::GATE_CONFIRMATION], "asked once");

    let ToolResult::Error(text) = result else {
        panic!("the human refused the merge: {result:?}");
    };
    assert!(
        text.contains("high-risk change at PARTIAL not approved: the human declined"),
        "{text}"
    );
    assert!(
        text.contains("it was not approved, so it was discarded"),
        "{text}"
    );
}

fn worker_history(task_id: TaskId) -> Vec<(Event, Option<String>)> {
    let agent = AgentId::new();
    vec![
        (
            Event::AgentNodeThinking {
                id: agent,
                task_id,
                step: "sketch the fix".into(),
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
                duration_ms: None,
            },
            None,
        ),
        (Event::TaskCompleted(task_id, Ok(())), None),
    ]
}

/// Many slow polls before the merge: `select!` randomizes over ready arms, so
/// a handful of polls could finish before the progress arm ever fires. Fifty
/// polls make a starved progress arm impossible in practice (2^-50) while the
/// wait still takes a tenth of a second.
fn slow_merge() -> Vec<TaskReading> {
    let mut readings = vec![reading(TaskState::Running); 50];
    readings.push(reading(TaskState::Merged));
    readings
}

#[tokio::test]
async fn a_waiting_turn_streams_delegation_progress() {
    let (harness, _sender, mut progress) =
        harness_with_sink(slow_merge(), worker_history, 256, 64).await;

    let result = harness.tool.call(call_args(json!(["src/lib.rs"]))).await;

    assert!(
        matches!(result, ToolResult::Text(_)),
        "streaming never changes the outcome: {result:?}"
    );
    let submitted = submitted_ids(&harness.runtime);
    assert_eq!(submitted.len(), 1);
    let lines = drain_progress(&mut progress);
    assert!(
        !lines.is_empty(),
        "a waiting turn must hear its task while it runs"
    );
    for (task_id, text) in lines {
        assert_eq!(task_id, submitted[0]);
        assert!(!text.is_empty());
    }
}

#[tokio::test]
async fn a_delegation_invoked_by_the_tool_loop_marks_progress_with_its_call() {
    let (harness, _sender, mut progress) =
        harness_with_sink(slow_merge(), worker_history, 256, 64).await;
    assert_eq!(harness.tool.concurrency(), ToolConcurrency::Shared);

    let call = ToolCall {
        id: "call-9".into(),
        name: coding_task::CODING_TASK_TOOL.into(),
        args: call_args(json!(["src/lib.rs"])),
    };
    let result = harness.tool.invoke(&call).await;

    assert!(matches!(result, ToolResult::Text(_)), "{result:?}");
    let mut marked = 0;
    while let Ok(event) = progress.try_recv() {
        let ChatEvent::ToolProgress { call_id, .. } = event else {
            panic!("only delegation progress streams here: {event:?}");
        };
        assert_eq!(call_id.as_deref(), Some("call-9"));
        marked += 1;
    }
    assert!(marked > 0, "the delegation streamed progress");
}

#[tokio::test]
async fn a_silent_task_streams_nothing_but_still_settles() {
    let (harness, _sender, mut progress) =
        harness_with_sink(vec![reading(TaskState::Merged)], |_| Vec::new(), 256, 64).await;

    let result = harness.tool.call(call_args(json!(["src/lib.rs"]))).await;

    assert!(
        matches!(result, ToolResult::Text(_)),
        "nothing to stream is still a merge: {result:?}"
    );
    assert!(
        drain_progress(&mut progress).is_empty(),
        "no task events means no progress lines"
    );
}

#[tokio::test]
async fn a_lost_journal_resyncs_progress_without_losing_the_outcome() {
    // Five journal records in a retention of two: the progress subscription
    // starts past the oldest available cursor and fails with an explicit gap.
    let history = |task_id: TaskId| {
        let agent = AgentId::new();
        (0..5)
            .map(|step| {
                (
                    Event::AgentNodeThinking {
                        id: agent,
                        task_id,
                        step: format!("step {step}"),
                    },
                    None,
                )
            })
            .collect()
    };
    let (harness, _sender, mut progress) = harness_with_sink(slow_merge(), history, 2, 64).await;

    let result = harness.tool.call(call_args(json!(["src/lib.rs"]))).await;

    let ToolResult::Text(text) = result else {
        panic!("a retention gap never loses the outcome: {result:?}");
    };
    let lines = drain_progress(&mut progress);
    assert_eq!(
        lines.first().map(|(_, line)| line.as_str()),
        Some("progress resynced: 3 earlier events were no longer retained"),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(|(_, line)| line.contains("step 3")),
        "the stream resumes at the oldest retained event: {lines:?}"
    );
    assert!(
        text.contains("The journal no longer held 3 of this task's events"),
        "{text}"
    );
}

#[tokio::test]
async fn a_full_progress_channel_drops_lines_never_the_delegation() {
    let (harness, sender, mut progress) =
        harness_with_sink(slow_merge(), worker_history, 256, 1).await;
    let task_id = TaskId::new();
    sender
        .try_send(ChatEvent::ToolProgress {
            task_id,
            text: "older".into(),
            call_id: None,
        })
        .expect("the channel starts empty");

    let result = harness.tool.call(call_args(json!(["src/lib.rs"]))).await;

    assert!(
        matches!(result, ToolResult::Text(_)),
        "a saturated channel never blocks the wait: {result:?}"
    );
    let lines = drain_progress(&mut progress);
    assert_eq!(
        lines,
        [(task_id, "older".into())],
        "every delegation line was dropped, the outcome kept"
    );
}

#[test]
fn progress_lines_skip_noise_and_truncate() {
    use chrono::Utc;
    use koteli_shared::id::EventId;

    let task = TaskId::new();
    let record = |event: Event| EventRecord {
        id: EventId::new(),
        timestamp: Utc::now(),
        agent_id: None,
        event,
        reasoning: None,
        parent_id: None,
    };
    let line = |event: Event| progress_line(&record(event));

    assert!(line(Event::Tick).is_none());
    assert!(
        line(Event::AIThinkToken {
            agent_id: AgentId::new(),
            task_id: task,
            token: "tok".into(),
        })
        .is_none(),
        "per-token events would flood the turn"
    );
    assert!(
        line(Event::LLMCallCompleted {
            agent_id: AgentId::new(),
            task_id: task,
            telemetry: koteli_shared::context::LlmCallTelemetry::default(),
        })
        .is_none(),
        "telemetry already arrives through the turn"
    );
    assert!(line(Event::TaskCreated(task)).is_none());
    assert!(line(Event::TaskStarted(task)).is_none());
    let thinking = line(Event::AgentNodeThinking {
        id: AgentId::new(),
        task_id: task,
        step: "sketch the fix".into(),
    })
    .expect("a thinking step streams");
    assert!(thinking.contains("sketch the fix"), "{thinking}");
    let failed = line(Event::TaskFailed(
        task,
        SystemError::Task(TaskError::ValidationFailed {
            reasons: vec!["boom".into()],
            is_fatal: true,
        }),
    ))
    .expect("a terminal state streams");
    assert!(failed.contains("boom"), "{failed}");

    let long = line(Event::AgentNodeThinking {
        id: AgentId::new(),
        task_id: task,
        step: "界".repeat(PROGRESS_LINE_CHARS + 50),
    })
    .expect("a long step streams truncated");
    assert!(long.ends_with("..."), "{long}");
    assert_eq!(
        long.chars().count(),
        PROGRESS_LINE_CHARS + 3,
        "cut on a character boundary, never mid-character"
    );
}

#[tokio::test]
async fn an_unset_sink_drops_progress_silently() {
    ProgressSink::default()
        .publish(TaskId::new(), "nobody listens".into())
        .await;
}

#[tokio::test]
async fn a_set_sink_delivers_until_its_receiver_is_gone() {
    let sink = ProgressSink::default();
    assert!(!sink.is_set());
    let (sender, mut receiver) = mpsc::channel(8);
    sink.set(sender).await;
    assert!(sink.is_set());

    let task_id = TaskId::new();
    sink.publish(task_id, "hello".into()).await;
    let ChatEvent::ToolProgress {
        task_id: delivered,
        text,
        ..
    } = receiver.recv().await.expect("a set sink delivers")
    else {
        panic!("only progress publishes here");
    };
    assert_eq!((delivered, text.as_str()), (task_id, "hello"));

    drop(receiver);
    sink.publish(task_id, "gone".into()).await;
}

#[tokio::test]
async fn a_calls_sink_marks_its_lines_with_the_call() {
    let sink = ProgressSink::default();
    let (sender, mut receiver) = mpsc::channel(8);
    sink.set(sender).await;

    sink.for_call("call-7")
        .publish(TaskId::new(), "worker thinking".into())
        .await;
    sink.publish(TaskId::new(), "unmarked".into()).await;

    let ids: Vec<_> = [receiver.recv().await, receiver.recv().await]
        .into_iter()
        .map(|event| match event {
            Some(ChatEvent::ToolProgress { call_id, .. }) => call_id,
            other => panic!("only progress publishes here: {other:?}"),
        })
        .collect();
    assert_eq!(ids, [Some("call-7".to_string()), None]);
}

fn retried_validation_failure(task_id: TaskId) -> Event {
    Event::TaskFailed(
        task_id,
        SystemError::Task(TaskError::ValidationFailed {
            reasons: vec!["cargo build: boom".into()],
            is_fatal: false,
        }),
    )
}

#[tokio::test]
async fn a_critical_event_streams_at_once_after_routine_progress() {
    let history = |task_id: TaskId| {
        let mut history = worker_history(task_id);
        // Published within the progress interval of the first line.
        history.insert(2, (retried_validation_failure(task_id), None));
        history
    };
    let (harness, _sender, mut progress) = harness_with_sink(slow_merge(), history, 256, 64).await;

    let result = harness.tool.call(call_args(json!(["src/lib.rs"]))).await;

    let ToolResult::Text(text) = result else {
        panic!("the retry merged: {result:?}");
    };
    let lines = drain_progress(&mut progress);
    let critical: Vec<_> = lines
        .iter()
        .filter(|(_, line)| line.starts_with("critical: "))
        .collect();
    assert_eq!(critical.len(), 1, "{lines:?}");
    assert!(critical[0].1.contains("cargo build: boom"), "{lines:?}");
    assert!(
        text.contains("Critical events: ❌ Task failed:") && text.contains("cargo build: boom"),
        "a merged report still names the failed attempt: {text}"
    );
}

#[tokio::test]
async fn a_full_channel_takes_a_critical_line_once_the_turn_reads() {
    let (harness, sender, mut progress) = harness_with_sink(
        slow_merge(),
        |task_id| vec![(retried_validation_failure(task_id), None)],
        256,
        1,
    )
    .await;
    sender
        .try_send(ChatEvent::ToolProgress {
            task_id: TaskId::new(),
            text: "older".into(),
            call_id: None,
        })
        .expect("the channel starts empty");
    let tool = harness.tool.clone();
    let call = tokio::spawn(async move { tool.call(call_args(json!(["src/lib.rs"]))).await });

    tokio::time::sleep(Duration::from_millis(50)).await;
    let older = progress.recv().await.expect("the older line");
    let critical = tokio::time::timeout(CRITICAL_SEND_LIMIT, progress.recv())
        .await
        .expect("the critical line waits for room instead of being dropped")
        .expect("the channel is open");

    assert!(matches!(older, ChatEvent::ToolProgress { text, .. } if text == "older"));
    let ChatEvent::ToolProgress { text, .. } = critical else {
        panic!("only progress streams here: {critical:?}");
    };
    assert!(text.starts_with("critical: "), "{text}");
    assert!(matches!(call.await.unwrap(), ToolResult::Text(_)));
}

#[tokio::test]
async fn a_merged_report_names_the_commit_its_agent_made_and_no_other() {
    let ours = CommitId::new();
    let foreign = CommitId::new();
    let history = move |task_id: TaskId| {
        let agent = AgentId::new();
        vec![
            (
                Event::AgentNodeThinking {
                    id: agent,
                    task_id,
                    step: "write it".into(),
                },
                None,
            ),
            (
                Event::CommitAccepted {
                    id: foreign,
                    agent: AgentId::new(),
                },
                None,
            ),
            (Event::CommitAccepted { id: ours, agent }, None),
            (Event::TaskCompleted(task_id, Ok(())), None),
        ]
    };
    // Merged at the first read: the commit is heard only by the drain.
    let harness = harness(vec![reading(TaskState::Merged)], history);

    let result = harness.tool.call(call_args(json!(["src/lib.rs"]))).await;

    let ToolResult::Text(text) = result else {
        panic!("a merged task is a success: {result:?}");
    };
    assert!(
        text.contains(&format!(
            "Evidence (recorded by the runtime): commit {ours}"
        )),
        "{text}"
    );
    assert!(!text.contains(&foreign.to_string()), "{text}");
    assert!(!text.contains("Critical events"), "{text}");
}

#[tokio::test]
async fn routine_lines_inside_the_interval_are_folded_into_the_next() {
    let bus = Arc::new(EventBus::with_retention(64));
    let events = EventService::new(bus.clone());
    let (sender, mut receiver) = mpsc::channel(16);
    let sink = ProgressSink::default();
    sink.set(sender).await;
    let task_id = TaskId::new();
    let agent = AgentId::new();
    let step = |step: &str| Event::AgentNodeThinking {
        id: agent,
        task_id,
        step: step.into(),
    };
    let start = events.next_cursor().await;
    let mut follower = DeltaFollower::open(&events, task_id, start, &sink).await;
    follower.interval = Duration::from_millis(30);

    for name in ["one", "two", "three"] {
        bus.publish(step(name), Some(agent), None, None)
            .await
            .unwrap();
        let frame = follower.recv().await;
        follower.on_frame(frame, &events, &sink).await;
    }
    tokio::time::sleep(Duration::from_millis(40)).await;
    bus.publish(step("four"), Some(agent), None, None)
        .await
        .unwrap();
    let frame = follower.recv().await;
    follower.on_frame(frame, &events, &sink).await;

    let lines = drain_progress(&mut receiver);
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[0].1.contains("one"), "{lines:?}");
    assert!(
        lines[1].1.contains("four") && lines[1].1.ends_with("(+2 folded)"),
        "{lines:?}"
    );
}

/// F10: inside the interval, routine lines fold but each step — a
/// lifecycle change, a check kept as evidence, the task's completion — is
/// heard.
#[tokio::test]
async fn every_step_is_heard_inside_the_interval_while_routine_lines_fold() {
    use koteli_shared::lifecycle::LifecycleState;

    let bus = Arc::new(EventBus::with_retention(64));
    let events = EventService::new(bus.clone());
    let (sender, mut receiver) = mpsc::channel(16);
    let sink = ProgressSink::default();
    sink.set(sender).await;
    let task_id = TaskId::new();
    let agent = AgentId::new();
    let start = events.next_cursor().await;
    let mut follower = DeltaFollower::open(&events, task_id, start, &sink).await;
    follower.interval = Duration::from_secs(60);
    let lifecycle = |from, to| Event::AgentLifecycleChanged {
        id: agent,
        task_id,
        from,
        to,
    };
    let thinking = |step: &str| Event::AgentNodeThinking {
        id: agent,
        task_id,
        step: step.into(),
    };

    for event in [
        lifecycle(LifecycleState::Created, LifecycleState::Ready),
        thinking("plan"),
        lifecycle(LifecycleState::Ready, LifecycleState::Running),
        thinking("edit"),
        Event::TestPassed("Tests".into()),
        Event::TaskCompleted(task_id, Ok(())),
    ] {
        bus.publish(event, Some(agent), None, None).await.unwrap();
        let frame = follower.recv().await;
        follower.on_frame(frame, &events, &sink).await;
    }

    let lines: Vec<String> = drain_progress(&mut receiver)
        .into_iter()
        .map(|(_, text)| text)
        .collect();
    assert_eq!(lines.len(), 4, "{lines:?}");
    assert!(lines[0].contains("created -> ready"), "{lines:?}");
    assert!(
        lines[1].contains("ready -> running") && lines[1].ends_with("(+1 folded)"),
        "{lines:?}"
    );
    assert!(lines[2].contains("Tests"), "{lines:?}");
    assert!(
        !lines
            .iter()
            .any(|line| line.contains("plan") || line.contains("edit")),
        "routine lines still fold: {lines:?}"
    );
}

#[test]
fn a_delegation_hears_its_tasks_and_their_agents_only() {
    use chrono::Utc;
    use koteli_shared::id::EventId;

    let task = TaskId::new();
    let agent = AgentId::new();
    let record = |event: Event, agent_id: Option<AgentId>| EventRecord {
        id: EventId::new(),
        timestamp: Utc::now(),
        agent_id,
        event,
        reasoning: None,
        parent_id: None,
    };
    let commit = |agent| Event::CommitAccepted {
        id: CommitId::new(),
        agent,
    };
    let mut relevance = Relevance::new(task);

    assert!(
        !relevance.concerns(&record(commit(agent), Some(agent))),
        "an agent is unknown until it runs one of the tasks"
    );
    assert!(relevance.concerns(&record(
        Event::AgentNodeSpawned {
            id: agent,
            parent_id: None,
            label: "worker".into(),
            task_id: task,
        },
        None,
    )));
    assert!(relevance.concerns(&record(commit(agent), Some(agent))));
    assert!(
        relevance.concerns(&record(commit(agent), None)),
        "a commit names its agent itself"
    );
    assert!(!relevance.concerns(&record(commit(AgentId::new()), None)));
    assert!(
        !relevance.concerns(&record(
            Event::AgentNodeThinking {
                id: AgentId::new(),
                task_id: TaskId::new(),
                step: "another task".into(),
            },
            None,
        )),
        "the shared subscription sees every task"
    );
}

#[test]
fn a_sub_agents_own_children_descend_from_the_delegated_task() {
    let linked = |parent: Option<TaskId>| Task {
        id: TaskId::new(),
        description: "x".into(),
        kind: "implement".into(),
        state: TaskState::Running,
        priority: 0,
        dependencies: Vec::new(),
        owner: None,
        context_refs: Vec::new(),
        budget: TaskBudget::default(),
        created_at: chrono::Utc::now(),
        deadline: None,
        agent_profile: None,
        model: None,
        model_profile: None,
        tool_permissions: ToolPermissions::default(),
        retry_feedback: Vec::new(),
        brief: Default::default(),
        session: None,
        parent,
        resumes: None,
    };
    let root = linked(None);
    let child = linked(Some(root.id));
    let grandchild = linked(Some(child.id));
    let unrelated = linked(Some(TaskId::new()));
    let tasks: HashMap<TaskId, Task> = [&root, &child, &grandchild, &unrelated]
        .into_iter()
        .map(|task| (task.id, task.clone()))
        .collect();

    assert!(descends_from(&tasks, &child, root.id));
    assert!(descends_from(&tasks, &grandchild, root.id));
    assert!(!descends_from(&tasks, &unrelated, root.id));
    assert!(!descends_from(&tasks, &root, root.id));
}

#[tokio::test]
async fn a_report_says_when_the_system_stopped_the_retries() {
    let failed = |task_id| {
        vec![(
            Event::TaskFailed(
                task_id,
                SystemError::Task(TaskError::RetryExhausted {
                    attempts: 2,
                    last_error: Box::new(SystemError::Task(TaskError::ValidationFailed {
                        reasons: vec!["TypeCheck: mismatched types".into()],
                        is_fatal: false,
                    })),
                }),
            ),
            None,
        )]
    };
    let stopped = harness(
        vec![TaskReading {
            stopped: Some((1, 2)),
            ..reading(TaskState::RetryExhausted)
        }],
        failed,
    );
    let ToolResult::Error(text) = stopped.tool.call(call_args(json!(["src/lib.rs"]))).await else {
        panic!("the task failed");
    };
    assert!(
        text.contains(
            "Retries stopped by the system: attempts 1 and 2 failed the same checks the same way"
        ),
        "{text}"
    );

    let ran_out = harness(vec![reading(TaskState::RetryExhausted)], failed);
    let ToolResult::Error(text) = ran_out.tool.call(call_args(json!(["src/lib.rs"]))).await else {
        panic!("the task failed");
    };
    assert!(!text.contains("Retries stopped"), "{text}");
}

/// A model that asks the delegating human first, records what the tool
/// returned, then writes `src/notes.rs` and finishes.
struct AsksThenWrites {
    replies: Arc<Mutex<Vec<String>>>,
}

#[async_trait::async_trait]
impl koteli_core::model::SamplingBackend for AsksThenWrites {
    async fn think(
        &self,
        conversation: koteli_core::model::Conversation,
    ) -> Result<koteli_core::model::Response, koteli_shared::error::LLMError> {
        use koteli_core::model::{MessageRole, Response, ToolCall};
        let answer = |tool_calls: Vec<ToolCall>| Response {
            content: String::new(),
            reasoning: String::new(),
            reasoning_signature: None,
            provider_state: None,
            token_usage: 10,
            usage: koteli_shared::context::LlmUsage::default(),
            tool_calls,
        };
        let last = conversation.messages.last();
        let asked = conversation
            .messages
            .iter()
            .any(|message| message.role == MessageRole::Tool && message.content.contains("human"));
        if !asked {
            if last.is_some_and(|message| message.role == MessageRole::Tool) {
                // Its ask was refused or never offered: record that and stop.
                self.replies
                    .lock()
                    .unwrap()
                    .push(last.map(|m| m.content.clone()).unwrap_or_default());
                return Ok(answer(Vec::new()));
            }
            return Ok(answer(vec![ToolCall {
                id: "ask_0".into(),
                name: "ask_human".into(),
                args: json!({"question": "Store the timeout in seconds or milliseconds?"}),
            }]));
        }
        if let Some(last) = last.filter(|message| message.role == MessageRole::Tool)
            && last.content.contains("human")
        {
            self.replies.lock().unwrap().push(last.content.clone());
            return Ok(answer(vec![ToolCall {
                id: "write_0".into(),
                name: "write_file".into(),
                args: json!({"path": "src/notes.rs", "content": "pub const TIMEOUT_SECS: u64 = 30;\n"}),
            }]));
        }
        Ok(Response {
            content: "written".into(),
            ..answer(Vec::new())
        })
    }
}

/// Delegate a low-risk change whose worker asks the delegating turn one
/// question, which `answer` replies to (`None`: the human never answers);
/// returns the tool result, what the worker's tool returned, and the
/// task's recorded attempts.
async fn delegate_asking(
    answer: Option<koteli_core::chat::ConfirmationAction>,
) -> (
    ToolResult,
    Vec<String>,
    Vec<koteli_core::runtime::AttemptTiming>,
) {
    let root = tempfile::tempdir().unwrap();
    let repository: Arc<dyn Repository> = Arc::new(InMemoryRepository::new());
    let replies = Arc::new(Mutex::new(Vec::new()));
    let approvals = ChatApprovals::default().with_question_limit(Duration::from_millis(200));
    let factory = Arc::new(
        ApplicationBehaviorFactory::with_profiles_and_context(
            Arc::new(AsksThenWrites {
                replies: replies.clone(),
            }),
            repository.clone(),
            "offline".into(),
            "mock".into(),
            None,
            Some(32_000),
            HashMap::new(),
        )
        .with_asker(Arc::new(approvals.clone())),
    );
    let bus = Arc::new(EventBus::new());
    let workflow = Arc::new(
        TransactionalWorkflowDriver::new(repository.clone(), Arc::new(BaselineValidationPipeline))
            .with_gate(Arc::new(approvals.clone())),
    );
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
        // WHY off: this checks what runs once a delegation is accepted;
        // the guard that refuses one (I-087 S3) has tests of its own.
        guard: false,
        ..CodingTaskPipeline::new(
            handle.clone(),
            EventService::new(bus),
            root.path().to_path_buf(),
        )
        .with_approvals(approvals)
    };
    let (delegating, _delegated) = turn(root.path(), delegating_grant());
    let (sender, mut receiver) = mpsc::channel(64);
    delegating.progress.set(sender).await;
    let tool = pipeline
        .tool_for_turn(DelegatingTurn {
            profile: None,
            ..delegating
        })
        .unwrap();
    let human = tokio::spawn(async move {
        let mut held = Vec::new();
        let mut answer = answer;
        while let Some(event) = receiver.recv().await {
            if let ChatEvent::ConfirmRequest { name, response, .. } = event {
                assert_eq!(name, "ask_human");
                match answer.take() {
                    Some(action) => {
                        let _ = response.send(action);
                    }
                    // Holds the prompt open, as a human who looked away.
                    None => held.push(response),
                }
            }
        }
    });

    let result = tool
        .call(json!({
            "description": "add a timeout constant",
            "targets": ["src/notes.rs"]
        }))
        .await;

    let snapshot = handle.snapshot().await.unwrap();
    let attempts = snapshot
        .tasks()
        .keys()
        .find_map(|id| snapshot.timing(*id))
        .map(|timing| timing.attempts.clone())
        .unwrap_or_default();
    drop(tool);
    handle.shutdown().await.unwrap();
    running.await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), human)
        .await
        .expect("the turn's channel closes with the tool")
        .unwrap();
    let replies = replies.lock().unwrap().clone();
    (result, replies, attempts)
}

#[tokio::test]
async fn a_worker_asks_the_delegating_human_and_continues_with_the_answer() {
    let (result, replies, attempts) = delegate_asking(Some(
        koteli_core::chat::ConfirmationAction::AskAgent("use seconds".into()),
    ))
    .await;

    let [reply] = replies.as_slice() else {
        panic!("one reply: {replies:?}");
    };
    assert!(reply.contains("The human answered: use seconds"), "{reply}");
    let ToolResult::Text(text) = &result else {
        panic!("the task merged: {result:?}");
    };
    assert!(text.contains("merged"), "{text}");
    let [attempt] = attempts.as_slice() else {
        panic!("one attempt: {attempts:?}");
    };
    let [question] = attempt.questions.as_slice() else {
        panic!("one question recorded: {attempt:?}");
    };
    assert_eq!(
        question.question,
        "Store the timeout in seconds or milliseconds?"
    );
    assert_eq!(question.reply, "answered");
    assert_eq!(question.answer.as_deref(), Some("use seconds"));
    // WHY not equal: the clock starts just after the tool's own timer.
    assert!(attempt.human_wait > Duration::ZERO, "{attempt:?}");
    assert!(attempt.human_wait <= question.waited, "{attempt:?}");
}

#[tokio::test]
async fn a_worker_whose_question_goes_unanswered_goes_on_after_the_limit() {
    let (result, replies, attempts) = delegate_asking(None).await;

    let [reply] = replies.as_slice() else {
        panic!("one reply: {replies:?}");
    };
    assert!(reply.contains("No human answered in time."), "{reply}");
    let ToolResult::Text(text) = &result else {
        panic!("the task still merged: {result:?}");
    };
    assert!(text.contains("merged"), "{text}");
    let question = &attempts[0].questions[0];
    assert_eq!(question.reply, "unanswered");
    assert_eq!(question.answer, None);
    assert!(
        question.waited >= Duration::from_millis(200),
        "{question:?}"
    );
}

/// Delegate a low-risk change inside a published chat turn, with a trace
/// exporter posting to a receiver that answers `status`; returns the tool
/// result, the receiver, and the exporter's counts once the turn's span
/// arrived or two seconds passed.
async fn delegate_traced(
    status: u16,
) -> (ToolResult, crate::test_support::OtlpReceiver, (u64, u64)) {
    use crate::daemon::{TaskService, TraceExport};
    use koteli_shared::event::{ChatTurnOutcome, Event};

    let receiver = crate::test_support::OtlpReceiver::start(status).await;
    let root = tempfile::tempdir().unwrap();
    let repository: Arc<dyn Repository> = Arc::new(InMemoryRepository::new());
    let factory = Arc::new(ApplicationBehaviorFactory::with_profiles_and_context(
        Arc::new(crate::test_support::WritesWhenPushedBack),
        repository.clone(),
        "offline".into(),
        "mock".into(),
        None,
        Some(32_000),
        HashMap::new(),
    ));
    let bus = Arc::new(EventBus::new());
    let workflow = Arc::new(TransactionalWorkflowDriver::new(
        repository.clone(),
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
    let export = TraceExport::start_every(
        EventService::new(bus.clone()),
        TaskService::new(handle.clone()),
        koteli_infrastructure::otlp::OtlpHttpExporter::new(&receiver.url).unwrap(),
        Duration::from_millis(20),
    );
    // WHY a pause: the exporter reads from the cursor it starts at.
    tokio::time::sleep(Duration::from_millis(50)).await;
    let pipeline = CodingTaskPipeline {
        limits: WaitLimits {
            deadline: Duration::from_secs(30),
            poll: Duration::from_millis(5),
        },
        // WHY off: this checks what runs once a delegation is accepted;
        // the guard that refuses one (I-087 S3) has tests of its own.
        guard: false,
        ..CodingTaskPipeline::new(
            handle.clone(),
            EventService::new(bus.clone()),
            root.path().to_path_buf(),
        )
    };
    let (delegating, _delegated) = turn(root.path(), delegating_grant());
    let tool = pipeline
        .tool_for_turn(DelegatingTurn {
            profile: None,
            ..delegating
        })
        .unwrap();
    let turn_event = |event| {
        let bus = bus.clone();
        async move { bus.publish(event, None, None, None).await.unwrap() }
    };
    turn_event(Event::ChatTurnStarted {
        session: CONVERSATION.into(),
        turn_id: "turn-1".into(),
    })
    .await;

    let result = tool
        .call(json!({
            "description": "add a timeout constant",
            "targets": ["src/notes.rs"]
        }))
        .await;
    turn_event(Event::ChatTurnEnded {
        session: CONVERSATION.into(),
        turn_id: "turn-1".into(),
        outcome: ChatTurnOutcome::Completed,
    })
    .await;

    let waited = tokio::time::Instant::now();
    while waited.elapsed() < Duration::from_secs(2) {
        let (exported, dropped) = export.counts();
        let turn_arrived = receiver
            .spans()
            .iter()
            .any(|span| span["name"] == "chat.turn");
        if turn_arrived
            || (status != 200
                && dropped > 0
                && exported == 0
                && waited.elapsed() > Duration::from_millis(500))
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let counts = export.counts();
    drop(export);
    drop(tool);
    handle.shutdown().await.unwrap();
    running.await.unwrap();
    (result, receiver, counts)
}

fn attribute<'a>(span: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
    span["attributes"]
        .as_array()?
        .iter()
        .find(|attribute| attribute["key"] == key)
        .map(|attribute| &attribute["value"])
}

#[tokio::test]
async fn a_delegated_task_reaches_the_collector_as_one_nested_trace() {
    let (result, receiver, (exported, _)) = delegate_traced(200).await;
    let ToolResult::Text(text) = &result else {
        panic!("the task merged: {result:?}");
    };
    assert!(text.contains("merged"), "{text}");

    let spans = receiver.spans();
    let named = |name: &str| -> Vec<&serde_json::Value> {
        spans.iter().filter(|span| span["name"] == name).collect()
    };
    let one = |name: &str| -> &serde_json::Value {
        let found = named(name);
        assert_eq!(found.len(), 1, "one {name} span in {spans:#?}");
        found[0]
    };
    let turn = one("chat.turn");
    let task = one("task");
    let attempt = one("attempt");
    let agent = one("agent");
    let workflow = one("workflow");
    let parent_of = |span: &serde_json::Value| span["parentSpanId"].clone();

    assert!(turn.get("parentSpanId").is_none(), "the turn is the root");
    assert_eq!(parent_of(task), turn["spanId"]);
    assert_eq!(parent_of(attempt), task["spanId"]);
    assert_eq!(parent_of(agent), attempt["spanId"]);
    assert_eq!(parent_of(workflow), attempt["spanId"]);
    let calls = named("model.call");
    assert!(!calls.is_empty(), "model calls: {spans:#?}");
    assert!(calls.iter().all(|call| parent_of(call) == agent["spanId"]));
    let tools = named("tool.call");
    assert!(
        tools
            .iter()
            .any(|tool| attribute(tool, "koteli.tool")
                == Some(&json!({"stringValue": "write_file"}))),
        "{tools:#?}"
    );
    assert!(tools.iter().all(|tool| parent_of(tool) == agent["spanId"]));
    let checks = named("check");
    assert!(!checks.is_empty());
    assert!(
        checks
            .iter()
            .all(|check| parent_of(check) == workflow["spanId"])
    );
    assert!(
        spans.iter().all(|span| span["traceId"] == turn["traceId"]),
        "one trace"
    );
    assert_eq!(
        attribute(task, "koteli.state"),
        Some(&json!({"stringValue": "Merged"}))
    );
    assert_eq!(
        attribute(attempt, "koteli.outcome"),
        Some(&json!({"stringValue": "committed"}))
    );
    assert_eq!(exported, spans.len() as u64);

    // INVARIANT: nothing but allowlisted attributes leaves the machine.
    let sent = serde_json::to_string(&*receiver.bodies.lock().unwrap()).unwrap();
    for private in [
        "add a timeout constant",
        "src/notes.rs",
        crate::test_support::WritesWhenPushedBack::CONTENT.trim(),
        "the change is described here",
        "You have not written",
    ] {
        assert!(!sent.contains(private), "{private:?} was exported");
    }
}

#[tokio::test]
async fn a_refusing_collector_costs_spans_never_the_task() {
    let (result, receiver, (exported, dropped)) = delegate_traced(503).await;

    let ToolResult::Text(text) = &result else {
        panic!("the task still merged: {result:?}");
    };
    assert!(text.contains("merged"), "{text}");
    assert_eq!(exported, 0);
    assert!(dropped > 0, "the refused spans are counted");
    assert!(!receiver.bodies.lock().unwrap().is_empty(), "it was asked");
}

/// Which delegated tasks get a Tester's test file (I-052 S2).
#[test]
fn an_elevated_or_high_risk_task_in_a_library_crate_gets_a_tester_file() {
    let root = tempfile::tempdir().unwrap();
    for (path, contents) in [
        ("Cargo.toml", "[package]\nname = \"top\"\n"),
        ("src/lib.rs", ""),
        ("crates/x/Cargo.toml", "[package]\nname = \"x\"\n"),
        ("crates/x/src/lib.rs", ""),
        ("apps/cli/Cargo.toml", "[package]\nname = \"cli\"\n"),
        ("apps/cli/src/main.rs", ""),
    ] {
        let file = root.path().join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, contents).unwrap();
    }
    let task = |targets: &[&str]| {
        crate::daemon::tasks::build_task(crate::daemon::tasks::TaskRequest::new(
            "work",
            targets.iter().copied(),
            "implement",
        ))
        .unwrap()
    };
    let short = |task: &Task| -> String {
        task.id
            .to_string()
            .trim_start_matches("task-")
            .chars()
            .filter(char::is_ascii_hexdigit)
            .take(8)
            .collect()
    };

    let high = task(&["src/auth/session.rs"]);
    assert_eq!(high.brief.risk.level, RiskLevel::High);
    assert_eq!(
        tester_target(root.path(), &high),
        Some(format!("tests/koteli_{}.rs", short(&high)))
    );
    let nested = task(&["crates/x/src/auth/token.rs"]);
    assert_eq!(
        tester_target(root.path(), &nested),
        Some(format!("crates/x/tests/koteli_{}.rs", short(&nested)))
    );

    let low = task(&["src/lib.rs"]);
    assert_eq!(low.brief.risk.level, RiskLevel::Low);
    assert_eq!(tester_target(root.path(), &low), None, "low risk");
    let binary = task(&["apps/cli/src/auth/login.rs"]);
    assert_eq!(
        tester_target(root.path(), &binary),
        None,
        "no library to test"
    );
    let markdown = task(&["docs/auth/secrets.md"]);
    assert_eq!(tester_target(root.path(), &markdown), None, "not Rust");
}

#[test]
fn a_conversation_s_running_tasks_are_its_own_and_their_steps_with_their_workers() {
    use koteli_shared::task::{ContextKind, ContextRef, Scope, TaskState};
    let task = |session: Option<&str>, parent: Option<TaskId>, state: TaskState, path: &str| Task {
        id: TaskId::new(),
        description: "d".into(),
        kind: "implement".into(),
        state,
        priority: 0,
        dependencies: Vec::new(),
        owner: None,
        context_refs: vec![ContextRef {
            kind: ContextKind::File,
            id: path.into(),
            scope: Scope::ReadWrite,
        }],
        budget: Default::default(),
        created_at: chrono::Utc::now(),
        deadline: None,
        agent_profile: None,
        model: None,
        model_profile: None,
        tool_permissions: Default::default(),
        retry_feedback: Vec::new(),
        brief: Default::default(),
        session: session.map(str::to_owned),
        parent,
        resumes: None,
    };
    let coordinated = task(Some("conv-1"), None, TaskState::Running, "src/lib.rs");
    let step = task(None, Some(coordinated.id), TaskState::Running, "src/lib.rs");
    let finished = task(Some("conv-1"), None, TaskState::Merged, "src/a.rs");
    let elsewhere = task(Some("conv-2"), None, TaskState::Running, "src/b.rs");
    let worker = koteli_shared::id::AgentId::new();
    let tasks: HashMap<TaskId, Task> = [&coordinated, &step, &finished, &elsewhere]
        .into_iter()
        .map(|task| (task.id, task.clone()))
        .collect();
    let agents: HashMap<koteli_shared::id::AgentId, TaskId> =
        [(worker, step.id)].into_iter().collect();

    let running = super::running_of(&tasks, &agents, "conv-1");

    let mut ids: Vec<TaskId> = running.iter().map(|task| task.task_id).collect();
    ids.sort_by_key(|id| id.0);
    let mut expected = vec![coordinated.id, step.id];
    expected.sort_by_key(|id| id.0);
    assert_eq!(
        ids, expected,
        "its own unfinished task and its step, not the finished one or another conversation's"
    );
    let step_entry = running.iter().find(|task| task.task_id == step.id).unwrap();
    assert_eq!(step_entry.agent, Some(worker));
    assert_eq!(step_entry.targets, ["src/lib.rs"]);
    assert_eq!(
        running
            .iter()
            .find(|task| task.task_id == coordinated.id)
            .unwrap()
            .agent,
        None
    );
}

/// A usage log holding `records`, appending nothing.
struct RecordedUsage(Vec<koteli_core::execution::UsageRecord>);

#[async_trait::async_trait]
impl koteli_core::execution::UsageLog for RecordedUsage {
    async fn append(
        &self,
        _record: &koteli_core::execution::UsageRecord,
    ) -> Result<(), koteli_core::execution::UsageLogError> {
        Ok(())
    }

    async fn read(
        &self,
    ) -> Result<koteli_core::execution::LoggedUsage, koteli_core::execution::UsageLogError> {
        Ok(koteli_core::execution::LoggedUsage {
            records: self.0.clone(),
            unreadable: 0,
        })
    }
}

/// A finished task of `domain` that spent `tokens` an hour ago.
fn spent_record(domain: &str, tokens: u64) -> koteli_core::execution::UsageRecord {
    let finished_at = chrono::Utc::now() - chrono::Duration::hours(1);
    koteli_core::execution::UsageRecord {
        usage_version: koteli_core::execution::USAGE_RECORD_VERSION,
        task_id: TaskId::new(),
        parent: None,
        session: None,
        kind: "implement".into(),
        state: TaskState::Merged,
        created_at: finished_at,
        finished_at,
        domain: Some(domain.into()),
        attempts: vec![koteli_core::execution::UsageAttempt {
            outcome: koteli_core::runtime::AttemptOutcome::Committed,
            usage: Some(koteli_core::usage::AttemptUsage {
                input_tokens: tokens,
                ..Default::default()
            }),
        }],
    }
}

#[tokio::test]
async fn a_delegation_to_a_spent_domain_is_refused_before_it_is_submitted() {
    let delegate = |records: Vec<koteli_core::execution::UsageRecord>,
                    named: koteli_core::scheduler::NamedDomains,
                    target: &'static str| async move {
        let repository = tempfile::tempdir().unwrap();
        let (runtime, events) = fake_runtime(vec![reading(TaskState::Merged)], |task_id| {
            vec![(Event::TaskCompleted(task_id, Ok(())), None)]
        });
        let limits = koteli_core::domain_spend::SpendLimits {
            every: koteli_core::domain_spend::SpendLimit {
                max_tokens: 1000,
                max_micro_usd: 0,
            },
            ..Default::default()
        };
        let pipeline = CodingTaskPipeline {
            limits: fast(),
            provider_cooldowns: Vec::new(),
            // WHY off: this checks what runs once a delegation is accepted;
            // the guard that refuses one (I-087 S3) has tests of its own.
            guard: false,
            ..CodingTaskPipeline::with_runtime(
                runtime.clone(),
                events,
                repository.path().to_path_buf(),
            )
        }
        .with_spend_limits(
            limits,
            koteli_core::usage::PriceTable::default(),
            Arc::new(RecordedUsage(records)),
            named,
        );
        let (delegating, _delegated) = turn(repository.path(), delegating_grant());
        let tool = pipeline.tool_for_turn(delegating).unwrap();
        let result = tool
            .call(json!({"description": "add a helper", "targets": [target]}))
            .await;
        let submitted = runtime.submitted.lock().unwrap().len();
        (result, submitted)
    };

    let root = || koteli_core::scheduler::NamedDomains::default();
    let (result, submitted) = delegate(
        vec![
            spent_record("root", 600),
            spent_record("root", 400),
            spent_record("crates/ui", 5000),
        ],
        root(),
        "src/lib.rs",
    )
    .await;
    let ToolResult::Error(text) = result else {
        panic!("a spent domain refuses: {result:?}");
    };
    assert!(
        text.contains("the coding task was refused: domain root spent 1000 of 1000 tokens in the last 24 h; it frees from "),
        "{text}"
    );
    assert_eq!(submitted, 0, "refused before submission");

    let (result, submitted) = delegate(
        vec![spent_record("root", 999), spent_record("crates/ui", 5000)],
        root(),
        "src/lib.rs",
    )
    .await;
    assert!(
        matches!(result, ToolResult::Text(_)),
        "below the limit it runs: {result:?}"
    );
    assert_eq!(submitted, 1);

    let auth = || koteli_core::scheduler::NamedDomains {
        domains: vec![("billing".into(), vec!["src/billing".into()])],
    };
    let (result, submitted) = delegate(
        vec![spent_record("billing", 1000)],
        auth(),
        "src/billing/invoice.rs",
    )
    .await;
    assert!(
        matches!(&result, ToolResult::Error(text) if text.contains("domain billing spent 1000 of 1000 tokens")),
        "a named domain's spend refuses under its name: {result:?}"
    );
    assert_eq!(submitted, 0);
    let (result, _) = delegate(vec![spent_record("billing", 1000)], auth(), "src/lib.rs").await;
    assert!(
        matches!(result, ToolResult::Text(_)),
        "root is another domain: {result:?}"
    );
}

#[tokio::test]
async fn a_chat_control_pauses_resumes_or_redirects_a_worker_and_keeps_the_pause() {
    use koteli_core::execution::{CheckpointStore, ControlRequest};
    use koteli_shared::message::AgentSteer;
    let repository = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let store = Arc::new(
        koteli_infrastructure::checkpoint_store::FileCheckpointStore::new(
            home.path().join("checkpoints"),
        ),
    );
    let (runtime, events) = fake_runtime(vec![reading(TaskState::Running)], |_| Vec::new());
    let pipeline =
        CodingTaskPipeline::with_runtime(runtime.clone(), events, repository.path().to_path_buf())
            .with_resumes(crate::agent::Resumes::new(
                store.clone(),
                Arc::new(koteli_infrastructure::repository::InMemoryRepository::new()),
            ));
    let (task, agent) = (TaskId::new(), AgentId::new());
    use crate::daemon::chat::injection::Control;

    pipeline
        .steer_worker(task, agent, &Control::Pause)
        .await
        .unwrap();
    assert_eq!(
        store.control(task).await.unwrap(),
        Some(ControlRequest::Interrupt),
        "kept for a restart"
    );
    pipeline
        .steer_worker(task, agent, &Control::Resume)
        .await
        .unwrap();
    assert_eq!(store.control(task).await.unwrap(), None);
    pipeline
        .steer_worker(task, agent, &Control::Redirect("use seconds".into()))
        .await
        .unwrap();

    assert_eq!(
        *runtime.steered.lock().unwrap(),
        [
            (agent, AgentSteer::Interrupt),
            (agent, AgentSteer::Release),
            (
                agent,
                AgentSteer::Ask {
                    text: "The human redirects this task: use seconds".into()
                }
            ),
        ]
    );
    assert_eq!(
        store.asks(task).await.unwrap(),
        ["The human redirects this task: use seconds"],
        "the redirect is kept like an injected ask"
    );
}

/// The coupling a guard test scripts as the behavior factory's, and the
/// targets each question named.
struct ScriptedCoupling {
    coupling: Coupling,
    asked: Mutex<Vec<Vec<String>>>,
}

#[async_trait]
impl TargetCoupling for ScriptedCoupling {
    async fn coupling(&self, targets: &[String]) -> Coupling {
        self.asked.lock().unwrap().push(targets.to_vec());
        self.coupling.clone()
    }
}

/// A complete coupling with `edges` (caller, callee) and nothing else.
fn scripted(edges: &[(&str, &str)]) -> Arc<ScriptedCoupling> {
    Arc::new(ScriptedCoupling {
        coupling: Coupling {
            edges: edges
                .iter()
                .map(|(caller, callee)| koteli_core::task_policy::CallEdge {
                    caller: (*caller).into(),
                    callee: (*callee).into(),
                })
                .collect(),
            complete: true,
            indexed: Default::default(),
        },
        asked: Mutex::default(),
    })
}

/// A pipeline that guards its turns' delegations, as the daemon's does,
/// over a repository holding `src/lib.rs`, whose tasks merge.
fn guarded_pipeline(
    coupling: Option<Arc<ScriptedCoupling>>,
) -> (tempfile::TempDir, Arc<FakeRuntime>, CodingTaskPipeline) {
    let repository = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(repository.path().join("src")).unwrap();
    std::fs::write(repository.path().join("src/lib.rs"), "pub fn f() {}\n").unwrap();
    let (runtime, events) = fake_runtime(vec![reading(TaskState::Merged)], |task_id| {
        vec![(Event::TaskCompleted(task_id, Ok(())), None)]
    });
    let pipeline = CodingTaskPipeline {
        limits: fast(),
        provider_cooldowns: Vec::new(),
        ..CodingTaskPipeline::with_runtime(runtime.clone(), events, repository.path().to_path_buf())
    };
    let pipeline = match coupling {
        Some(coupling) => pipeline.with_coupling(coupling),
        None => pipeline,
    };
    (repository, runtime, pipeline)
}

/// A guarded turn rooted at `root` below the repository (`""` for the
/// repository root).
fn guarded_harness(coupling: Option<Arc<ScriptedCoupling>>, root: &str) -> Harness {
    let (repository, runtime, pipeline) = guarded_pipeline(coupling);
    let turn_root = match root {
        "" => repository.path().to_path_buf(),
        sub => repository.path().join(sub),
    };
    std::fs::create_dir_all(&turn_root).unwrap();
    let (delegating, delegated) = turn(&turn_root, delegating_grant());
    let overlay = delegating.overlay.clone();
    let tool = pipeline
        .tool_for_turn(delegating)
        .expect("a writing, executing turn inside the repository delegates");
    Harness {
        _repository: repository,
        runtime,
        overlay,
        delegated,
        tool,
    }
}

fn refusal_of(result: ToolResult) -> String {
    match result {
        ToolResult::Error(text) => text,
        other => panic!("the delegation was not refused: {other:?}"),
    }
}

/// I-087 S3: one file is one agent's change, and the turn is that agent.
#[tokio::test]
async fn a_delegation_of_one_file_is_refused_before_any_task_starts() {
    let harness = guarded_harness(None, "");

    let refused = refusal_of(harness.tool.call(call_args(json!(["src/lib.rs"]))).await);

    assert!(
        refused.contains("refused: its only target, `src/lib.rs`, is one file"),
        "{refused}"
    );
    assert!(
        refused.contains("Make it yourself in this turn with the file tools"),
        "{refused}"
    );
    assert!(submitted_ids(&harness.runtime).is_empty());
}

/// I-087 S3: files the plan's coupling joins are one group, and the
/// refusal names what joins them.
#[tokio::test]
async fn a_delegation_of_files_that_use_each_other_is_refused_naming_the_use() {
    let coupling = scripted(&[("src/a.rs", "src/b.rs")]);
    let harness = guarded_harness(Some(coupling.clone()), "");

    let refused = refusal_of(
        harness
            .tool
            .call(call_args(json!(["src/b.rs", "src/a.rs"])))
            .await,
    );

    assert!(
        refused.contains(
            "its targets `src/a.rs`, `src/b.rs` must change together (`src/a.rs` uses `src/b.rs`)"
        ),
        "{refused}"
    );
    assert!(submitted_ids(&harness.runtime).is_empty());
    assert_eq!(
        *coupling.asked.lock().unwrap(),
        [vec!["src/b.rs".to_owned(), "src/a.rs".to_owned()]]
    );
}

/// I-087 S3: a build manifest and the source it builds are one group
/// whatever the code graph found.
#[tokio::test]
async fn a_manifest_and_the_source_it_builds_are_refused_as_one_group() {
    let harness = guarded_harness(Some(scripted(&[])), "");

    let refused = refusal_of(
        harness
            .tool
            .call(call_args(json!(["Cargo.toml", "src/bin/qol.rs"])))
            .await,
    );

    assert!(
        refused.contains("(`Cargo.toml` builds `src/bin/qol.rs`)"),
        "{refused}"
    );
    assert!(submitted_ids(&harness.runtime).is_empty());
}

/// I-087 S3: groups that do not use each other are delegated.
#[tokio::test]
async fn independent_groups_are_delegated() {
    let harness = guarded_harness(Some(scripted(&[("src/a.rs", "src/b.rs")])), "");

    let result = harness
        .tool
        .call(call_args(json!(["src/a.rs", "src/b.rs", "notes/c.md"])))
        .await;

    assert!(matches!(result, ToolResult::Text(_)), "{result:?}");
    assert_eq!(submitted_ids(&harness.runtime).len(), 1);
}

/// I-087 S3: a lone directory grants files no analysis read, so nothing
/// shows it is one group (decided for the S3 checkpoint).
#[tokio::test]
async fn a_lone_directory_is_delegated() {
    let harness = guarded_harness(None, "");

    let result = harness.tool.call(call_args(json!(["src/"]))).await;

    assert!(matches!(result, ToolResult::Text(_)), "{result:?}");
    assert_eq!(submitted_ids(&harness.runtime).len(), 1);
}

/// I-087 S3: a turn rooted below the repository hears its files named as
/// it names them, while the coupling is asked in the repository's names.
#[tokio::test]
async fn a_refusal_names_files_as_the_turn_does() {
    let coupling = scripted(&[("sub/a.rs", "sub/b.rs")]);
    let harness = guarded_harness(Some(coupling.clone()), "sub");

    let refused = refusal_of(harness.tool.call(call_args(json!(["a.rs", "b.rs"]))).await);

    assert!(
        refused.contains("its targets `a.rs`, `b.rs` must change together (`a.rs` uses `b.rs`)"),
        "{refused}"
    );
    assert_eq!(
        *coupling.asked.lock().unwrap(),
        [vec!["sub/a.rs".to_owned(), "sub/b.rs".to_owned()]]
    );
}

/// I-087 S3: a paired peer's delegation is not guarded, as its agent
/// cannot edit this daemon's files.
#[tokio::test]
async fn a_peers_delegation_of_one_file_runs() {
    let (repository, runtime, pipeline) = guarded_pipeline(None);
    let (delegating, _) = turn(repository.path(), delegating_grant());

    let report = pipeline
        .run_for_peer(
            delegating.overlay,
            "peer:node".into(),
            &call_args(json!(["src/lib.rs"])),
        )
        .await;

    assert!(report.is_ok(), "{report:?}");
    assert_eq!(submitted_ids(&runtime).len(), 1);
}
