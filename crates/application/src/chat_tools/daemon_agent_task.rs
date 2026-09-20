//! Daemon-backed child-task tool composed at the application boundary.

use std::sync::Arc;

use async_trait::async_trait;
use koteli_client::DaemonClient;
use koteli_core::tool::{Tool, ToolDef, ToolResult};
use koteli_protocol::SubmitTaskParams;
use koteli_shared::event::Event;
use koteli_shared::id::TaskId;
use serde_json::Value;
use tokio::sync::Mutex;
use tracing::{info, warn};

struct TaskStats {
    step_count: u64,
    tool_calls: Vec<String>,
    total_tokens: u64,
    total_latency_ms: u64,
    final_output: Option<String>,
}

impl TaskStats {
    fn new() -> Self {
        Self {
            step_count: 0,
            tool_calls: Vec::new(),
            total_tokens: 0,
            total_latency_ms: 0,
            final_output: None,
        }
    }
    fn format(&self) -> String {
        let mut parts = vec![format!(
            "**Stats:** {} steps, {} tool calls",
            self.step_count,
            self.tool_calls.len()
        )];
        if self.total_tokens > 0 {
            parts.push(format!("{} tokens", self.total_tokens));
        }
        if self.total_latency_ms > 0 {
            parts.push(format!("{:.1}s", self.total_latency_ms as f64 / 1000.0));
        }
        if !self.tool_calls.is_empty() {
            let tools: Vec<&str> = self.tool_calls.iter().map(|s| s.as_str()).collect();
            parts.push(format!("tools: [{}]", tools.join(", ")));
        }
        let line = parts.join(" · ");
        match &self.final_output {
            Some(s) => format!("{line}\n\n**Result:** {s}"),
            None => line,
        }
    }
}

/// Chat tool that submits and observes a child task through the daemon client.
pub struct DaemonRunAgentTask {
    client: Arc<Mutex<DaemonClient>>,
}

impl DaemonRunAgentTask {
    /// Construct the tool with a shared, single-flight daemon client.
    pub fn new(client: Arc<Mutex<DaemonClient>>) -> Self {
        Self { client }
    }
}

fn submission_params(
    description: &str,
    mut targets: Vec<String>,
    kind: &str,
    profile: Option<String>,
) -> SubmitTaskParams {
    if targets.is_empty() {
        targets.push(".".into());
    }
    let mut params = SubmitTaskParams::new(description, targets, kind);
    params.llm_provider = profile;
    params
}

#[async_trait]
impl Tool for DaemonRunAgentTask {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "run_agent_task".into(),
            description: "Execute any task by spawning a child agent via the daemon. \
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

    async fn call(&self, args: Value) -> ToolResult {
        let description = args["description"]
            .as_str()
            .unwrap_or("untitled task")
            .to_string();
        let targets: Vec<String> = args["targets"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        let kind = args["kind"].as_str().unwrap_or("implement").to_lowercase();
        let profile_override = args["agent"].as_str().map(str::to_owned);

        let mut event_stream = {
            let client = self.client.lock().await;
            match client
                .subscribe_events(koteli_protocol::SubscribeFilter::all())
                .await
            {
                Ok(s) => s,
                Err(e) => return ToolResult::Error(format!("failed to subscribe to events: {e}")),
            }
        };

        let params = submission_params(&description, targets, &kind, profile_override);
        let task_result = {
            let mut client = self.client.lock().await;
            client.submit_task(params).await
        };

        let task_id_str = match task_result {
            Ok(r) => r.task_id,
            Err(e) => return ToolResult::Error(format!("failed to submit task via daemon: {e}")),
        };

        let task_id = match task_id_str.parse::<TaskId>() {
            Ok(id) => id,
            Err(_) => {
                return ToolResult::Error(format!(
                    "daemon returned invalid task id: {task_id_str}"
                ));
            }
        };

        info!("run_agent_task (daemon): submitted task {task_id}");

        let mut stats = TaskStats::new();

        loop {
            match event_stream.recv().await {
                Ok(Some(frame)) => match &frame.event.event {
                    Event::AgentNodeThinking { .. } => {
                        stats.step_count += 1;
                    }
                    Event::AgentNodeToolCall { tool, .. } if !stats.tool_calls.contains(tool) => {
                        stats.tool_calls.push(tool.clone());
                    }
                    Event::AgentNodeOutput { summary, .. } => {
                        stats.final_output = Some(summary.clone());
                    }
                    Event::AIThinkCompleted {
                        task_id: tid,
                        token_usage,
                        latency_ms,
                        ..
                    } if *tid == task_id => {
                        stats.total_tokens += token_usage;
                        stats.total_latency_ms += latency_ms;
                    }
                    Event::TaskCompleted(id, _) if *id == task_id => {
                        if let Err(error) = event_stream.close().await {
                            warn!(task = %task_id, %error, "failed to close daemon event stream");
                        }
                        return ToolResult::Text(format!(
                            "Task {task_id} completed successfully.\n{}",
                            stats.format()
                        ));
                    }
                    Event::TaskFailed(id, err) if *id == task_id => {
                        if let Err(error) = event_stream.close().await {
                            warn!(task = %task_id, %error, "failed to close daemon event stream");
                        }
                        return ToolResult::Error(format!(
                            "Task {task_id} failed: {err}\n{}",
                            stats.format()
                        ));
                    }
                    _ => {}
                },
                Ok(None) => {
                    return ToolResult::Error(
                        "daemon event stream closed while waiting for task".into(),
                    );
                }
                Err(e) => {
                    return ToolResult::Error(format!("daemon event stream error: {e}"));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::submission_params;

    #[test]
    fn submission_defaults_to_repository_and_forwards_agent_profile() {
        let params = submission_params("task", Vec::new(), "implement", Some("planner".into()));

        assert_eq!(params.targets, vec!["."]);
        assert_eq!(params.llm_provider.as_deref(), Some("planner"));
    }
}
