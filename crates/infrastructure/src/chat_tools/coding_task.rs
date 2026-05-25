use std::sync::Arc;

use async_trait::async_trait;
use kxai_core::event::EventBus;
use kxai_core::runtime::RuntimeCommand;
use kxai_core::tool::{Tool, ToolDef, ToolResult};
use kxai_shared::event::Event;
use kxai_shared::id::TaskId;
use kxai_shared::task::{
    ContextKind, ContextRef, Scope, Task, TaskBudget, TaskKind, TaskState, ToolPermissions,
};
use serde_json::Value;
use tokio::sync::mpsc;
use tracing::info;

fn kind_to_agent_profile(kind_str: &str) -> &str {
    match kind_str.to_lowercase().as_str() {
        "implement" | "fix" | "refactor" | "test" => "build",
        "plan" => "planner",
        "review" => "code-reviewer",
        _ => "build",
    }
}

pub struct RunCodingTask {
    cmd_tx: mpsc::Sender<RuntimeCommand>,
    event_bus: Arc<EventBus>,
}

impl RunCodingTask {
    pub fn new(cmd_tx: mpsc::Sender<RuntimeCommand>, event_bus: Arc<EventBus>) -> Self {
        Self { cmd_tx, event_bus }
    }
}

#[async_trait]
impl Tool for RunCodingTask {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "run_coding_task".into(),
            description: "Execute a coding task by spawning a child worker agent. \
                         The worker will analyze the codebase, make changes, \
                         validate them, and commit. Use this when the user asks \
                         to implement a feature, fix a bug, refactor code, or \
                         make any code change."
                .into(),
            input_schema: serde_json::json!({
                "type": "object",
                "properties": {
                    "description": {
                        "type": "string",
                        "description": "Description of the coding task to perform"
                    },
                    "targets": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Repository-relative target file paths"
                    },
                    "kind": {
                        "type": "string",
                        "enum": ["implement", "fix", "refactor", "review", "test"],
                        "description": "Kind of task"
                    },
                    "agent": {
                        "type": "string",
                        "description": "Agent profile to use (overrides kind-based auto-detection)"
                    }
                },
                "required": ["description"]
            }),
            is_destructive: false,
        }
    }

    async fn call(&self, args: Value) -> ToolResult {
        let description = args["description"]
            .as_str()
            .unwrap_or("untitled coding task")
            .to_string();
        let targets: Vec<String> = args["targets"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        let kind_str = args["kind"].as_str().unwrap_or("implement");
        let kind = match kind_str.to_lowercase().as_str() {
            "fix" => TaskKind::Fix,
            "refactor" => TaskKind::Refactor,
            "review" => TaskKind::Review,
            "test" => TaskKind::Test,
            _ => TaskKind::Implement,
        };

        let profile_override = args["agent"].as_str().map(|s| s.to_string());
        let agent_profile = Some(
            profile_override
                .unwrap_or_else(|| kind_to_agent_profile(kind_str).to_string()),
        );

        let mut rx = self.event_bus.subscribe(kxai_shared::id::AgentId::new());

        let task_id = TaskId::new();
        let task = Task {
            id: task_id,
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
            budget: TaskBudget::default(),
            created_at: chrono::Utc::now(),
            deadline: None,
            agent_profile,
            tool_permissions: ToolPermissions::default(),
            retry_feedback: Vec::new(),
        };

        info!("run_coding_task: submitting task {task_id}");

        if let Err(e) = self.cmd_tx.send(RuntimeCommand::SubmitTask(task)).await {
            return ToolResult::Error(format!("failed to submit task: {e}"));
        }

        loop {
            match rx.recv().await {
                Ok(event) => match event {
                    Event::TaskCompleted(id, _) if id == task_id => {
                        return ToolResult::Text(format!(
                            "Task {task_id} completed successfully."
                        ));
                    }
                    Event::TaskFailed(id, err) if id == task_id => {
                        return ToolResult::Error(format!("Task {task_id} failed: {err}"));
                    }
                    _ => {}
                },
                Err(_) => {
                    return ToolResult::Error("event stream closed while waiting for task".into());
                }
            }
        }
    }
}
