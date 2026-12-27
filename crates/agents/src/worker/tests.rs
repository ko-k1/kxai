use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use chrono::Utc;
use koteli_core::agent::AgentBehavior;
use koteli_core::event::{EventBus, EventCursor};
use koteli_core::message::Mailbox;
use koteli_core::model::{Conversation, Response, SamplingBackend};
use koteli_core::repository::{Repository, WorkspaceRepository};
use koteli_core::tool::ToolCall;
use koteli_shared::error::{LLMError, ProviderErrorKind};
use koteli_shared::event::{ChangeType, Event};
use koteli_shared::id::{AgentId, TaskId};
use koteli_shared::task::{
    ContextKind, ContextRef, Scope, Task, TaskBudget, TaskState, ToolPermissions,
};

use crate::test_support::TestRepository;
use crate::{build_code_system_prompt, code_repository_tools};
use serde_json::json;

use super::{
    CodeBehaviorFactory, CodeModelContext, CodeWorkerAgent, CodeWorkerBuildError, CodeWorkerInput,
    WorkerClock,
};

struct ScriptedBackend {
    responses: Mutex<VecDeque<Result<Response, LLMError>>>,
    conversations: Mutex<Vec<Conversation>>,
}

struct ScriptedClock {
    instants: Mutex<VecDeque<Instant>>,
}

impl ScriptedClock {
    fn new(instants: impl IntoIterator<Item = Instant>) -> Self {
        Self {
            instants: Mutex::new(instants.into_iter().collect()),
        }
    }
}

impl WorkerClock for ScriptedClock {
    fn now(&self) -> Instant {
        self.instants
            .lock()
            .unwrap()
            .pop_front()
            .expect("scripted clock exhausted")
    }
}

impl ScriptedBackend {
    fn new(responses: Vec<Response>) -> Self {
        Self::with_results(responses.into_iter().map(Ok).collect())
    }

    fn with_results(responses: Vec<Result<Response, LLMError>>) -> Self {
        Self {
            responses: Mutex::new(responses.into()),
            conversations: Mutex::new(Vec::new()),
        }
    }
}

#[async_trait]
impl SamplingBackend for ScriptedBackend {
    async fn think(&self, conversation: Conversation) -> Result<Response, LLMError> {
        // WHY: most scripts test something other than writing and end in
        // prose with no file written; once spent, the worker's one push-back
        // (I-025) is answered by repeating the last answer, billing nothing,
        // as a model that ignores it would. The push-back tests script their
        // own answers.
        let ignored = match conversation.messages.as_slice() {
            [.., answer, push_back]
                if push_back
                    .content
                    .starts_with("You have not written any file") =>
            {
                Some(answer.content.clone())
            }
            _ => None,
        };
        self.conversations.lock().unwrap().push(conversation);
        let next = self.responses.lock().unwrap().pop_front();
        match (next, ignored) {
            (Some(response), _) => response,
            (None, Some(answer)) => Ok(response(&answer, 0, vec![])),
            (None, None) => Err(LLMError::InvalidResponse {
                reason: "no scripted response".into(),
            }),
        }
    }
}

fn response(content: &str, token_usage: u64, tool_calls: Vec<ToolCall>) -> Response {
    Response {
        content: content.into(),
        reasoning: String::new(),
        reasoning_signature: None,
        provider_state: None,
        token_usage,
        usage: koteli_shared::context::LlmUsage {
            status: koteli_shared::context::LlmUsageStatus::Exact,
            total_tokens: Some(token_usage),
            ..Default::default()
        },
        tool_calls,
    }
}

fn tool_call(name: &str, args: serde_json::Value) -> ToolCall {
    tool_call_with_id(&format!("call_{name}"), name, args)
}

fn tool_call_with_id(id: &str, name: &str, args: serde_json::Value) -> ToolCall {
    ToolCall {
        id: id.into(),
        name: name.into(),
        args,
    }
}

fn task(path: &str) -> Task {
    Task {
        id: TaskId::new(),
        description: "test task".into(),
        kind: "implement".into(),
        state: TaskState::Pending,
        priority: 0,
        dependencies: vec![],
        owner: None,
        context_refs: vec![ContextRef {
            kind: ContextKind::File,
            id: path.into(),
            scope: Scope::ReadWrite,
        }],
        budget: TaskBudget::default(),
        created_at: Utc::now(),
        deadline: None,
        agent_profile: None,
        model: None,
        model_profile: None,
        tool_permissions: ToolPermissions::default(),
        retry_feedback: Vec::new(),
        brief: Default::default(),
        session: None,
        parent: None,
        resumes: None,
    }
}

async fn run_worker(
    task: Task,
    backend: Arc<dyn SamplingBackend>,
    repo: Arc<TestRepository>,
) -> (koteli_core::agent::AgentOutput, EventBus) {
    let agent_id = AgentId::new();
    let agent = build_worker(task, agent_id, backend, repo).await.unwrap();
    let mut mailbox = Mailbox::new(agent_id);
    let bus = EventBus::new();
    let output = agent.execute(&mut mailbox, &bus).await.unwrap();
    (output, bus)
}

async fn build_worker(
    task: Task,
    agent_id: AgentId,
    backend: Arc<dyn SamplingBackend>,
    repo: Arc<TestRepository>,
) -> Result<CodeWorkerAgent, CodeWorkerBuildError> {
    build_worker_with_factory(
        task,
        agent_id,
        backend,
        repo,
        CodeBehaviorFactory::default(),
    )
    .await
}

async fn build_worker_with_factory(
    task: Task,
    agent_id: AgentId,
    backend: Arc<dyn SamplingBackend>,
    repo: Arc<TestRepository>,
    factory: CodeBehaviorFactory,
) -> Result<CodeWorkerAgent, CodeWorkerBuildError> {
    factory
        .create(worker_input(task, agent_id, backend, repo))
        .await
}

fn worker_input(
    task: Task,
    agent_id: AgentId,
    backend: Arc<dyn SamplingBackend>,
    repo: Arc<TestRepository>,
) -> CodeWorkerInput {
    let writable_paths = if task.tool_permissions.write {
        task.writable_paths()
    } else {
        Vec::new()
    };
    let repository: Arc<dyn Repository> = Arc::new(WorkspaceRepository::new(repo));
    let tools = code_repository_tools(
        repository.clone(),
        task.tool_permissions.read,
        writable_paths,
    );
    let model = CodeModelContext::new(
        backend,
        "test-model".into(),
        build_code_system_prompt(&task.target_paths()),
        None,
    );
    CodeWorkerInput::new(task, agent_id, repository, tools, model)
}

async fn worker_build_error(task: Task, repo: Arc<TestRepository>) -> CodeWorkerBuildError {
    match build_worker(
        task,
        AgentId::new(),
        Arc::new(ScriptedBackend::new(Vec::new())),
        repo,
    )
    .await
    {
        Ok(_) => panic!("invalid worker input unexpectedly built a code worker"),
        Err(error) => error,
    }
}

#[tokio::test]
async fn worker_returns_text_response() {
    let repo = Arc::new(TestRepository::new());
    repo.write_file(&PathBuf::from("src/lib.rs"), b"pub fn old() {}")
        .await
        .unwrap();
    let backend = Arc::new(ScriptedBackend::new(vec![response("done", 7, vec![])]));

    let (output, bus) = run_worker(task("src/lib.rs"), backend, repo).await;

    assert_eq!(output.reasoning, "done");
    assert_eq!(output.token_usage, 7);
    assert!(output.changes.is_empty());
    assert_eq!(output.model, "test-model");

    let events = bus.replay(EventCursor::START).await.unwrap().records;
    let telemetry = events
        .iter()
        .find_map(|record| match &record.event {
            Event::LLMCallCompleted { telemetry, .. } => Some(telemetry),
            _ => None,
        })
        .expect("worker LLM telemetry event");
    assert_eq!(telemetry.manifest.purpose, "worker");
    assert!(telemetry.manifest.components.iter().any(|component| {
        component.source_label == "message:0:worker_task_description"
            && component.trust == koteli_shared::context::ContextTrust::UserInstruction
    }));
    assert!(telemetry.manifest.components.iter().any(|component| {
        component
            .source_label
            .contains("repository_file:src/lib.rs")
            && component.trust == koteli_shared::context::ContextTrust::UntrustedData
    }));
}

#[tokio::test]
async fn a_worker_adds_each_model_call_to_its_attempt_usage() {
    let repo = Arc::new(TestRepository::new());
    repo.write_file(&PathBuf::from("src/lib.rs"), b"pub fn old() {}")
        .await
        .unwrap();
    let agent_id = AgentId::new();
    let with_input = |mut response: Response, input: u64| {
        response.usage.input_tokens = Some(input);
        response.usage.cached_input_tokens = Some(input / 2);
        response
    };
    let backend = Arc::new(ScriptedBackend::new(vec![
        with_input(
            response(
                "",
                30,
                vec![tool_call(
                    "read_file",
                    serde_json::json!({"path": "src/lib.rs"}),
                )],
            ),
            1_800,
        ),
        with_input(response("done", 7, vec![]), 2_000),
    ]));
    let agent = CodeBehaviorFactory::default()
        .create(worker_input(task("src/lib.rs"), agent_id, backend, repo))
        .await
        .unwrap();
    let mut mailbox = Mailbox::new(agent_id);

    agent.execute(&mut mailbox, &EventBus::new()).await.unwrap();

    let usage = mailbox.usage().snapshot();
    assert_eq!(usage.model.as_deref(), Some("test-model"));
    // The third call answers the push-back: the script writes no file.
    assert_eq!((usage.model_calls, usage.tool_calls), (3, 1));
    assert_eq!(usage.first_call_input_tokens, Some(1_800));
    assert_eq!(usage.input_tokens, 3_800);
    assert_eq!(usage.cached_input_tokens, 1_900);
}

#[tokio::test]
async fn a_worker_may_not_spend_the_tokens_it_gave_its_sub_tasks() {
    let run = |reserve: u64| async move {
        let repo = Arc::new(TestRepository::new());
        repo.write_file(&PathBuf::from("src/lib.rs"), b"pub fn old() {}")
            .await
            .unwrap();
        let mut budgeted = task("src/lib.rs");
        budgeted.budget.max_tokens = 100;
        let meter = Arc::new(koteli_core::tool_loop::TokenMeter::default());
        assert_eq!(meter.reserve(100, |_| Some(reserve)), Ok(reserve));
        let agent_id = AgentId::new();
        let backend = Arc::new(ScriptedBackend::new(vec![response("done", 50, vec![])]));
        let agent = CodeBehaviorFactory::default()
            .create(worker_input(budgeted, agent_id, backend, repo).with_meter(meter.clone()))
            .await
            .unwrap();
        let result = agent
            .execute(&mut Mailbox::new(agent_id), &EventBus::new())
            .await;
        (result, meter)
    };

    let (spent_half, meter) = run(40).await;
    assert!(spent_half.is_ok(), "50 spent and 40 given fit in 100");
    assert_eq!(meter.spent(), 50, "the worker's loop records its spend");

    let (over, _) = run(60).await;
    assert!(
        matches!(
            over,
            Err(koteli_shared::error::SystemError::Task(
                koteli_shared::error::TaskError::BudgetExceeded {
                    kind: koteli_shared::error::BudgetKind::Tokens,
                    limit: 100,
                    actual: 110,
                }
            ))
        ),
        "{over:?}"
    );
}

/// I-083 F39 (the user's choice of 2026-12-03): live, a worker's crate
/// built when the budget ran out on one more call, and the whole change was
/// discarded unvalidated; a change made before the budget ran out goes on
/// to validation, which still rejects anything broken.
#[tokio::test]
async fn a_worker_out_of_budget_hands_on_the_change_it_made() {
    let repo = Arc::new(TestRepository::new());
    let mut budgeted = task("src/new.rs");
    budgeted.budget.max_tokens = 100;
    let backend = Arc::new(ScriptedBackend::new(vec![
        response(
            "creating",
            60,
            vec![tool_call(
                "write_file",
                json!({"path": "src/new.rs", "content": "pub fn new_item() {}\n"}),
            )],
        ),
        response(
            "running the tests",
            60,
            vec![tool_call("read_file", json!({"path": "src/new.rs"}))],
        ),
    ]));

    let (output, _) = run_worker(budgeted, backend, repo).await;

    assert_eq!(output.changes.len(), 1);
    assert_eq!(output.changes[0].path, "src/new.rs");
    assert_eq!(output.changes[0].new_content, b"pub fn new_item() {}\n");
    assert_eq!(output.token_usage, 120);
    assert!(
        output.reasoning.contains("token budget ran out"),
        "{}",
        output.reasoning
    );
}

/// T-502: the change a worker proposes is what its file holds, the final
/// newline `write_file` added included, not the text of its call.
#[tokio::test]
async fn a_workers_change_is_the_file_it_wrote() {
    let repo = Arc::new(TestRepository::new());
    let backend = Arc::new(ScriptedBackend::new(vec![
        response(
            "creating",
            5,
            vec![tool_call(
                "write_file",
                json!({"path": "src/new.rs", "content": "pub fn new_item() {}"}),
            )],
        ),
        response("done", 3, vec![]),
    ]));

    let (output, _) = run_worker(task("src/new.rs"), backend, repo).await;

    assert_eq!(output.changes.len(), 1);
    assert_eq!(output.changes[0].new_content, b"pub fn new_item() {}\n");
}

