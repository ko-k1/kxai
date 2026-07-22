use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::Utc;
use kxai_core::agent::AgentBehavior;
use kxai_core::event::EventBus;
use kxai_core::message::Mailbox;
use kxai_core::tool::ToolCall;
use kxai_infrastructure::llm::{Conversation, Response, SamplingBackend};
use kxai_infrastructure::repository::{MockRepository, Repository};
use kxai_shared::error::LLMError;
use kxai_shared::event::{ChangeType, Event};
use kxai_shared::id::{AgentId, TaskId};
use kxai_shared::task::{
    ContextKind, ContextRef, Scope, Task, TaskBudget, TaskState, ToolPermissions,
};
use serde_json::json;

use super::WorkerAgent;

struct ScriptedBackend {
    responses: Mutex<VecDeque<Response>>,
    conversations: Mutex<Vec<Conversation>>,
}

impl ScriptedBackend {
    fn new(responses: Vec<Response>) -> Self {
        Self {
            responses: Mutex::new(responses.into()),
            conversations: Mutex::new(Vec::new()),
        }
    }
}

#[async_trait]
impl SamplingBackend for ScriptedBackend {
    async fn think(&self, conversation: Conversation) -> Result<Response, LLMError> {
        self.conversations.lock().unwrap().push(conversation);
        self.responses
            .lock()
            .unwrap()
            .pop_front()
            .ok_or_else(|| LLMError::InvalidResponse {
                reason: "no scripted response".into(),
            })
    }
}

fn response(content: &str, token_usage: u64, tool_calls: Vec<ToolCall>) -> Response {
    Response {
        content: content.into(),
        reasoning: String::new(),
        reasoning_signature: None,
        provider_state: None,
        token_usage,
        usage: kxai_shared::context::LlmUsage {
            status: kxai_shared::context::LlmUsageStatus::Exact,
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
        tool_permissions: ToolPermissions::default(),
        retry_feedback: Vec::new(),
    }
}

async fn run_worker(
    task: Task,
    backend: Arc<dyn SamplingBackend>,
    repo: Arc<MockRepository>,
) -> (kxai_core::agent::AgentOutput, EventBus) {
    let agent_id = AgentId::new();
    let agent = WorkerAgent::new(task, agent_id, backend, repo, "test-model".into()).unwrap();
    let mut mailbox = Mailbox::new(agent_id);
    let bus = EventBus::new();
    let output = agent.execute(&mut mailbox, &bus).await.unwrap();
    (output, bus)
}

#[tokio::test]
async fn worker_returns_text_response() {
    let repo = Arc::new(MockRepository::new());
    repo.write_file(&PathBuf::from("src/lib.rs"), b"pub fn old() {}")
        .await
        .unwrap();
    let backend = Arc::new(ScriptedBackend::new(vec![response("done", 7, vec![])]));

    let (output, bus) = run_worker(task("src/lib.rs"), backend, repo).await;

    assert_eq!(output.reasoning, "done");
    assert_eq!(output.token_usage, 7);
    assert!(output.changes.is_empty());
    assert_eq!(output.model, "test-model");

    let events = bus.replay(0).await;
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
            && component.trust == kxai_shared::context::ContextTrust::UserInstruction
    }));
    assert!(telemetry.manifest.components.iter().any(|component| {
        component
            .source_label
            .contains("repository_file:src/lib.rs")
            && component.trust == kxai_shared::context::ContextTrust::UntrustedData
    }));
}

#[tokio::test]
async fn worker_executes_tool_call() {
    let repo = Arc::new(MockRepository::new());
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
    let events = bus.replay(0).await;
    assert!(events.iter().any(|record| {
        matches!(
            &record.event,
            Event::AgentNodeToolCall { tool, result, .. }
                if tool == "read_file" && result.contains("pub fn old")
        )
    }));
}

#[tokio::test]
async fn worker_succeeds_after_tool_turn_continuation() {
    let repo = Arc::new(MockRepository::new());
    repo.write_file(&PathBuf::from("src/lib.rs"), b"pub fn old() {}")
        .await
        .unwrap();

    let mut responses = Vec::new();
    for turn in 0..25 {
        responses.push(response(
            &format!("checking {turn}"),
            1,
            vec![tool_call_with_id(
                &format!("call_{turn}"),
                "read_file",
                json!({"path": "src/lib.rs"}),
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
    let repo = Arc::new(MockRepository::new());
    repo.write_file(&PathBuf::from("src/lib.rs"), b"pub fn old() {}")
        .await
        .unwrap();

    let mut responses = Vec::new();
    for turn in 0..200 {
        responses.push(response(
            &format!("checking {turn}"),
            1,
            vec![tool_call_with_id(
                &format!("call_{turn}"),
                "read_file",
                json!({"path": "src/lib.rs"}),
            )],
        ));
    }
    let backend = Arc::new(ScriptedBackend::new(responses));
    let task = task("src/lib.rs");
    let agent_id = AgentId::new();
    let agent =
        WorkerAgent::new(task, agent_id, backend.clone(), repo, "test-model".into()).unwrap();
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
    let repo = Arc::new(MockRepository::new());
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
    let events = bus.replay(0).await;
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
    let repo = Arc::new(MockRepository::new());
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
    let events = bus.replay(0).await;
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
    let repo = Arc::new(MockRepository::new());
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
async fn worker_tracks_modified_output_without_mutating_shared_repository() {
    let repo = Arc::new(MockRepository::new());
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
