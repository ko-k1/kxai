use serde::{Deserialize, Serialize};

use crate::error::ProviderErrorKind;
use crate::event::EventRecord;
use crate::id::{AgentId, TaskId};
use crate::task::ToolPermissions;

// ── Transport framing ──────────────────────────────────────

/// Single request frame over TCP.
/// `method` is a string for forward-compatible dispatch.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RequestEnvelope {
    pub id: u64,
    pub method: String,
    pub params: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResponseEnvelope {
    pub id: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl ResponseEnvelope {
    pub fn ok(id: u64, result: serde_json::Value) -> Self {
        Self {
            id,
            result: Some(result),
            error: None,
        }
    }

    pub fn err(id: u64, error: impl Into<String>) -> Self {
        Self {
            id,
            result: None,
            error: Some(error.into()),
        }
    }
}

// ── Streaming (events) ─────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventFrame {
    pub subscription_id: u64,
    pub event: EventRecord,
}

/// Extensible subscribe filter.
/// `kind` is a string so new filter types require only server-side support.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubscribeFilter {
    pub kind: String, // "all" | "task" | "agent" | ...
    pub value: serde_json::Value,
}

impl SubscribeFilter {
    pub fn all() -> Self {
        Self {
            kind: "all".into(),
            value: serde_json::Value::Null,
        }
    }

    pub fn task(task_id: TaskId) -> Self {
        Self {
            kind: "task".into(),
            value: serde_json::to_value(task_id)
                .expect("failed to serialize TaskId for SubscribeFilter::task"),
        }
    }

    pub fn task_str(task_id: &str) -> Self {
        Self {
            kind: "task".into(),
            value: serde_json::Value::String(task_id.to_string()),
        }
    }

    pub fn matches(&self, record: &EventRecord) -> bool {
        match self.kind.as_str() {
            "all" => true,
            "task" => {
                let filter_task_id: TaskId = match serde_json::from_value(self.value.clone()) {
                    Ok(id) => id,
                    Err(_) => return false,
                };
                record.event.task_id() == Some(filter_task_id)
            }
            "agent" => {
                let filter_agent_id: AgentId = match serde_json::from_value(self.value.clone()) {
                    Ok(id) => id,
                    Err(_) => return false,
                };
                record.agent_id == Some(filter_agent_id)
                    || record.event.agent_id() == Some(filter_agent_id)
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;

    use super::*;
    use crate::event::Event;
    use crate::id::EventId;

    fn record(agent_id: AgentId, event: Event) -> EventRecord {
        EventRecord {
            id: EventId::new(),
            timestamp: Utc::now(),
            agent_id: Some(agent_id),
            event,
            reasoning: None,
            parent_id: None,
        }
    }

    #[test]
    fn task_filter_matches_full_agent_node_stream() {
        let task_id = TaskId::new();
        let agent_id = AgentId::new();
        let filter = SubscribeFilter::task(task_id);

        for event in [
            Event::AgentNodeThinking {
                id: agent_id,
                task_id,
                step: "thinking".into(),
            },
            Event::AgentNodeToolCall {
                id: agent_id,
                task_id,
                tool: "read_file".into(),
                args: "{}".into(),
                result: "ok".into(),
            },
            Event::AgentNodeOutput {
                id: agent_id,
                task_id,
                summary: "done".into(),
            },
        ] {
            assert!(filter.matches(&record(agent_id, event)));
        }
    }
}

// ── Daemon discovery ───────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonInfo {
    pub pid: u32,
    pub port: u16,
    pub version: String,
}

// ── Structured method params / results ─────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubmitTaskParams {
    pub description: String,
    pub targets: Vec<String>,
    pub kind: String,
    pub llm_provider: Option<String>,
    pub llm_model: Option<String>,
    pub llm_base_url: Option<String>,
    pub llm_temperature: Option<f64>,
    pub repo_path: Option<String>,
    pub workers: Option<usize>,
    pub retry_limit: Option<u8>,
}

impl SubmitTaskParams {
    pub fn new<D, T, K, I>(description: D, targets: I, kind: K) -> Self
    where
        D: Into<String>,
        T: Into<String>,
        K: Into<String>,
        I: IntoIterator<Item = T>,
    {
        Self {
            description: description.into(),
            targets: targets.into_iter().map(Into::into).collect(),
            kind: kind.into(),
            llm_provider: None,
            llm_model: None,
            llm_base_url: None,
            llm_temperature: None,
            repo_path: None,
            workers: None,
            retry_limit: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskCreatedResult {
    pub task_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskSummary {
    pub id: String,
    pub description: String,
    pub kind: String,
    pub state: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderReadinessState {
    Configured,
    MissingApiKey,
    InvalidConfig,
    Ready,
    Degraded,
    RateLimited,
    NotReady,
}

impl ProviderReadinessState {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Configured => "configured",
            Self::MissingApiKey => "missing_api_key",
            Self::InvalidConfig => "invalid_config",
            Self::Ready => "ready",
            Self::Degraded => "degraded",
            Self::RateLimited => "rate_limited",
            Self::NotReady => "not_ready",
        }
    }
}

impl std::fmt::Display for ProviderReadinessState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderStatus {
    pub provider: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub base_url: Option<String>,
    pub state: ProviderReadinessState,
    #[serde(default)]
    pub last_error_kind: Option<ProviderErrorKind>,
    #[serde(default)]
    pub last_error_message: Option<String>,
    #[serde(default)]
    pub retry_after: Option<std::time::Duration>,
    #[serde(default)]
    pub last_checked_at: Option<String>,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonStatusResult {
    pub running_tasks: usize,
    pub queued_tasks: usize,
    pub total_events: usize,
    pub uptime_secs: u64,
    #[serde(default)]
    pub subscriber_count: usize,
    #[serde(default)]
    pub project_root: Option<String>,
    #[serde(default)]
    pub llm_provider: Option<String>,
    #[serde(default)]
    pub llm_api_key: Option<String>,
    #[serde(default)]
    pub llm_model: Option<String>,
    #[serde(default)]
    pub llm_base_url: Option<String>,
    #[serde(default)]
    pub llm_temperature: Option<f64>,
    #[serde(default)]
    pub provider_status: Option<ProviderStatus>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubscribeParams {
    pub filter: SubscribeFilter,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum UnsubscribeParams {
    Id { subscription_id: u64 },
    Value(u64),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentProfileEntry {
    pub name: String,
    pub description: String,
    pub provider: String,
    pub model: String,
    pub api_key: String,
    pub base_url: Option<String>,
    pub temperature: f64,
    pub prompt: String,
    pub tool_permissions: ToolPermissions,
}