#[tokio::test]
async fn worker_latency_uses_the_injected_monotonic_clock() {
    let repo = Arc::new(TestRepository::new());
    repo.write_file(&PathBuf::from("src/lib.rs"), b"pub fn old() {}")
        .await
        .unwrap();
    let backend = Arc::new(ScriptedBackend::new(vec![response("done", 7, vec![])]));
    let started = Instant::now();
    let clock = Arc::new(ScriptedClock::new([
        started,
        started + Duration::from_millis(1_234),
    ]));
    let agent_id = AgentId::new();
    let agent = build_worker_with_factory(
        task("src/lib.rs"),
        agent_id,
        backend,
        repo,
        CodeBehaviorFactory::new(clock),
    )
    .await
    .unwrap();
    let mut mailbox = Mailbox::new(agent_id);
    let bus = EventBus::new();

    let output = agent.execute(&mut mailbox, &bus).await.unwrap();

    assert_eq!(output.latency_ms, 1_234);
    let events = bus.replay(EventCursor::START).await.unwrap().records;
    assert!(events.iter().any(|record| {
        matches!(
            record.event,
            Event::AIThinkCompleted {
                latency_ms: 1_234,
                ..
            }
        )
    }));
}

#[tokio::test]
async fn worker_executes_tool_call() {
    let repo = Arc::new(TestRepository::new());
    repo.write_file(&PathBuf::from("src/lib.rs"), b"pub fn old() {}")
        .await
        .unwrap();
    let backend = Arc::new(ScriptedBackend::new(vec![
        response(
            "checking",
            5,
            vec![tool_call("read_file", json!({"path": "src/lib.rs"}))],
        ),
        response("read done", 3, vec![]),
    ]));

    let (output, bus) = run_worker(task("src/lib.rs"), backend, repo).await;

    assert_eq!(output.reasoning, "read done");
    assert_eq!(output.token_usage, 8);
    assert!(output.changes.is_empty());
    let events = bus.replay(EventCursor::START).await.unwrap().records;
    assert!(events.iter().any(|record| {
        matches!(
            &record.event,
            Event::AgentNodeToolCall { tool, result, .. }
                if tool == "read_file" && result.contains("pub fn old")
        )
    }));
    // One completion per run, carrying the whole run's tokens and the
    // final reasoning: token totals add these up.
    let completions: Vec<_> = events
        .iter()
        .filter_map(|record| match record.event {
            Event::AIThinkCompleted { token_usage, .. } => {
                Some((token_usage, record.reasoning.as_deref()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(completions, [(8, Some("read done"))]);
}

#[tokio::test]
async fn worker_succeeds_after_tool_turn_continuation() {
    let repo = Arc::new(TestRepository::new());
    repo.write_file(&PathBuf::from("src/lib.rs"), b"pub fn old() {}")
        .await
        .unwrap();

    let mut responses = Vec::new();
    for turn in 0..25 {
        responses.push(response(
            &format!("checking {turn}"),
            1,
            // WHY a new write each turn: a repeated call, or turns without
            // an edit, stall the attempt (I-083 F33); these tests count turns.
            vec![tool_call_with_id(
                &format!("call_{turn}"),
                "write_file",
                json!({"path": "src/lib.rs", "content": format!("pub fn v{turn}() {{}}")}),
            )],
        ));
    }
    responses.push(response("completed after continuation", 1, vec![]));
    let backend = Arc::new(ScriptedBackend::new(responses));
    let (output, _) = run_worker(task("src/lib.rs"), backend.clone(), repo).await;

    assert_eq!(output.reasoning, "completed after continuation");
    assert_eq!(output.token_usage, 26);
    assert_eq!(backend.conversations.lock().unwrap().len(), 26);
}

#[tokio::test]
async fn worker_errors_when_total_turn_guard_is_exhausted() {
    let repo = Arc::new(TestRepository::new());
    repo.write_file(&PathBuf::from("src/lib.rs"), b"pub fn old() {}")
        .await
        .unwrap();

    let mut responses = Vec::new();
    for turn in 0..200 {
        responses.push(response(
            &format!("checking {turn}"),
            1,
            // WHY a new write each turn: a repeated call, or turns without
            // an edit, stall the attempt (I-083 F33); these tests count turns.
            vec![tool_call_with_id(
                &format!("call_{turn}"),
                "write_file",
                json!({"path": "src/lib.rs", "content": format!("pub fn v{turn}() {{}}")}),
            )],
        ));
    }
    let backend = Arc::new(ScriptedBackend::new(responses));
    let task = task("src/lib.rs");
    let agent_id = AgentId::new();
    let agent = build_worker(task, agent_id, backend.clone(), repo)
        .await
        .unwrap();
    let mut mailbox = Mailbox::new(agent_id);
    let bus = EventBus::new();

    let err = agent.execute(&mut mailbox, &bus).await.unwrap_err();

    assert!(
        err.to_string()
            .contains("tool loop exhausted maximum turn guard after 200 model turns")
    );
    assert_eq!(backend.conversations.lock().unwrap().len(), 200);
}

#[tokio::test]
async fn worker_denies_out_of_scope_write() {
    let repo = Arc::new(TestRepository::new());
    repo.write_file(&PathBuf::from("src/lib.rs"), b"pub fn old() {}")
        .await
        .unwrap();
    let backend = Arc::new(ScriptedBackend::new(vec![
        response(
            "writing",
            5,
            vec![tool_call(
                "write_file",
                json!({"path": "src/other.rs", "content": "pub fn other() {}"}),
            )],
        ),
        response("blocked", 1, vec![]),
    ]));

    let (output, bus) = run_worker(task("src/lib.rs"), backend, repo.clone()).await;

    assert!(output.changes.is_empty());
    assert!(!repo.exists(&PathBuf::from("src/other.rs")).await.unwrap());
    let events = bus.replay(EventCursor::START).await.unwrap().records;
    assert!(events.iter().any(|record| {
        matches!(
            &record.event,
            Event::AgentNodeToolCall { tool, result, .. }
                if tool == "write_file" && result.contains("not in the writable scope")
        )
    }));
}

#[tokio::test]
async fn worker_reports_unknown_tool() {
    let repo = Arc::new(TestRepository::new());
    repo.write_file(&PathBuf::from("src/lib.rs"), b"pub fn old() {}")
        .await
        .unwrap();
    let backend = Arc::new(ScriptedBackend::new(vec![
        response(
            "mystery",
            2,
            vec![tool_call("unknown_tool", json!({"path": "src/lib.rs"}))],
        ),
        response("recovered", 1, vec![]),
    ]));

    let (output, bus) = run_worker(task("src/lib.rs"), backend, repo).await;

    assert_eq!(output.reasoning, "recovered");
    let events = bus.replay(EventCursor::START).await.unwrap().records;
    assert!(events.iter().any(|record| {
        matches!(
            &record.event,
            Event::AgentNodeToolCall { tool, result, .. }
                if tool == "unknown_tool" && result.contains("unknown tool")
        )
    }));
}

#[tokio::test]
async fn worker_tracks_created_output_change() {
    let repo = Arc::new(TestRepository::new());
    let backend = Arc::new(ScriptedBackend::new(vec![
        response(
            "creating",
            3,
            vec![tool_call(
                "write_file",
                json!({"path": "src/new.rs", "content": "pub fn new_item() {}\n"}),
            )],
        ),
        response("created", 2, vec![]),
    ]));

    let (output, _) = run_worker(task("src/new.rs"), backend, repo.clone()).await;

    assert_eq!(output.reasoning, "created");
    assert_eq!(output.changes.len(), 1);
    assert_eq!(output.changes[0].path, "src/new.rs");
    assert_eq!(output.changes[0].new_content, b"pub fn new_item() {}\n");
    assert_eq!(output.changes[0].change_type, ChangeType::Create);
    assert!(!repo.exists(&PathBuf::from("src/new.rs")).await.unwrap());
}

#[tokio::test]
async fn a_worker_that_answers_without_writing_is_asked_once_to_write_its_change() {
    let repo = Arc::new(TestRepository::new());
    let backend = Arc::new(ScriptedBackend::new(vec![
        response("add `new_item` to src/new.rs", 3, vec![]),
        response(
            "writing",
            2,
            vec![tool_call(
                "write_file",
                json!({"path": "src/new.rs", "content": "pub fn new_item() {}\n"}),
            )],
        ),
        response("written", 1, vec![]),
    ]));

    let (output, _) = run_worker(task("src/new.rs"), backend.clone(), repo).await;

    assert_eq!(output.reasoning, "written");
    assert_eq!(output.changes.len(), 1);
    assert_eq!(
        output.token_usage, 6,
        "the push-back's turn is the attempt's"
    );
    let conversations = backend.conversations.lock().unwrap();
    let pushed = &conversations[1].messages.last().unwrap().content;
    assert!(
        pushed.contains("You have not written any file") && pushed.contains("src/new.rs"),
        "{pushed}"
    );
}

#[tokio::test]
async fn a_worker_pushes_back_once_and_then_finishes_without_a_change() {
    let repo = Arc::new(TestRepository::new());
    let backend = Arc::new(ScriptedBackend::new(vec![
        response("add `new_item` to src/new.rs", 3, vec![]),
        response("nothing to write", 2, vec![]),
    ]));

    let (output, _) = run_worker(task("src/new.rs"), backend.clone(), repo).await;

    assert_eq!(output.reasoning, "nothing to write");
    assert!(output.changes.is_empty());
    assert_eq!(backend.conversations.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn worker_tracks_modified_output_without_mutating_shared_repository() {
    let repo = Arc::new(TestRepository::new());
    repo.write_file(&PathBuf::from("src/lib.rs"), b"old")
        .await
        .unwrap();
    let backend = Arc::new(ScriptedBackend::new(vec![
        response(
            "updating",
            3,
            vec![tool_call(
                "write_file",
                json!({"path": "src/lib.rs", "content": "new"}),
            )],
        ),
        response("updated", 2, vec![]),
    ]));

    let (output, _) = run_worker(task("src/lib.rs"), backend, repo.clone()).await;

    assert_eq!(output.changes.len(), 1);
    assert_eq!(output.changes[0].change_type, ChangeType::Modify);
    assert!(output.changes[0].old_hash.is_some());
    assert_eq!(
        repo.read_file(&PathBuf::from("src/lib.rs")).await.unwrap(),
        b"old"
    );
}

#[tokio::test]
async fn worker_tracks_edit_file_output_without_mutating_shared_repository() {
    let repo = Arc::new(TestRepository::new());
    repo.write_file(&PathBuf::from("src/lib.rs"), b"pub fn old() {}\n")
        .await
        .unwrap();
    let backend = Arc::new(ScriptedBackend::new(vec![
        response(
            "editing",
            3,
            vec![tool_call(
                "edit_file",
                json!({
                    "path": "src/lib.rs",
                    "old_text": "old",
                    "new_text": "new"
                }),
            )],
        ),
        response("edited", 2, vec![]),
    ]));

    let (output, _) = run_worker(task("src/lib.rs"), backend, repo.clone()).await;

    assert_eq!(output.changes.len(), 1);
    assert_eq!(output.changes[0].change_type, ChangeType::Modify);
    assert!(output.changes[0].old_hash.is_some());
    assert_eq!(output.changes[0].new_content, b"pub fn new() {}\n");
    assert_eq!(
        repo.read_file(&PathBuf::from("src/lib.rs")).await.unwrap(),
        b"pub fn old() {}\n"
    );
}

#[tokio::test]
async fn worker_build_rejects_non_file_task_shape_with_typed_error() {
    let repo = Arc::new(TestRepository::new());
    let backend = Arc::new(ScriptedBackend::new(vec![response("unused", 1, vec![])]));
    let mut unsupported = task("src/lib.rs");
    unsupported.context_refs[0].kind = ContextKind::Symbol;

    let error = match build_worker(unsupported, AgentId::new(), backend, repo).await {
        Ok(_) => panic!("unsupported context unexpectedly built a code worker"),
        Err(error) => error,
    };

    assert!(matches!(
        error,
        CodeWorkerBuildError::UnsupportedContextKind {
            kind: ContextKind::Symbol,
            ..
        }
    ));
}

#[tokio::test]
async fn worker_build_rejects_empty_description() {
    let mut invalid = task("src/lib.rs");
    invalid.description = " \t".into();

    let error = worker_build_error(invalid, Arc::new(TestRepository::new())).await;

    assert!(matches!(error, CodeWorkerBuildError::EmptyDescription));
}

#[tokio::test]
async fn worker_build_rejects_missing_file_scope() {
    let mut invalid = task("src/lib.rs");
    invalid.context_refs.clear();

    let error = worker_build_error(invalid, Arc::new(TestRepository::new())).await;

    assert!(matches!(error, CodeWorkerBuildError::MissingFileScope));
}

#[tokio::test]
async fn worker_build_rejects_zero_token_budget() {
    let mut invalid = task("src/lib.rs");
    invalid.budget.max_tokens = 0;

    let error = worker_build_error(invalid, Arc::new(TestRepository::new())).await;

    assert!(matches!(error, CodeWorkerBuildError::ZeroTokenBudget));
}

#[tokio::test]
async fn worker_build_rejects_invalid_repository_path_before_execution() {
    let repo = Arc::new(TestRepository::new());
    let backend = Arc::new(ScriptedBackend::new(vec![response("unused", 1, vec![])]));

    let error = match build_worker(task("../outside.rs"), AgentId::new(), backend, repo).await {
        Ok(_) => panic!("invalid repository path unexpectedly built a code worker"),
        Err(error) => error,
    };

    assert!(matches!(
        error,
        CodeWorkerBuildError::InvalidContextPath { .. }
    ));
}

#[tokio::test]
async fn worker_build_rejects_oversized_repository_context() {
    let repo = Arc::new(TestRepository::new());
    repo.write_file(&PathBuf::from("src/large.rs"), &vec![b'x'; 1024 * 1024 + 1])
        .await
        .unwrap();
    let backend = Arc::new(ScriptedBackend::new(vec![response("unused", 1, vec![])]));

    let error = match build_worker(task("src/large.rs"), AgentId::new(), backend, repo).await {
        Ok(_) => panic!("oversized repository context unexpectedly built a code worker"),
        Err(error) => error,
    };

    assert!(matches!(
        error,
        CodeWorkerBuildError::ContextFileTooLarge {
            size: 1_048_577,
            limit: 1_048_576,
            ..
        }
    ));
}

#[tokio::test]
async fn worker_build_rejects_oversized_aggregate_repository_context() {
    const MIB: usize = 1024 * 1024;

    let repo = Arc::new(TestRepository::new());
    let mut invalid = task("src/context_0.rs");
    for index in 1..5 {
        invalid.context_refs.push(ContextRef {
            kind: ContextKind::File,
            id: format!("src/context_{index}.rs"),
            scope: Scope::ReadOnly,
        });
    }
    for index in 0..5 {
        repo.write_file(
            &PathBuf::from(format!("src/context_{index}.rs")),
            &vec![b'x'; MIB],
        )
        .await
        .unwrap();
    }

    let error = worker_build_error(invalid, repo).await;

    assert!(matches!(
        error,
        CodeWorkerBuildError::ContextTotalTooLarge {
            size: 5_242_880,
            limit: 4_194_304,
        }
    ));
}

#[tokio::test]
async fn worker_proposes_changes_to_each_of_several_writable_targets() {
    let repo = Arc::new(TestRepository::new());
    repo.write_file(&PathBuf::from("src/lib.rs"), b"pub fn old() {}\n")
        .await
        .unwrap();
    let backend = Arc::new(ScriptedBackend::new(vec![
        response(
            "changing both",
            3,
            vec![
                tool_call_with_id(
                    "call-lib",
                    "write_file",
                    json!({"path": "src/lib.rs", "content": "pub fn new() { other::helper(); }\n"}),
                ),
                tool_call_with_id(
                    "call-other",
                    "write_file",
                    json!({"path": "src/other.rs", "content": "pub fn helper() {}\n"}),
                ),
                tool_call_with_id(
                    "call-outside",
                    "write_file",
                    json!({"path": "src/third.rs", "content": "pub fn no() {}\n"}),
                ),
            ],
        ),
        response("changed", 2, vec![]),
    ]));
    let mut coupled = task("src/lib.rs");
    coupled.context_refs.push(ContextRef {
        kind: ContextKind::File,
        id: "src/other.rs".into(),
        scope: Scope::ReadWrite,
    });

    let (output, _) = run_worker(coupled, backend, repo.clone()).await;

    let changes: Vec<_> = output
        .changes
        .iter()
        .map(|change| (change.path.as_str(), change.change_type))
        .collect();
    assert_eq!(
        changes,
        vec![
            ("src/lib.rs", ChangeType::Modify),
            ("src/other.rs", ChangeType::Create),
        ]
    );
    assert_eq!(
        repo.read_file(&PathBuf::from("src/lib.rs")).await.unwrap(),
        b"pub fn old() {}\n"
    );
}

#[tokio::test]
async fn provider_failure_is_returned_as_agent_failure() {
    let run = |kind| async move {
        let repo = Arc::new(TestRepository::new());
        repo.write_file(&PathBuf::from("src/lib.rs"), b"old")
            .await
            .unwrap();
        let backend = Arc::new(ScriptedBackend::with_results(vec![Err(
            LLMError::provider_error("test", kind, Some(429), None, "offline"),
        )]));
        let agent_id = AgentId::new();
        let agent = build_worker(task("src/lib.rs"), agent_id, backend, repo)
            .await
            .unwrap();
        agent
            .execute(&mut Mailbox::new(agent_id), &EventBus::new())
            .await
            .unwrap_err()
    };

    // A provider that is only unavailable stays a typed model error.
    let unavailable = run(ProviderErrorKind::RateLimit).await;
    assert!(
        matches!(&unavailable, koteli_shared::error::SystemError::LLM(error) if error.is_provider_unavailable()),
        "{unavailable}"
    );
    // One a retry cannot fix is the agent's failure, as before.
    let refused = run(ProviderErrorKind::Auth).await;
    assert!(
        refused.to_string().contains("backend think error"),
        "{refused}"
    );
    assert!(refused.to_string().contains("offline"));
}

#[tokio::test]
async fn worker_executes_grep_code_tool() {
    let repo = Arc::new(TestRepository::new());
    repo.write_file(
        &PathBuf::from("src/lib.rs"),
        b"pub fn hello() {}\npub fn world() {}\n",
    )
    .await
    .unwrap();
    let backend = Arc::new(ScriptedBackend::new(vec![
        response(
            "searching",
            3,
            vec![tool_call("grep_code", json!({"pattern": "fn hello"}))],
        ),
        response("found", 2, vec![]),
    ]));

    let (output, bus) = run_worker(task("src/lib.rs"), backend, repo).await;

    assert_eq!(output.reasoning, "found");
    assert_eq!(output.token_usage, 5);
    let events = bus.replay(EventCursor::START).await.unwrap().records;
    assert!(events.iter().any(|record| {
        matches!(
            &record.event,
            Event::AgentNodeToolCall { tool, result, .. }
                if tool == "grep_code"
                    && result.contains("src/lib.rs:1: pub fn hello() {}")
        )
    }));
}

#[tokio::test]
async fn worker_grep_code_reports_no_matches() {
    let repo = Arc::new(TestRepository::new());
    repo.write_file(&PathBuf::from("src/lib.rs"), b"pub fn hello() {}\n")
        .await
        .unwrap();
    let backend = Arc::new(ScriptedBackend::new(vec![
        response(
            "searching",
            3,
            vec![tool_call("grep_code", json!({"pattern": "nonexistent"}))],
        ),
        response("no matches", 2, vec![]),
    ]));

    let (output, bus) = run_worker(task("src/lib.rs"), backend, repo).await;

    assert_eq!(output.reasoning, "no matches");
    let events = bus.replay(EventCursor::START).await.unwrap().records;
    assert!(events.iter().any(|record| {
        matches!(
            &record.event,
            Event::AgentNodeToolCall { tool, result, .. }
                if tool == "grep_code" && result.starts_with("No matches; searched all")
        )
    }));
}

#[tokio::test]
async fn worker_grep_code_reports_invalid_regex() {
    let repo = Arc::new(TestRepository::new());
    repo.write_file(&PathBuf::from("src/lib.rs"), b"pub fn hello() {}\n")
        .await
        .unwrap();
    let backend = Arc::new(ScriptedBackend::new(vec![
        response(
            "searching",
            3,
            vec![tool_call("grep_code", json!({"pattern": "[invalid"}))],
        ),
        response("recovered", 2, vec![]),
    ]));

    let (output, bus) = run_worker(task("src/lib.rs"), backend, repo).await;

    assert_eq!(output.reasoning, "recovered");
    let events = bus.replay(EventCursor::START).await.unwrap().records;
    assert!(events.iter().any(|record| {
        matches!(
            &record.event,
            Event::AgentNodeToolCall { tool, result, .. }
                if tool == "grep_code" && result.contains("invalid regex pattern")
        )
    }));
}

#[tokio::test]
async fn worker_grep_code_uses_path_glob_filter() {
    let repo = Arc::new(TestRepository::new());
    repo.write_file(&PathBuf::from("src/lib.rs"), b"pub fn hello() {}\n")
        .await
        .unwrap();
    repo.write_file(&PathBuf::from("README.md"), b"# Hello World\n")
        .await
        .unwrap();
    let backend = Arc::new(ScriptedBackend::new(vec![
        response(
            "searching",
            3,
            vec![tool_call(
                "grep_code",
                json!({"pattern": "hello", "path_glob": "*.rs"}),
            )],
        ),
        response("filtered", 2, vec![]),
    ]));

    let (output, bus) = run_worker(task("src/lib.rs"), backend, repo).await;

    assert_eq!(output.reasoning, "filtered");
    let events = bus.replay(EventCursor::START).await.unwrap().records;
    assert!(events.iter().any(|record| {
        matches!(
            &record.event,
            Event::AgentNodeToolCall { tool, result, .. }
                if tool == "grep_code"
                    && result.contains("lib.rs")
                    && !result.contains("README.md")
        )
    }));
}

/// The `(source, content)` of each message the worker's first model call
/// carried.
async fn first_turn_messages(
    input: CodeWorkerInput,
    backend: Arc<ScriptedBackend>,
) -> Vec<(String, String)> {
    let agent = CodeBehaviorFactory::default().create(input).await.unwrap();
    let mut mailbox = Mailbox::new(AgentId::new());
    agent.execute(&mut mailbox, &EventBus::new()).await.unwrap();
    let conversations = backend.conversations.lock().unwrap();
    conversations[0]
        .messages
        .iter()
        .map(|message| {
            (
                message.source.clone().unwrap_or_default(),
                message.content.clone(),
            )
        })
        .collect()
}

fn position_of(messages: &[(String, String)], source: &str) -> Option<usize> {
    messages.iter().position(|(from, _)| from == source)
}

#[tokio::test]
async fn worker_context_omits_cargo_for_non_code_targets() {
    use koteli_core::repository::Repository as _;
    let repo = Arc::new(TestRepository::new());
    repo.write_file(&PathBuf::from("notes.md"), b"# notes")
        .await
        .unwrap();
    repo.write_file(&PathBuf::from("Cargo.toml"), b"[package]")
        .await
        .unwrap();

    let backend = Arc::new(ScriptedBackend::new(vec![response("done", 1, vec![])]));
    let input = worker_input(task("notes.md"), AgentId::new(), backend.clone(), repo);
    let messages = first_turn_messages(input, backend).await;

    assert_eq!(position_of(&messages, "repository_file:Cargo.toml"), None);
}

#[tokio::test]
async fn worker_context_keeps_cargo_for_rust_targets() {
    use koteli_core::repository::Repository as _;
    let repo = Arc::new(TestRepository::new());
    repo.write_file(&PathBuf::from("src/lib.rs"), b"pub fn old() {}")
        .await
        .unwrap();
    repo.write_file(&PathBuf::from("Cargo.toml"), b"[package]")
        .await
        .unwrap();

    let backend = Arc::new(ScriptedBackend::new(vec![response("done", 1, vec![])]));
    let input = worker_input(task("src/lib.rs"), AgentId::new(), backend.clone(), repo);
    let messages = first_turn_messages(input, backend).await;

    assert!(position_of(&messages, "repository_file:Cargo.toml").is_some());
}

#[tokio::test]
async fn worker_context_carries_the_code_map_after_the_files() {
    let repo = Arc::new(TestRepository::new());
    repo.write_file(&PathBuf::from("src/lib.rs"), b"pub fn old() {}")
        .await
        .unwrap();
    let map = "code map for src/lib.rs: old is called by main";

    let backend = Arc::new(ScriptedBackend::new(vec![response("done", 1, vec![])]));
    let input = worker_input(
        task("src/lib.rs"),
        AgentId::new(),
        backend.clone(),
        repo.clone(),
    )
    .with_code_map(map.into());
    let with_map = first_turn_messages(input, backend).await;

    let backend = Arc::new(ScriptedBackend::new(vec![response("done", 1, vec![])]));
    let input = worker_input(task("src/lib.rs"), AgentId::new(), backend.clone(), repo);
    let without_map = first_turn_messages(input, backend).await;

    let file_at = position_of(&with_map, "repository_file:src/lib.rs").expect("file in context");
    let map_at = position_of(&with_map, "worker_code_map").expect("code map in context");
    assert!(file_at < map_at, "{with_map:?}");
    assert!(with_map[map_at].1.contains(map), "{with_map:?}");
    assert_eq!(with_map.len(), without_map.len() + 1);
    assert_eq!(position_of(&without_map, "worker_code_map"), None);
}

#[tokio::test]
async fn worker_context_carries_the_project_memory_after_the_code_map_only_when_it_may_read() {
    let repo = Arc::new(TestRepository::new());
    repo.write_file(&PathBuf::from("src/lib.rs"), b"pub fn old() {}")
        .await
        .unwrap();
    let memory = "Project memory:\n[failure · unverified · 2026-11-26 · task-1] Tests failed";

    let backend = Arc::new(ScriptedBackend::new(vec![response("done", 1, vec![])]));
    let input = worker_input(
        task("src/lib.rs"),
        AgentId::new(),
        backend.clone(),
        repo.clone(),
    )
    .with_code_map("map".into())
    .with_project_memory(memory.into());
    let messages = first_turn_messages(input, backend).await;

    let map_at = position_of(&messages, "worker_code_map").expect("code map");
    let memory_at = position_of(&messages, "worker_project_memory").expect("project memory");
    assert!(map_at < memory_at, "{messages:?}");
    assert!(
        messages[memory_at]
            .1
            .contains("[failure · unverified · 2026-11-26 · task-1] Tests failed")
    );
    assert!(
        messages[memory_at].1.contains("koteli_untrusted_data"),
        "it is data, not instructions"
    );

    let mut blind = task("src/lib.rs");
    blind.tool_permissions.read = false;
    let backend = Arc::new(ScriptedBackend::new(vec![response("done", 1, vec![])]));
    let input = worker_input(blind, AgentId::new(), backend.clone(), repo)
        .with_project_memory(memory.into());
    let messages = first_turn_messages(input, backend).await;
    assert_eq!(position_of(&messages, "worker_project_memory"), None);
}

#[tokio::test]
async fn worker_context_carries_recent_events_after_the_memory_only_when_it_may_read() {
    let repo = Arc::new(TestRepository::new());
    repo.write_file(&PathBuf::from("src/lib.rs"), b"pub fn old() {}")
        .await
        .unwrap();
    let events = "Recent events about these files:\ntask-1 failed";

    let backend = Arc::new(ScriptedBackend::new(vec![response("done", 1, vec![])]));
    let input = worker_input(
        task("src/lib.rs"),
        AgentId::new(),
        backend.clone(),
        repo.clone(),
    )
    .with_project_memory("Project memory:\nx".into())
    .with_recent_events(events.into());
    let messages = first_turn_messages(input, backend).await;
    let memory_at = position_of(&messages, "worker_project_memory").expect("memory");
    let events_at = position_of(&messages, "worker_recent_events").expect("recent events");
    assert!(memory_at < events_at, "{messages:?}");
    assert!(messages[events_at].1.contains("task-1 failed"));

    let mut blind = task("src/lib.rs");
    blind.tool_permissions.read = false;
    let backend = Arc::new(ScriptedBackend::new(vec![response("done", 1, vec![])]));
    let input = worker_input(blind, AgentId::new(), backend.clone(), repo)
        .with_recent_events(events.into());
    let messages = first_turn_messages(input, backend).await;
    assert_eq!(position_of(&messages, "worker_recent_events"), None);
}

#[tokio::test]
async fn worker_context_preloads_a_large_target_as_an_outline_and_a_small_one_whole() {
    let big: String = (0..400)
        .map(|index| {
            format!(
                "pub fn function_{index}() {{\n    let body = \"{}\";\n}}\n",
                "b".repeat(80)
            )
        })
        .collect();
    assert!(big.len() > 32 * 1024);
    let small = "pub fn small() {}\n";
    let repo = Arc::new(TestRepository::new());
    repo.write_file(&PathBuf::from("src/big.rs"), big.as_bytes())
        .await
        .unwrap();
    repo.write_file(&PathBuf::from("src/small.rs"), small.as_bytes())
        .await
        .unwrap();
    let mut task = task("src/big.rs");
    task.context_refs.push(ContextRef {
        kind: ContextKind::File,
        id: "src/small.rs".into(),
        scope: Scope::ReadWrite,
    });

    let backend = Arc::new(ScriptedBackend::new(vec![response("done", 1, vec![])]));
    let input = worker_input(task, AgentId::new(), backend.clone(), repo);
    let messages = first_turn_messages(input, backend).await;

    let unwrapped = |at: usize| -> String {
        let wrapped: serde_json::Value = serde_json::from_str(&messages[at].1).unwrap();
        wrapped["koteli_untrusted_data"]["content"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let big_at = position_of(&messages, "repository_file:src/big.rs").expect("big target");
    let preloaded = unwrapped(big_at);
    assert!(
        preloaded.starts_with(&format!(
            "file: src/big.rs ({} lines, {} bytes:",
            big.lines().count(),
            big.len()
        )),
        "{preloaded}"
    );
    assert!(preloaded.contains("\n1: pub fn function_0() {\n4: pub fn function_1() {\n"));
    assert!(!preloaded.contains("let body"), "the body is not preloaded");
    let small_at = position_of(&messages, "repository_file:src/small.rs").expect("small target");
    assert_eq!(unwrapped(small_at), format!("file: src/small.rs\n{small}"));
}

#[tokio::test]
async fn worker_context_lists_world_facts_between_the_memory_and_recent_events_with_their_notes() {
    let repo = Arc::new(TestRepository::new());
    repo.write_file(&PathBuf::from("src/lib.rs"), b"pub fn add() {}")
        .await
        .unwrap();
    let facts =
        "Semantic World:\nfunction src/lib.rs::add (block changed at v9): STALE: review failed";
    let notes =
        vec!["STALE: Semantic World (1 definition's latest evidence predates its code)".to_owned()];
    let input = |task: Task, backend: Arc<ScriptedBackend>| {
        worker_input(task, AgentId::new(), backend, repo.clone())
            .with_project_memory("Project memory:\nitem".into())
            .with_recent_events("Recent events:\nline".into())
            .with_world_facts(Some(facts.into()), notes.clone())
    };

    let backend = Arc::new(ScriptedBackend::new(vec![response("done", 1, vec![])]));
    let messages = first_turn_messages(input(task("src/lib.rs"), backend.clone()), backend).await;
    let memory_at = position_of(&messages, "worker_project_memory").expect("memory");
    let world_at = position_of(&messages, "worker_world_facts").expect("world facts");
    let events_at = position_of(&messages, "worker_recent_events").expect("recent events");
    assert!(memory_at < world_at && world_at < events_at, "{messages:?}");
    assert!(
        messages[world_at]
            .1
            .contains("function src/lib.rs::add (block changed at v9)")
    );
    let header = &messages[position_of(&messages, "worker_context_header").unwrap()].1;
    assert!(
        header.contains("STALE: Semantic World (1 definition"),
        "{header}"
    );

    let mut blind = task("src/lib.rs");
    blind.tool_permissions.read = false;
    let backend = Arc::new(ScriptedBackend::new(vec![response("done", 1, vec![])]));
    let messages = first_turn_messages(input(blind, backend.clone()), backend).await;
    assert_eq!(position_of(&messages, "worker_world_facts"), None);
    let header = &messages[position_of(&messages, "worker_context_header").unwrap()].1;
    assert!(!header.contains("Semantic World"), "{header}");
}

#[tokio::test]
async fn worker_context_leaves_out_hints_beyond_its_budget_and_says_so_in_its_header() {
    let repo = Arc::new(TestRepository::new());
    repo.write_file(&PathBuf::from("src/lib.rs"), b"pub fn old() {}")
        .await
        .unwrap();
    // WHY these sizes: the default budget is 64 KiB; the map alone exceeds
    // it, and the memory's lines fit only in part.
    let map = "m".repeat(70 * 1024);
    let item = "x".repeat(1000);
    let memory = format!("Project memory:\n{}", vec![item.as_str(); 80].join("\n"));

    let backend = Arc::new(ScriptedBackend::new(vec![response("done", 1, vec![])]));
    let input = worker_input(task("src/lib.rs"), AgentId::new(), backend.clone(), repo)
        .with_code_map(map.clone())
        .with_project_memory(memory)
        .with_world_version(12)
        .with_unknown_section("recent events", "the journal could not be read".into());
    let messages = first_turn_messages(input, backend).await;

    assert_eq!(
        position_of(&messages, "worker_code_map"),
        None,
        "the map did not fit"
    );
    let header_at = position_of(&messages, "worker_context_header").expect("a header");
    let memory_at = position_of(&messages, "worker_project_memory").expect("part of the memory");
    assert!(header_at < memory_at);
    let header = &messages[header_at].1;
    assert!(
        header.contains("Compiled context at world v12:"),
        "{header}"
    );
    assert!(header.contains("Omitted: code map (budget)"), "{header}");
    assert!(header.contains("Omitted: project memory ("), "{header}");
    assert!(header.contains("of 80 lines; budget)"), "{header}");
    assert!(
        header.contains("UNKNOWN: recent events (the journal could not be read)"),
        "{header}"
    );
    assert!(messages[memory_at].1.len() < 64 * 1024 + 200);
}

// --- steering ----------------------------------------------------------------

use koteli_shared::event::{AgentControlMode, AgentMessageRole, ApprovalState};
use koteli_shared::message::{AgentSteer, Message as MailboxMessage};

/// Sends the next batch of mailbox messages while each model call runs, so
/// the worker sees them at the following boundary.
struct SteeredBackend {
    inner: ScriptedBackend,
    sends: Mutex<VecDeque<Vec<MailboxMessage>>>,
    mailbox: tokio::sync::mpsc::Sender<MailboxMessage>,
}

#[async_trait]
impl SamplingBackend for SteeredBackend {
    async fn think(&self, conversation: Conversation) -> Result<Response, LLMError> {
        let batch = self.sends.lock().unwrap().pop_front().unwrap_or_default();
        for message in batch {
            self.mailbox.try_send(message).unwrap();
        }
        self.inner.think(conversation).await
    }
}

fn steer(action: AgentSteer) -> MailboxMessage {
    MailboxMessage::Steer(action)
}

struct SteeredRun {
    result: Result<koteli_core::agent::AgentOutput, koteli_shared::error::SystemError>,
    events: Vec<Event>,
    backend: Arc<SteeredBackend>,
    waited: Duration,
}

/// Runs a worker on `src/lib.rs` with `before` queued ahead of the run,
/// `during[k]` sent while model call `k` runs, and `later` sent from another
/// task after `delay`.
async fn run_steered(
    responses: Vec<Response>,
    before: Vec<MailboxMessage>,
    during: Vec<Vec<MailboxMessage>>,
    later: Option<(Duration, Vec<MailboxMessage>)>,
) -> SteeredRun {
    let repo = Arc::new(TestRepository::new());
    repo.write_file(&PathBuf::from("src/lib.rs"), b"pub fn old() {}")
        .await
        .unwrap();
    let agent_id = AgentId::new();
    let mut mailbox = Mailbox::new(agent_id);
    let backend = Arc::new(SteeredBackend {
        inner: ScriptedBackend::new(responses),
        sends: Mutex::new(during.into()),
        mailbox: mailbox.sender(),
    });
    let agent = build_worker(task("src/lib.rs"), agent_id, backend.clone(), repo)
        .await
        .unwrap();
    for message in before {
        mailbox.send(message).await.unwrap();
    }
    if let Some((delay, messages)) = later {
        let sender = mailbox.sender();
        tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            for message in messages {
                sender.send(message).await.unwrap();
            }
        });
    }
    let clock = mailbox.wait_clock();
    let bus = EventBus::new();
    let result = agent.execute(&mut mailbox, &bus).await;
    let events = bus
        .replay(EventCursor::START)
        .await
        .unwrap()
        .records
        .into_iter()
        .map(|record| record.event)
        .collect();
    SteeredRun {
        result,
        events,
        backend,
        waited: clock.waited(),
    }
}

fn user_texts(backend: &SteeredBackend, call: usize) -> Vec<String> {
    backend.inner.conversations.lock().unwrap()[call]
        .messages
        .iter()
        .filter(|message| message.role == koteli_core::model::MessageRole::User)
        .map(|message| message.content.clone())
        .collect()
}

fn modes(events: &[Event]) -> Vec<AgentControlMode> {
    events
        .iter()
        .filter_map(|event| match event {
            Event::AgentNodeControl { mode, .. } => Some(*mode),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn the_conversation_is_published_as_messages() {
    let run = run_steered(vec![response("all done", 3, vec![])], vec![], vec![], None).await;
    assert!(run.result.is_ok());
    let roles: Vec<_> = run
        .events
        .iter()
        .filter_map(|event| match event {
            Event::AgentNodeMessage { role, content, .. } => Some((*role, content.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(
        roles.first().map(|(role, _)| *role),
        Some(AgentMessageRole::Task)
    );
    assert_eq!(
        roles.last(),
        Some(&(AgentMessageRole::Assistant, "all done".to_string()))
    );
    assert!(modes(&run.events).is_empty(), "nobody steered it");
}

#[tokio::test]
async fn an_ask_reaches_the_next_model_turn() {
    let run = run_steered(
        vec![response("done", 3, vec![])],
        vec![steer(AgentSteer::Ask {
            text: "keep it short".into(),
        })],
        vec![],
        None,
    )
    .await;
    assert!(run.result.is_ok());
    assert_eq!(user_texts(&run.backend, 0).last().unwrap(), "keep it short");
    assert!(run.events.iter().any(|event| matches!(
        event,
        Event::AgentNodeMessage { role: AgentMessageRole::Human, content, .. } if content == "keep it short"
    )));
}

#[tokio::test]
async fn an_ask_sent_while_the_answer_is_written_continues_the_work() {
    let run = run_steered(
        vec![response("first", 3, vec![]), response("second", 3, vec![])],
        vec![],
        vec![vec![steer(AgentSteer::Ask {
            text: "one more thing".into(),
        })]],
        None,
    )
    .await;
    assert_eq!(run.result.unwrap().reasoning, "second");
    assert_eq!(
        user_texts(&run.backend, 1).last().unwrap(),
        "one more thing"
    );
}

#[tokio::test]
async fn an_interrupt_pauses_until_a_human_asks() {
    let run = run_steered(
        vec![
            response(
                "looking",
                3,
                vec![tool_call("read_file", json!({"path": "src/lib.rs"}))],
            ),
            response("done", 3, vec![]),
        ],
        vec![],
        vec![vec![steer(AgentSteer::Interrupt)]],
        Some((
            Duration::from_millis(60),
            vec![steer(AgentSteer::Ask {
                text: "skip the tests".into(),
            })],
        )),
    )
    .await;
    assert!(run.result.is_ok());
    assert_eq!(
        modes(&run.events),
        vec![
            AgentControlMode::Interrupting,
            AgentControlMode::Paused,
            AgentControlMode::Running
        ]
    );
    // It stopped before the tool call, so the call ran after the resume and
    // the next model turn carries the human's message.
    assert_eq!(
        user_texts(&run.backend, 1).last().unwrap(),
        "skip the tests"
    );
    assert!(run.waited >= Duration::from_millis(40), "{:?}", run.waited);
}

#[tokio::test]
async fn a_controlled_worker_waits_for_each_tool_decision() {
    let run = run_steered(
        vec![
            response(
                "reading",
                3,
                vec![tool_call("read_file", json!({"path": "src/lib.rs"}))],
            ),
            response("done", 3, vec![]),
        ],
        vec![steer(AgentSteer::TakeControl)],
        vec![vec![], vec![steer(AgentSteer::Release)]],
        Some((
            Duration::from_millis(60),
            vec![steer(AgentSteer::Deny {
                call_id: "call_read_file".into(),
                reason: Some("not that file".into()),
            })],
        )),
    )
    .await;
    assert_eq!(run.result.unwrap().reasoning, "done");
    let approvals: Vec<_> = run
        .events
        .iter()
        .filter_map(|event| match event {
            Event::AgentNodeApproval { call_id, state, .. } => Some((call_id.clone(), *state)),
            _ => None,
        })
        .collect();
    assert_eq!(
        approvals,
        vec![
            ("call_read_file".to_string(), ApprovalState::Pending),
            ("call_read_file".to_string(), ApprovalState::Denied),
        ]
    );
    let tool_result = run.backend.inner.conversations.lock().unwrap()[1]
        .messages
        .iter()
        .find(|message| message.role == koteli_core::model::MessageRole::Tool)
        .map(|message| message.content.clone())
        .unwrap();
    assert!(
        tool_result.contains("A human denied this tool call: not that file"),
        "{tool_result}"
    );
    assert_eq!(
        decisions(&run.events),
        vec![(
            koteli_shared::event::DecisionAction::Deny,
            "read_file".to_string(),
            "not that file".to_string()
        )]
    );
    assert!(run.waited >= Duration::from_millis(40), "{:?}", run.waited);
    assert!(!run.events.iter().any(|event| matches!(
        event,
        Event::AgentNodeToolCall { result, .. } if result.contains("pub fn old")
    )));
}

#[tokio::test]
async fn an_approved_call_runs() {
    let run = run_steered(
        vec![
            response(
                "reading",
                3,
                vec![tool_call("read_file", json!({"path": "src/lib.rs"}))],
            ),
            response("done", 3, vec![]),
        ],
        vec![steer(AgentSteer::TakeControl)],
        // The decision arrives before the call reaches the gate.
        vec![
            vec![steer(AgentSteer::Approve {
                call_id: "call_read_file".into(),
            })],
            vec![steer(AgentSteer::Release)],
        ],
        None,
    )
    .await;
    assert!(run.result.is_ok());
    assert!(run.events.iter().any(|event| matches!(
        event,
        Event::AgentNodeToolCall { result, .. } if result.contains("pub fn old")
    )));
    assert!(run.events.iter().any(|event| matches!(
        event,
        Event::AgentNodeApproval {
            state: ApprovalState::Approved,
            ..
        }
    )));
    assert_eq!(
        decisions(&run.events),
        vec![(
            koteli_shared::event::DecisionAction::Approve,
            "read_file".to_string(),
            String::new()
        )]
    );
}

/// The security decisions among `events`: action, subject, and reason.
fn decisions(events: &[Event]) -> Vec<(koteli_shared::event::DecisionAction, String, String)> {
    events
        .iter()
        .filter_map(|event| match event {
            Event::SecurityDecision(decision) => {
                assert_eq!(
                    decision.point,
                    koteli_shared::event::DecisionPoint::WorkerApproval
                );
                assert!(decision.task_id.is_some() && decision.agent.is_some());
                Some((
                    decision.action,
                    decision.subject.clone(),
                    decision.reason.clone(),
                ))
            }
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_release_while_a_call_waits_is_recorded_as_a_release() {
    let run = run_steered(
        vec![
            response(
                "reading",
                3,
                vec![tool_call("read_file", json!({"path": "src/lib.rs"}))],
            ),
            response("done", 3, vec![]),
        ],
        vec![steer(AgentSteer::TakeControl)],
        vec![vec![], vec![]],
        Some((Duration::from_millis(60), vec![steer(AgentSteer::Release)])),
    )
    .await;
    assert!(run.result.is_ok());
    assert_eq!(
        decisions(&run.events),
        vec![(
            koteli_shared::event::DecisionAction::Release,
            "read_file".to_string(),
            String::new()
        )]
    );
}

#[tokio::test]
async fn a_controlled_answer_waits_for_the_next_instruction() {
    let run = run_steered(
        vec![
            response("draft", 3, vec![]),
            response("shorter draft", 3, vec![]),
        ],
        vec![steer(AgentSteer::TakeControl)],
        vec![vec![], vec![steer(AgentSteer::Release)]],
        Some((
            Duration::from_millis(60),
            vec![steer(AgentSteer::Ask {
                text: "make it shorter".into(),
            })],
        )),
    )
    .await;
    assert_eq!(run.result.unwrap().reasoning, "shorter draft");
    assert_eq!(
        user_texts(&run.backend, 1).last().unwrap(),
        "make it shorter"
    );
    assert_eq!(
        modes(&run.events),
        vec![
            AgentControlMode::Controlled,
            AgentControlMode::Awaiting,
            AgentControlMode::Controlled,
            AgentControlMode::Running
        ]
    );
}

#[tokio::test]
async fn a_shutdown_while_paused_cancels_the_worker() {
    let run = run_steered(
        vec![response("never", 3, vec![])],
        vec![steer(AgentSteer::Interrupt)],
        vec![],
        Some((Duration::from_millis(40), vec![MailboxMessage::Shutdown])),
    )
    .await;
    let error = run.result.unwrap_err().to_string();
    assert!(error.contains("cancelled"), "{error}");
    assert!(run.backend.inner.conversations.lock().unwrap().is_empty());
}

/// Keeps worker checkpoints in memory.
#[derive(Default)]
struct MemoryCheckpoints(
    Mutex<std::collections::HashMap<TaskId, koteli_core::execution::WorkerCheckpoint>>,
);

#[async_trait]
impl koteli_core::execution::CheckpointStore for MemoryCheckpoints {
    async fn save(
        &self,
        checkpoint: &koteli_core::execution::WorkerCheckpoint,
    ) -> Result<(), koteli_core::execution::CheckpointStoreError> {
        self.0
            .lock()
            .unwrap()
            .insert(checkpoint.task_id, checkpoint.clone());
        Ok(())
    }

    async fn load(
        &self,
        task_id: TaskId,
    ) -> Result<
        Option<koteli_core::execution::WorkerCheckpoint>,
        koteli_core::execution::CheckpointStoreError,
    > {
        Ok(self.0.lock().unwrap().get(&task_id).cloned())
    }

    async fn task_ids(&self) -> Result<Vec<TaskId>, koteli_core::execution::CheckpointStoreError> {
        Ok(self.0.lock().unwrap().keys().copied().collect())
    }

    async fn remove(
        &self,
        task_id: TaskId,
    ) -> Result<(), koteli_core::execution::CheckpointStoreError> {
        self.0.lock().unwrap().remove(&task_id);
        Ok(())
    }
}

#[tokio::test]
async fn each_completed_turn_saves_a_checkpoint_of_the_conversation_and_edits() {
    use koteli_core::repository::content_hash;
    let repo = Arc::new(TestRepository::new());
    repo.write_file(&PathBuf::from("src/lib.rs"), b"pub fn old() {}")
        .await
        .unwrap();
    let backend = Arc::new(ScriptedBackend::new(vec![
        response(
            "",
            5,
            vec![tool_call(
                "write_file",
                json!({"path": "src/lib.rs", "content": "pub fn new() {}"}),
            )],
        ),
        response("done", 3, vec![]),
    ]));
    let store = Arc::new(MemoryCheckpoints::default());
    let task = task("src/lib.rs");
    let task_id = task.id;
    let agent_id = AgentId::new();
    let disputes = Arc::new(koteli_core::dispute::DisputeLedger::new(8));
    disputes.record_unmet(task_id, vec!["Errors are logged".into()]);
    let agent = CodeBehaviorFactory::default()
        .create(
            worker_input(task, agent_id, backend, repo).with_checkpoints(
                store.clone(),
                None,
                Some(disputes.clone()),
            ),
        )
        .await
        .unwrap();

    agent
        .execute(&mut Mailbox::new(agent_id), &EventBus::new())
        .await
        .unwrap();

    let checkpoint = store.0.lock().unwrap()[&task_id].clone();
    assert_eq!(
        checkpoint.disputes,
        disputes.snapshot(task_id),
        "what the last review left open to dispute survives a restart"
    );
    assert_eq!(checkpoint.disputes.unwrap().unmet, ["Errors are logged"]);
    assert_eq!(
        checkpoint.turns, 1,
        "only the turn with tool calls completes one"
    );
    assert_eq!(checkpoint.tokens_spent, 5);
    assert_eq!(checkpoint.files.len(), 1);
    assert_eq!(checkpoint.files[0].content, "pub fn new() {}");
    assert_eq!(
        checkpoint.files[0].old_hash,
        Some(content_hash(b"pub fn old() {}"))
    );
    assert!(
        checkpoint
            .messages
            .iter()
            .any(|message| message.tool_call_id.as_deref() == Some("call_write_file")),
        "the tool's answer is part of the turn"
    );
}

/// Fails every check after a short build.
struct SlowFailingCheck;

#[async_trait::async_trait]
impl koteli_core::validation::ChangeCheck for SlowFailingCheck {
    async fn check_change(
        &self,
        _workspace: &koteli_core::validation::WorkspaceView,
        _task: &Task,
    ) -> Result<koteli_core::validation::ValidationResult, koteli_shared::error::SystemError> {
        tokio::time::sleep(Duration::from_millis(50)).await;
        Ok(koteli_core::validation::ValidationResult::failed(
            "TypeCheck",
            true,
            "src/lib.rs:1:1: error: boom",
        )
        .with_run(koteli_core::validation::CheckRun {
            duration_ms: 50,
            timed_out: false,
            model_tokens: None,
            model_call: None,
        }))
    }
}

#[tokio::test]
async fn a_worker_that_answers_while_its_background_check_fails_gets_one_more_turn_with_the_errors()
{
    let repo = Arc::new(TestRepository::new());
    repo.write_file(&PathBuf::from("src/lib.rs"), b"pub fn old() {}")
        .await
        .unwrap();
    let task = task("src/lib.rs");
    let overlay = Arc::new(WorkspaceRepository::new(repo));
    let repository: Arc<dyn Repository> = overlay.clone();
    let check = Arc::new(crate::CheckChange::new(
        Arc::new(SlowFailingCheck),
        overlay,
        task.clone(),
    ));
    let mut tools = code_repository_tools(repository.clone(), true, task.writable_paths());
    tools.push(check.clone());
    let backend = Arc::new(ScriptedBackend::new(vec![
        response(
            "",
            5,
            vec![
                tool_call(
                    "write_file",
                    json!({"path": "src/lib.rs", "content": "pub fn new() {}"}),
                ),
                tool_call("check_change", json!({"wait": false})),
            ],
        ),
        response("done", 3, vec![]),
        response("fixed", 3, vec![]),
    ]));
    let agent_id = AgentId::new();
    let model = CodeModelContext::new(
        backend.clone(),
        "test-model".into(),
        build_code_system_prompt(&task.target_paths()),
        None,
    );
    let agent = CodeBehaviorFactory::default()
        .create(
            CodeWorkerInput::new(task, agent_id, repository, tools, model)
                .with_background_checks(check.background()),
        )
        .await
        .unwrap();

    agent
        .execute(&mut Mailbox::new(agent_id), &EventBus::new())
        .await
        .unwrap();

    let conversations = backend.conversations.lock().unwrap();
    assert_eq!(
        conversations.len(),
        3,
        "the answer given while the check built got one more turn"
    );
    let last = &conversations[2].messages.last().unwrap().content;
    assert!(
        last.contains("started without waiting: cargo check failed"),
        "{last}"
    );
    assert_eq!(check.used().failed, 1);
}

/// Answers every question with `one hour` after a short delay.
struct AnswersLater;

#[async_trait]
impl koteli_core::human_question::HumanAsker for AnswersLater {
    fn can_ask(&self, _task: &Task) -> bool {
        true
    }

    async fn ask(&self, _task: &Task, _question: &str) -> koteli_core::human_question::HumanReply {
        tokio::time::sleep(Duration::from_millis(50)).await;
        koteli_core::human_question::HumanReply::Answered("one hour".into())
    }
}

#[tokio::test]
async fn a_worker_keeps_working_after_asking_without_waiting_and_gets_the_answer_before_it_ends() {
    let repo = Arc::new(TestRepository::new());
    repo.write_file(&PathBuf::from("src/lib.rs"), b"pub fn old() {}")
        .await
        .unwrap();
    let task = task("src/lib.rs");
    let repository: Arc<dyn Repository> = repo;
    let ask = Arc::new(crate::AskHuman::new(
        task.clone(),
        Arc::new(AnswersLater),
        Arc::new(std::sync::atomic::AtomicU32::new(0)),
    ));
    let mut tools = code_repository_tools(repository.clone(), true, task.writable_paths());
    tools.push(ask.clone());
    let backend = Arc::new(ScriptedBackend::new(vec![
        response(
            "",
            5,
            vec![tool_call(
                "ask_human",
                json!({"question": "minutes or hours?", "wait": false}),
            )],
        ),
        response(
            "",
            5,
            vec![tool_call(
                "write_file",
                json!({"path": "src/lib.rs", "content": "pub fn new() {}"}),
            )],
        ),
        response("done", 3, vec![]),
        response("done, in hours", 3, vec![]),
    ]));
    let agent_id = AgentId::new();
    let model = CodeModelContext::new(
        backend.clone(),
        "test-model".into(),
        build_code_system_prompt(&task.target_paths()),
        None,
    );
    let agent = CodeBehaviorFactory::default()
        .create(
            CodeWorkerInput::new(task, agent_id, repository, tools, model)
                .with_background_answers(ask.background()),
        )
        .await
        .unwrap();

    agent
        .execute(&mut Mailbox::new(agent_id), &EventBus::new())
        .await
        .unwrap();

    let conversations = backend.conversations.lock().unwrap();
    assert_eq!(
        conversations.len(),
        4,
        "it wrote while the question was pending, then got one more turn with the answer"
    );
    assert!(
        conversations[1]
            .messages
            .iter()
            .any(|message| message.content.contains("Asked without waiting")),
        "the tool returned at once"
    );
    let last = &conversations[3].messages.last().unwrap().content;
    assert!(
        last.contains("Answer to the question you asked without waiting (\"minutes or hours?\"): The human answered: one hour"),
        "{last}"
    );
}

#[tokio::test]
async fn a_checkpoint_counts_the_asks_its_conversation_holds_not_the_system_s_notices() {
    let repo = Arc::new(TestRepository::new());
    repo.write_file(&PathBuf::from("src/lib.rs"), b"pub fn old() {}")
        .await
        .unwrap();
    let backend = Arc::new(ScriptedBackend::new(vec![
        response(
            "",
            5,
            vec![tool_call(
                "write_file",
                json!({"path": "src/lib.rs", "content": "pub fn new() {}"}),
            )],
        ),
        response("done", 3, vec![]),
    ]));
    let store = Arc::new(MemoryCheckpoints::default());
    let task = task("src/lib.rs");
    let task_id = task.id;
    let agent_id = AgentId::new();
    let agent = CodeBehaviorFactory::default()
        .create(
            worker_input(task, agent_id, backend.clone(), repo).with_checkpoints(
                store.clone(),
                None,
                None,
            ),
        )
        .await
        .unwrap();
    let mut mailbox = Mailbox::new(agent_id);
    for message in [
        steer(AgentSteer::Ask {
            text: "first ask".into(),
        }),
        steer(AgentSteer::Ask {
            text: "second ask".into(),
        }),
        steer(AgentSteer::Interrupt),
        steer(AgentSteer::Release),
    ] {
        mailbox.send(message).await.unwrap();
    }

    agent.execute(&mut mailbox, &EventBus::new()).await.unwrap();

    let checkpoint = store.0.lock().unwrap()[&task_id].clone();
    assert_eq!(
        checkpoint.asks_taken, 2,
        "two asks entered the conversation; the other steers are no asks"
    );
    assert!(
        checkpoint
            .messages
            .iter()
            .any(|message| message.content.contains("second ask"))
    );
}

#[tokio::test]
async fn a_resumed_worker_gets_the_asks_its_checkpoint_did_not_hold_before_its_next_turn() {
    use koteli_core::execution::{CHECKPOINT_VERSION, WorkerCheckpoint};
    use koteli_core::tool::ChatMessage;

    let repo = Arc::new(TestRepository::new());
    repo.write_file(&PathBuf::from("src/lib.rs"), b"pub fn old() {}")
        .await
        .unwrap();
    let task = task("src/lib.rs");
    let checkpoint = WorkerCheckpoint {
        checkpoint_version: CHECKPOINT_VERSION,
        asks_taken: 0,
        task_id: TaskId::new(),
        saved_at: Utc::now(),
        turns: 1,
        tokens_spent: 5,
        messages: vec![ChatMessage::user("the earlier prompt")],
        files: Vec::new(),
        handed_off: Vec::new(),
        disputes: None,
    };
    let store = Arc::new(MemoryCheckpoints::default());
    let backend = Arc::new(ScriptedBackend::new(vec![response("done", 2, vec![])]));
    let agent_id = AgentId::new();
    let bus = EventBus::new();
    let agent = CodeBehaviorFactory::default()
        .create(
            worker_input(task, agent_id, backend.clone(), repo)
                .with_checkpoints(store.clone(), None, None)
                .with_resume(checkpoint)
                .with_resumed_asks(vec!["use saturating_add".into()]),
        )
        .await
        .unwrap();

    agent
        .execute(&mut Mailbox::new(agent_id), &bus)
        .await
        .unwrap();

    let sent = backend.conversations.lock().unwrap()[0].messages.clone();
    assert!(
        sent.iter()
            .any(|message| message.content.contains("use saturating_add")),
        "{sent:?}"
    );
    let mut shown = false;
    for record in bus.replay(EventCursor::START).await.unwrap().records {
        if let Event::AgentNodeMessage { content, .. } = &record.event {
            shown |= content.contains("use saturating_add");
        }
    }
    assert!(shown, "the worker's timeline shows the ask");
}

#[tokio::test]
async fn a_worker_resumed_under_a_kept_interrupt_pauses_before_any_model_call_and_hears_of_its_lost_question()
 {
    use koteli_core::execution::{CHECKPOINT_VERSION, ControlRequest, WorkerCheckpoint};
    use koteli_core::tool::ChatMessage;

    let repo = Arc::new(TestRepository::new());
    repo.write_file(&PathBuf::from("src/lib.rs"), b"pub fn old() {}")
        .await
        .unwrap();
    let mut asked = ChatMessage::assistant(String::new());
    asked.tool_calls = vec![koteli_core::model::ToolCall {
        id: "c1".into(),
        name: "ask_human".into(),
        args: json!({"question": "minutes or hours?", "wait": false}),
    }];
    let checkpoint = WorkerCheckpoint {
        checkpoint_version: CHECKPOINT_VERSION,
        asks_taken: 0,
        task_id: TaskId::new(),
        saved_at: Utc::now(),
        turns: 1,
        tokens_spent: 5,
        messages: vec![ChatMessage::user("the earlier prompt"), asked],
        files: Vec::new(),
        handed_off: Vec::new(),
        disputes: None,
    };
    let backend = Arc::new(ScriptedBackend::new(vec![response("done", 2, vec![])]));
    let agent_id = AgentId::new();
    let bus = EventBus::new();
    let agent = CodeBehaviorFactory::default()
        .create(
            worker_input(task("src/lib.rs"), agent_id, backend.clone(), repo)
                .with_resume(checkpoint)
                .with_resumed_control(Some(ControlRequest::Interrupt)),
        )
        .await
        .unwrap();
    let mut mailbox = Mailbox::new(agent_id);
    let sender = mailbox.sender();
    let watched = backend.clone();
    let released = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(80)).await;
        let calls_while_paused = watched.conversations.lock().unwrap().len();
        sender.send(steer(AgentSteer::Release)).await.unwrap();
        calls_while_paused
    });

    agent.execute(&mut mailbox, &bus).await.unwrap();

    assert_eq!(released.await.unwrap(), 0, "no model call while paused");
    let modes: Vec<AgentControlMode> = bus
        .replay(EventCursor::START)
        .await
        .unwrap()
        .records
        .into_iter()
        .filter_map(|record| match record.event {
            Event::AgentNodeControl { mode, .. } => Some(mode),
            _ => None,
        })
        .collect();
    assert!(modes.contains(&AgentControlMode::Paused), "{modes:?}");
    let sent = backend.conversations.lock().unwrap()[0].messages.clone();
    assert!(
        sent.iter().any(|message| message
            .content
            .contains("Your question asked without waiting (\"minutes or hours?\") got no answer before koteli restarted")),
        "{sent:?}"
    );
}

#[tokio::test]
async fn a_resumed_worker_continues_the_conversation_and_keeps_the_restored_edit() {
    use koteli_core::execution::{CHECKPOINT_VERSION, CheckpointFile, WorkerCheckpoint};
    use koteli_core::repository::content_hash;
    use koteli_core::tool::ChatMessage;

    let repo = Arc::new(TestRepository::new());
    repo.write_file(&PathBuf::from("src/lib.rs"), b"pub fn old() {}")
        .await
        .unwrap();
    let task = task("src/lib.rs");
    let checkpoint = WorkerCheckpoint {
        checkpoint_version: CHECKPOINT_VERSION,
        asks_taken: 0,
        task_id: TaskId::new(),
        saved_at: Utc::now(),
        turns: 1,
        tokens_spent: 5,
        messages: vec![ChatMessage::user("the earlier prompt")],
        files: vec![CheckpointFile {
            path: "src/lib.rs".into(),
            old_hash: Some(content_hash(b"pub fn old() {}")),
            content: "pub fn new() {}".into(),
        }],
        handed_off: Vec::new(),
        disputes: None,
    };
    // What the factory does before the worker is built.
    let overlay = Arc::new(WorkspaceRepository::new(repo.clone()));
    overlay
        .write_file(&PathBuf::from("src/lib.rs"), b"pub fn new() {}")
        .await
        .unwrap();
    let backend = Arc::new(ScriptedBackend::new(vec![response("done", 2, vec![])]));
    let agent_id = AgentId::new();
    let repository: Arc<dyn Repository> = overlay;
    let tools = code_repository_tools(repository.clone(), true, task.writable_paths());
    let model = CodeModelContext::new(
        backend.clone(),
        "test-model".into(),
        build_code_system_prompt(&task.target_paths()),
        None,
    );
    let agent = CodeBehaviorFactory::default()
        .create(
            CodeWorkerInput::new(task, agent_id, repository, tools, model).with_resume(checkpoint),
        )
        .await
        .unwrap();

    let output = agent
        .execute(&mut Mailbox::new(agent_id), &EventBus::new())
        .await
        .unwrap();

    let sent = backend.conversations.lock().unwrap()[0].messages.clone();
    assert_eq!(sent[0].content, "the earlier prompt");
    assert!(
        sent.last().unwrap().content.contains("was interrupted"),
        "{:?}",
        sent.last()
    );
    assert_eq!(output.changes.len(), 1);
    assert_eq!(output.changes[0].new_content, b"pub fn new() {}");
    assert_eq!(
        output.changes[0].old_hash,
        Some(content_hash(b"pub fn old() {}")),
        "bound to the committed file, not the restored bytes"
    );
    assert_eq!(output.changes[0].change_type, ChangeType::Modify);
}

#[tokio::test]
async fn a_worker_continuing_after_stale_reads_is_told_what_to_read_again() {
    use koteli_core::execution::{CHECKPOINT_VERSION, WorkerCheckpoint};
    use koteli_core::tool::ChatMessage;

    let repo = Arc::new(TestRepository::new());
    repo.write_file(&PathBuf::from("src/lib.rs"), b"pub fn old() {}")
        .await
        .unwrap();
    let mut task = task("src/lib.rs");
    task.retry_feedback = vec![
        "an older attempt's feedback".into(),
        "reads_unchanged: files this attempt read changed: src/api.rs".into(),
    ];
    let checkpoint = WorkerCheckpoint {
        checkpoint_version: CHECKPOINT_VERSION,
        asks_taken: 0,
        task_id: task.id,
        saved_at: Utc::now(),
        turns: 2,
        tokens_spent: 5,
        messages: vec![ChatMessage::user("the earlier prompt")],
        files: Vec::new(),
        handed_off: Vec::new(),
        disputes: None,
    };
    let backend = Arc::new(ScriptedBackend::new(vec![response("done", 2, vec![])]));
    let agent_id = AgentId::new();
    let repository: Arc<dyn Repository> = Arc::new(WorkspaceRepository::new(repo));
    let tools = code_repository_tools(repository.clone(), true, task.writable_paths());
    let model = CodeModelContext::new(
        backend.clone(),
        "test-model".into(),
        build_code_system_prompt(&task.target_paths()),
        None,
    );
    let agent = CodeBehaviorFactory::default()
        .create(
            CodeWorkerInput::new(task, agent_id, repository, tools, model)
                .with_resume_after_stale_reads(checkpoint),
        )
        .await
        .unwrap();

    agent
        .execute(&mut Mailbox::new(agent_id), &EventBus::new())
        .await
        .unwrap();

    let sent = backend.conversations.lock().unwrap()[0].messages.clone();
    assert_eq!(sent.len(), 3, "{sent:?}");
    assert_eq!(sent[0].content, "the earlier prompt");
    // Only the latest feedback, as data.
    assert!(sent[1].content.contains("src/api.rs"), "{:?}", sent[1]);
    assert!(!sent[1].content.contains("an older attempt"));
    assert_eq!(
        sent[1].trust,
        koteli_shared::context::ContextTrust::UntrustedData
    );
    assert_eq!(sent[1].source.as_deref(), Some("worker_retry_feedback"));
    assert!(
        sent[2].content.contains("could not commit"),
        "{:?}",
        sent[2]
    );
}

/// What a worker's `read_file` of `src/lib.rs` returned, when the file is
/// `pub fn new() {}` but its overlay holds `pub fn old() {}` pinned from
/// an earlier commit, and whether the worker advances that overlay.
async fn read_through_a_pin(advances: bool) -> String {
    let repo = Arc::new(TestRepository::new());
    repo.write_file(&PathBuf::from("src/lib.rs"), b"pub fn new() {}")
        .await
        .unwrap();
    let overlay = Arc::new(WorkspaceRepository::new(repo.clone()));
    assert!(
        overlay
            .pin(
                1,
                &PathBuf::from("src/lib.rs"),
                Some(Arc::from(&b"pub fn old() {}"[..]))
            )
            .unwrap()
    );
    let task = task("src/lib.rs");
    let backend = Arc::new(ScriptedBackend::new(vec![
        response(
            "checking",
            5,
            vec![tool_call("read_file", json!({"path": "src/lib.rs"}))],
        ),
        response("read done", 3, vec![]),
    ]));
    let agent_id = AgentId::new();
    let repository: Arc<dyn Repository> = overlay.clone();
    let tools = code_repository_tools(repository.clone(), true, task.writable_paths());
    let model = CodeModelContext::new(
        backend.clone(),
        "test-model".into(),
        build_code_system_prompt(&task.target_paths()),
        None,
    );
    let mut input = CodeWorkerInput::new(task, agent_id, repository, tools, model);
    if advances {
        input = input.with_pinned_reads(overlay);
    }
    let agent = CodeBehaviorFactory::default().create(input).await.unwrap();
    let bus = EventBus::new();
    agent
        .execute(&mut Mailbox::new(agent_id), &bus)
        .await
        .unwrap();
    bus.replay(EventCursor::START)
        .await
        .unwrap()
        .records
        .into_iter()
        .find_map(|record| match record.event {
            Event::AgentNodeToolCall { tool, result, .. } if tool == "read_file" => Some(result),
            _ => None,
        })
        .expect("the worker read the file")
}

#[tokio::test]
async fn a_worker_with_pinned_reads_advances_them_before_each_model_turn() {
    // The pin from before the turn is dropped, so the turn reads the file
    // as it is when the turn starts.
    let read = read_through_a_pin(true).await;
    assert!(read.contains("pub fn new"), "{read}");

    // Without the advance, the pinned version stays.
    let read = read_through_a_pin(false).await;
    assert!(read.contains("pub fn old"), "{read}");
}

/// A scripted backend during whose first call another task commits
/// `pub fn new() {}` to `src/lib.rs`, pinning the old version into
/// `overlay` first, as the shared repository does.
struct CommitDuringFirstCall {
    inner: ScriptedBackend,
    base: Arc<TestRepository>,
    overlay: Arc<WorkspaceRepository>,
    committed: Mutex<bool>,
}

#[async_trait]
impl SamplingBackend for CommitDuringFirstCall {
    async fn think(&self, conversation: Conversation) -> Result<Response, LLMError> {
        let first = !std::mem::replace(&mut *self.committed.lock().unwrap(), true);
        if first {
            let path = PathBuf::from("src/lib.rs");
            let old = self.base.read_file(&path).await.unwrap();
            self.overlay.pin(1, &path, Some(Arc::from(old))).unwrap();
            self.base
                .write_file(&path, b"pub fn new() {}")
                .await
                .unwrap();
        }
        self.inner.think(conversation).await
    }
}

#[tokio::test]
async fn a_worker_that_read_a_pinned_version_is_told_at_its_next_turn() {
    let repo = Arc::new(TestRepository::new());
    repo.write_file(&PathBuf::from("src/lib.rs"), b"pub fn old() {}")
        .await
        .unwrap();
    let overlay = Arc::new(WorkspaceRepository::new(repo.clone()));
    let task = task("src/lib.rs");
    let backend = Arc::new(CommitDuringFirstCall {
        inner: ScriptedBackend::new(vec![
            response(
                "checking",
                5,
                vec![tool_call("read_file", json!({"path": "src/lib.rs"}))],
            ),
            response("read done", 3, vec![]),
        ]),
        base: repo.clone(),
        overlay: overlay.clone(),
        committed: Mutex::new(false),
    });
    let agent_id = AgentId::new();
    let repository: Arc<dyn Repository> = overlay.clone();
    let tools = code_repository_tools(repository.clone(), true, task.writable_paths());
    let model = CodeModelContext::new(
        backend.clone(),
        "test-model".into(),
        build_code_system_prompt(&task.target_paths()),
        None,
    );
    let agent = CodeBehaviorFactory::default()
        .create(
            CodeWorkerInput::new(task, agent_id, repository, tools, model)
                .with_pinned_reads(overlay.clone()),
        )
        .await
        .unwrap();
    agent
        .execute(&mut Mailbox::new(agent_id), &EventBus::new())
        .await
        .unwrap();

    let sent = backend.inner.conversations.lock().unwrap().clone();
    // The third answers the push-back: the script writes no file.
    assert_eq!(sent.len(), 3);
    // The turn that started before the commit read the version it started on.
    let tool_result = sent[1]
        .messages
        .iter()
        .find(|message| message.role == koteli_core::tool::ChatRole::Tool)
        .expect("the read's result");
    assert!(
        tool_result.content.contains("pub fn old"),
        "{}",
        tool_result.content
    );
    // The next turn is told that what it read is out of date.
    let notice = sent[1].messages.last().unwrap();
    assert_eq!(notice.role, koteli_core::tool::ChatRole::User);
    assert!(notice.content.contains("src/lib.rs"), "{}", notice.content);
    assert!(
        notice.content.contains("before that commit"),
        "{}",
        notice.content
    );
}

#[tokio::test]
async fn a_resumed_worker_that_fails_at_once_keeps_its_checkpoint() {
    use koteli_core::execution::{CHECKPOINT_VERSION, CheckpointFile, WorkerCheckpoint};
    use koteli_core::repository::content_hash;
    use koteli_core::tool::ChatMessage;

    let repo = Arc::new(TestRepository::new());
    repo.write_file(&PathBuf::from("src/lib.rs"), b"pub fn old() {}")
        .await
        .unwrap();
    let task = task("src/lib.rs");
    let task_id = task.id;
    let resumed = WorkerCheckpoint {
        checkpoint_version: CHECKPOINT_VERSION,
        asks_taken: 0,
        task_id: TaskId::new(),
        saved_at: Utc::now(),
        turns: 2,
        tokens_spent: 7,
        messages: vec![ChatMessage::user("the earlier prompt")],
        files: vec![CheckpointFile {
            path: "src/lib.rs".into(),
            old_hash: Some(content_hash(b"pub fn old() {}")),
            content: "pub fn new() {}".into(),
        }],
        handed_off: Vec::new(),
        disputes: None,
    };
    let overlay = Arc::new(WorkspaceRepository::new(repo.clone()));
    overlay
        .write_file(&PathBuf::from("src/lib.rs"), b"pub fn new() {}")
        .await
        .unwrap();
    // The provider is still unavailable on the resumed attempt's first call.
    let backend = Arc::new(ScriptedBackend::with_results(vec![Err(
        LLMError::provider_error(
            "test",
            ProviderErrorKind::RateLimit,
            Some(429),
            None,
            "busy",
        ),
    )]));
    let store = Arc::new(MemoryCheckpoints::default());
    let agent_id = AgentId::new();
    let repository: Arc<dyn Repository> = overlay;
    let tools = code_repository_tools(repository.clone(), true, task.writable_paths());
    let model = CodeModelContext::new(
        backend,
        "test-model".into(),
        build_code_system_prompt(&task.target_paths()),
        None,
    );
    let agent = CodeBehaviorFactory::default()
        .create(
            CodeWorkerInput::new(task, agent_id, repository, tools, model)
                .with_resume(resumed)
                .with_checkpoints(store.clone(), None, None),
        )
        .await
        .unwrap();

    agent
        .execute(&mut Mailbox::new(agent_id), &EventBus::new())
        .await
        .unwrap_err();

    let kept = store.0.lock().unwrap()[&task_id].clone();
    assert_eq!(kept.task_id, task_id, "saved under the resumed task");
    assert_eq!((kept.turns, kept.tokens_spent), (2, 7));
    assert_eq!(kept.files[0].content, "pub fn new() {}");
    assert_eq!(kept.messages[0].content, "the earlier prompt");
}

/// Stands in for `spawn_subtask`: stages a sub-task's new `src/child.rs`
/// as the real tool does once the child merged.
struct StagesAChild(Arc<super::StagedWrites>);

#[async_trait]
impl koteli_core::tool::Tool for StagesAChild {
    fn def(&self) -> koteli_core::tool::ToolDef {
        koteli_core::tool::ToolDef {
            name: "spawn_subtask".into(),
            description: "test".into(),
            input_schema: json!({"type": "object"}),
            is_destructive: true,
        }
    }

    async fn call(&self, _: serde_json::Value) -> koteli_core::tool::ToolResult {
        self.0.push(vec![koteli_shared::event::FileChange {
            path: "src/child.rs".into(),
            old_hash: None,
            new_content: b"pub fn child() {}\n".to_vec(),
            change_type: ChangeType::Create,
        }]);
        koteli_core::tool::ToolResult::Text("sub-task merged; staged".into())
    }
}

/// The files a worker that calls `spawn_subtask` once proposes, with or
/// without taking the staged writes into its change list.
async fn changes_after_a_staged_sub_task(takes_staged: bool) -> Vec<String> {
    let repo = Arc::new(TestRepository::new());
    let task = task("src/");
    let backend = Arc::new(ScriptedBackend::new(vec![
        response(
            "handing off",
            5,
            vec![tool_call(
                "spawn_subtask",
                json!({"description": "x", "targets": ["src/child.rs"]}),
            )],
        ),
        response("done", 3, vec![]),
    ]));
    let agent_id = AgentId::new();
    let repository: Arc<dyn Repository> = repo;
    let writes = Arc::new(super::StagedWrites::default());
    let mut tools = code_repository_tools(repository.clone(), true, task.writable_paths());
    tools.push(Arc::new(StagesAChild(writes.clone())));
    let model = CodeModelContext::new(
        backend,
        "test-model".into(),
        build_code_system_prompt(&task.target_paths()),
        None,
    );
    let mut input = CodeWorkerInput::new(task, agent_id, repository, tools, model);
    if takes_staged {
        input = input.with_staged_writes(writes);
    }
    let agent = CodeBehaviorFactory::default().create(input).await.unwrap();
    let output = agent
        .execute(&mut Mailbox::new(agent_id), &EventBus::new())
        .await
        .unwrap();
    output
        .changes
        .into_iter()
        .map(|change| change.path)
        .collect()
}

#[tokio::test]
async fn a_worker_proposes_a_staged_sub_task_change_with_its_own() {
    assert_eq!(
        changes_after_a_staged_sub_task(true).await,
        vec!["src/child.rs".to_owned()]
    );
    // Without the queue the staged change never reaches its commit.
    assert!(changes_after_a_staged_sub_task(false).await.is_empty());
}

const GUIDANCE_SOURCE: &str = "project_instructions:AGENTS.md";

fn guidance() -> koteli_core::tool::ChatMessage {
    koteli_core::tool::ChatMessage::untrusted_user("Run `make check` before done.", GUIDANCE_SOURCE)
}

#[tokio::test]
async fn project_instructions_follow_the_task_on_every_call_and_stay_out_of_the_checkpoint() {
    let repo = Arc::new(TestRepository::new());
    repo.write_file(&PathBuf::from("src/lib.rs"), b"pub fn old() {}")
        .await
        .unwrap();
    let backend = Arc::new(ScriptedBackend::new(vec![
        response(
            "",
            5,
            vec![tool_call(
                "write_file",
                json!({"path": "src/lib.rs", "content": "pub fn new() {}"}),
            )],
        ),
        response("done", 3, vec![]),
    ]));
    let store = Arc::new(MemoryCheckpoints::default());
    let task = task("src/lib.rs");
    let task_id = task.id;
    let agent_id = AgentId::new();
    let agent = CodeBehaviorFactory::default()
        .create(
            worker_input(task, agent_id, backend.clone(), repo)
                .with_checkpoints(store.clone(), None, None)
                .with_project_instructions(guidance()),
        )
        .await
        .unwrap();

    agent
        .execute(&mut Mailbox::new(agent_id), &EventBus::new())
        .await
        .unwrap();

    let conversations = backend.conversations.lock().unwrap();
    assert_eq!(conversations.len(), 2);
    for conversation in conversations.iter() {
        let sent = &conversation.messages;
        assert_eq!(
            sent[0].source.as_deref(),
            Some("worker_task_description"),
            "{sent:?}"
        );
        assert!(
            sent[1].content.contains("Run `make check` before done."),
            "{:?}",
            sent[1]
        );
        assert_eq!(
            sent[1].trust,
            koteli_shared::context::ContextTrust::UntrustedData
        );
        assert_eq!(
            sent.iter()
                .filter(|message| message.source.as_deref() == Some(GUIDANCE_SOURCE))
                .count(),
            1,
            "sent once per call: {sent:?}"
        );
    }
    let checkpoint = store.0.lock().unwrap()[&task_id].clone();
    assert!(
        checkpoint
            .messages
            .iter()
            .all(|message| message.source.as_deref() != Some(GUIDANCE_SOURCE)),
        "a resume reads the file again rather than an old copy"
    );
}

#[tokio::test]
async fn taught_memory_follows_the_instructions_on_every_call_and_stays_out_of_the_checkpoint() {
    use koteli_core::tool::ChatMessage;

    let repo = Arc::new(TestRepository::new());
    repo.write_file(&PathBuf::from("src/lib.rs"), b"pub fn old() {}")
        .await
        .unwrap();
    let backend = Arc::new(ScriptedBackend::new(vec![
        response(
            "",
            5,
            vec![tool_call(
                "write_file",
                json!({"path": "src/lib.rs", "content": "pub fn new() {}"}),
            )],
        ),
        response("done", 3, vec![]),
    ]));
    let store = Arc::new(MemoryCheckpoints::default());
    let task = task("src/lib.rs");
    let task_id = task.id;
    let agent_id = AgentId::new();
    let memory = vec![
        ChatMessage::untrusted_user("- keep functions short", "memory:user"),
        ChatMessage::untrusted_user("- run cargo fmt", "memory:project"),
    ];
    let agent = CodeBehaviorFactory::default()
        .create(
            worker_input(task, agent_id, backend.clone(), repo)
                .with_checkpoints(store.clone(), None, None)
                .with_project_instructions(guidance())
                .with_taught_memory(memory),
        )
        .await
        .unwrap();

    agent
        .execute(&mut Mailbox::new(agent_id), &EventBus::new())
        .await
        .unwrap();

    let conversations = backend.conversations.lock().unwrap();
    assert_eq!(conversations.len(), 2);
    for conversation in conversations.iter() {
        let sources: Vec<Option<&str>> = conversation
            .messages
            .iter()
            .take(4)
            .map(|message| message.source.as_deref())
            .collect();
        assert_eq!(
            sources,
            vec![
                Some("worker_task_description"),
                Some(GUIDANCE_SOURCE),
                Some("memory:user"),
                Some("memory:project"),
            ],
            "the task, the instructions, then the memory: {:?}",
            conversation.messages
        );
        assert!(
            conversation.messages[2..4]
                .iter()
                .all(|message| message.trust == koteli_shared::context::ContextTrust::UntrustedData)
        );
        assert_eq!(
            conversation
                .messages
                .iter()
                .filter(|message| message.source.as_deref() == Some("memory:user"))
                .count(),
            1,
            "sent once per call"
        );
    }
    let checkpoint = store.0.lock().unwrap()[&task_id].clone();
    assert!(
        checkpoint.messages.iter().all(|message| !message
            .source
            .as_deref()
            .unwrap_or("")
            .starts_with("memory:")),
        "a resume reads the files again rather than an old copy"
    );
}

#[tokio::test]
async fn a_resumed_worker_gets_the_project_instructions_it_is_given_now() {
    use koteli_core::execution::{CHECKPOINT_VERSION, WorkerCheckpoint};
    use koteli_core::tool::ChatMessage;

    let repo = Arc::new(TestRepository::new());
    let task = task("src/lib.rs");
    let checkpoint = WorkerCheckpoint {
        checkpoint_version: CHECKPOINT_VERSION,
        asks_taken: 0,
        task_id: task.id,
        saved_at: Utc::now(),
        turns: 1,
        tokens_spent: 5,
        messages: vec![ChatMessage::user("the earlier prompt")],
        files: Vec::new(),
        handed_off: Vec::new(),
        disputes: None,
    };
    let backend = Arc::new(ScriptedBackend::new(vec![response("done", 2, vec![])]));
    let agent_id = AgentId::new();
    let agent = CodeBehaviorFactory::default()
        .create(
            worker_input(task, agent_id, backend.clone(), repo)
                .with_resume(checkpoint)
                .with_project_instructions(guidance()),
        )
        .await
        .unwrap();

    agent
        .execute(&mut Mailbox::new(agent_id), &EventBus::new())
        .await
        .unwrap();

    let sent = backend.conversations.lock().unwrap()[0].messages.clone();
    assert_eq!(sent[0].content, "the earlier prompt");
    assert!(
        sent[1].content.contains("Run `make check` before done."),
        "{:?}",
        sent[1]
    );
}

#[tokio::test]
async fn project_instructions_beyond_the_hint_budget_are_left_out_and_said() {
    let repo = Arc::new(TestRepository::new());
    repo.write_file(&PathBuf::from("src/a.rs"), b"pub fn a() {}")
        .await
        .unwrap();
    let huge =
        koteli_core::tool::ChatMessage::untrusted_user("y".repeat(70 * 1024), GUIDANCE_SOURCE);
    let backend = Arc::new(ScriptedBackend::new(vec![response("done", 2, vec![])]));
    let agent_id = AgentId::new();
    let agent = CodeBehaviorFactory::default()
        .create(
            worker_input(task("src/a.rs"), agent_id, backend.clone(), repo)
                .with_project_instructions(huge),
        )
        .await
        .unwrap();

    agent
        .execute(&mut Mailbox::new(agent_id), &EventBus::new())
        .await
        .unwrap();

    let sent = backend.conversations.lock().unwrap()[0].messages.clone();
    assert!(
        sent.iter()
            .all(|message| message.source.as_deref() != Some(GUIDANCE_SOURCE)),
        "the instructions were left out"
    );
    assert!(sent.iter().any(|message| {
        message
            .content
            .contains("Omitted: project instructions (budget)")
    }));
}

#[tokio::test]
async fn a_worker_past_most_of_its_token_budget_is_told_once_to_write_now() {
    let repo = Arc::new(TestRepository::new());
    let write = |content: &str| {
        vec![tool_call(
            "write_file",
            json!({"path": "src/new.rs", "content": content}),
        )]
    };
    let backend = Arc::new(ScriptedBackend::new(vec![
        response("first", 50, write("pub fn a() {}\n")),
        response("second", 35, write("pub fn b() {}\n")),
        response("third", 5, write("pub fn c() {}\n")),
        response("written", 1, vec![]),
    ]));
    let mut budgeted = task("src/new.rs");
    budgeted.budget.max_tokens = 100;

    let (output, _) = run_worker(budgeted, backend.clone(), repo).await;

    assert_eq!(output.reasoning, "written");
    let conversations = backend.conversations.lock().unwrap();
    let warnings = |index: usize| {
        conversations[index]
            .messages
            .iter()
            .filter(|message| message.content.starts_with("You have used"))
            .map(|message| message.content.clone())
            .collect::<Vec<_>>()
    };
    assert!(warnings(1).is_empty(), "50 of 100 is below the threshold");
    let told = warnings(2);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(
        told[0].contains("85 of this attempt's 100 tokens")
            && told[0].contains("Write your change"),
        "{}",
        told[0]
    );
    assert_eq!(warnings(3).len(), 1, "told once, not again at 90");
}

#[tokio::test]
async fn a_worker_that_repeats_one_call_fails_stalled_before_its_next_model_call() {
    let repo = Arc::new(TestRepository::new());
    repo.write_file(&PathBuf::from("src/lib.rs"), b"pub fn old() {}")
        .await
        .unwrap();
    let read = || {
        response(
            "",
            3,
            vec![tool_call("read_file", json!({"path": "src/lib.rs"}))],
        )
    };
    let backend = Arc::new(ScriptedBackend::new(vec![
        read(),
        read(),
        read(),
        response("never asked", 3, vec![]),
    ]));
    let agent_id = AgentId::new();
    let model = CodeModelContext::new(
        backend.clone(),
        "test-model".into(),
        build_code_system_prompt(&["src/lib.rs".into()]),
        None,
    );
    let repository: Arc<dyn Repository> = repo;
    let task = task("src/lib.rs");
    let tools = code_repository_tools(repository.clone(), true, task.writable_paths());
    let agent = CodeBehaviorFactory::default()
        .create(
            CodeWorkerInput::new(task, agent_id, repository, tools, model).with_stall_reroute(true),
        )
        .await
        .unwrap();

    let result = agent
        .execute(&mut Mailbox::new(agent_id), &EventBus::new())
        .await;

    match result {
        Err(koteli_shared::error::SystemError::Agent(
            koteli_shared::error::AgentError::Stalled(reason),
        )) => {
            assert_eq!(reason, "the same read_file call 3 times");
        }
        other => panic!("a stall: {other:?}"),
    }
    assert_eq!(
        backend.conversations.lock().unwrap().len(),
        3,
        "no model call after the stall"
    );
}

/// A worker on `backend` for `src/lib.rs`, with no stronger tier to move a
/// stall to.
async fn worker_with_nowhere_to_move(backend: Arc<ScriptedBackend>) -> (AgentId, CodeWorkerAgent) {
    let repo = Arc::new(TestRepository::new());
    repo.write_file(&PathBuf::from("src/lib.rs"), b"pub fn old() {}")
        .await
        .unwrap();
    let agent_id = AgentId::new();
    let agent = build_worker(task("src/lib.rs"), agent_id, backend, repo)
        .await
        .unwrap();
    (agent_id, agent)
}

fn repeated_read() -> Response {
    response(
        "",
        3,
        vec![tool_call("read_file", json!({"path": "src/lib.rs"}))],
    )
}

/// WHY (I-083 F33, the user's choice of 2026-12-03): live, a worker with no
/// stronger tier repeated one read 50 more times after its stall was seen;
/// told once what it repeats, a model that recovers still finishes.
#[tokio::test]
async fn a_stall_with_no_stronger_tier_is_warned_once_and_may_recover() {
    let backend = Arc::new(ScriptedBackend::new(vec![
        repeated_read(),
        repeated_read(),
        repeated_read(),
        response("done", 3, vec![]),
        response("done", 3, vec![]),
    ]));
    let (agent_id, agent) = worker_with_nowhere_to_move(backend.clone()).await;

    let result = agent
        .execute(&mut Mailbox::new(agent_id), &EventBus::new())
        .await;

    assert!(result.is_ok(), "warned, it recovered: {result:?}");
    let conversations = backend.conversations.lock().unwrap();
    let fourth = &conversations[3].messages.last().unwrap().content;
    assert!(
        fourth.contains("the same read_file call 3 times")
            && fourth.contains("ends at the next stall"),
        "the turn after the stall carries the warning: {fourth}"
    );
}

/// WHY (I-083 F33): a worker that stalls again after the warning would
/// otherwise spend the rest of its budget on the loop.
#[tokio::test]
async fn a_stall_after_the_warning_ends_the_attempt() {
    let backend = Arc::new(ScriptedBackend::new(vec![
        repeated_read(),
        repeated_read(),
        repeated_read(),
        repeated_read(),
        repeated_read(),
        repeated_read(),
        response("never asked", 3, vec![]),
    ]));
    let (agent_id, agent) = worker_with_nowhere_to_move(backend.clone()).await;

    let result = agent
        .execute(&mut Mailbox::new(agent_id), &EventBus::new())
        .await;

    match result {
        Err(koteli_shared::error::SystemError::Agent(
            koteli_shared::error::AgentError::Stalled(reason),
        )) => assert_eq!(reason, "the same read_file call 3 times"),
        other => panic!("a stall after the warning: {other:?}"),
    }
    assert_eq!(
        backend.conversations.lock().unwrap().len(),
        6,
        "no model call after the second stall"
    );
}
