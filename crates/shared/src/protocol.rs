use serde::{Deserialize, Serialize};

use crate::event::EventRecord;
use crate::id::TaskId;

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
pub struct DaemonStatusResult {
    pub running_tasks: usize,
    pub queued_tasks: usize,
    pub total_events: usize,
    pub uptime_secs: u64,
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
