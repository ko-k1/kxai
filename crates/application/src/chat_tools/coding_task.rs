//! In-process child-task tool composed at the application boundary.

use std::sync::Arc;

use async_trait::async_trait;
use koteli_core::tool::{Tool, ToolDef, ToolResult};
use koteli_protocol::SubmitTaskParams;
use koteli_shared::event::Event;
use serde_json::Value;
use tracing::info;

use crate::daemon::{DaemonApplication, EventStreamFilter};

fn kind_to_agent_profile(kind_str: &str) -> String {
    match kind_str.to_lowercase().as_str() {
        "implement" | "fix" | "refactor" | "test" => "build".into(),
        "plan" => "planner".into(),
        "review" => "code-reviewer".into(),
        "research" | "osint" => "researcher".into(),
        "write" | "document" => "writer".into(),
        "analyze" | "data" | "report" => "analyst".into(),
        _ => kind_str.to_string(),
    }
}

/// Chat tool that submits and observes a child task on an in-process runtime.
pub struct RunAgentTask {
    application: Arc<DaemonApplication>,
}

impl RunAgentTask {
    /// Construct the tool from the application use-case facade.
    pub fn new(application: Arc<DaemonApplication>) -> Self {
        Self { application }
    }

    /// Return the stable tool definition used by chat catalogs and tests.
    pub fn definition() -> ToolDef {
        ToolDef {
            name: "run_agent_task".into(),
            description: "Execute any task by spawning a child agent. \
                         The agent will analyze context, perform the work, \
                         and produce results. Use this when the user asks to \
                         implement a feature, fix a bug, research a topic, \
                         write a document, analyze data, or do any work \
                         that requires thinking and tool use."
                .into(),
            input_schema: serde_json::json!({
                "type": "object",
                "properties": {
                    "description": {
                        "type": "string",
                        "description": "Description of the task to perform"
                    },
                    "targets": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Target file paths or resource identifiers (optional)"
                    },
                    "kind": {
                        "type": "string",
                        "description": "Type of task: implement, fix, refactor, review, test, research, osint, write, document, analyze, data, report, plan, or any other string"
                    },
                    "agent": {
                        "type": "string",
                        "description": "Agent profile to use (overrides kind-based auto-detection)"
                    }
                },
                "required": ["description"]
            }),
            is_destructive: true,
        }
    }
}

fn submission_params(args: &Value) -> SubmitTaskParams {
    let description = args["description"]
        .as_str()
        .unwrap_or("untitled task")
        .to_owned();
    let mut targets: Vec<String> = args["targets"]
        .as_array()
        .map(|targets| {
            targets
                .iter()
                .filter_map(|value| value.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    if targets.is_empty() {
        targets.push(".".into());
    }
    let kind = args["kind"].as_str().unwrap_or("implement").to_lowercase();
    let profile = args["agent"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| kind_to_agent_profile(&kind));
    let mut params = SubmitTaskParams::new(description, targets, kind);
    params.llm_provider = Some(profile);
    params
}

#[async_trait]
impl Tool for RunAgentTask {
    fn def(&self) -> ToolDef {
        Self::definition()
    }

    async fn call(&self, args: Value) -> ToolResult {
        let mut events = match self
            .application
            .events()
            .subscribe(EventStreamFilter::All, None)
            .await
        {
            Ok(events) => events,
            Err(error) => {
                return ToolResult::Error(format!("failed to subscribe to task events: {error}"));
            }
        };
        let task_id = match self
            .application
            .tasks()
            .submit_task(submission_params(&args))
            .await
        {
            Ok(task_id) => task_id,
            Err(error) => return ToolResult::Error(format!("failed to submit task: {error}")),
        };

        info!("run_agent_task: submitting task {task_id}");

        loop {
            match events.recv().await {
                Ok(Some(event)) => match event.record.event {
                    Event::TaskCompleted(id, _) if id == task_id => {
                        return ToolResult::Text(format!("Task {task_id} completed successfully."));
                    }
                    Event::TaskFailed(id, err) if id == task_id => {
                        return ToolResult::Error(format!("Task {task_id} failed: {err}"));
                    }
                    _ => {}
                },
                Ok(None) => {
                    return ToolResult::Error("event stream closed while waiting for task".into());
                }
                Err(error) => {
                    return ToolResult::Error(format!("event stream failed: {error}"));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn submission_defaults_target_and_selects_profile_from_kind() {
        let params = submission_params(&serde_json::json!({
            "description": "review this",
            "kind": "review"
        }));

        assert_eq!(params.targets, vec!["."]);
        assert_eq!(params.llm_provider.as_deref(), Some("code-reviewer"));
    }

    #[test]
    fn submission_preserves_explicit_profile() {
        let params = submission_params(&serde_json::json!({
            "description": "plan this",
            "targets": ["README.md"],
            "kind": "plan",
            "agent": "custom"
        }));

        assert_eq!(params.targets, vec!["README.md"]);
        assert_eq!(params.llm_provider.as_deref(), Some("custom"));
    }
}
