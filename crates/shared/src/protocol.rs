use serde::{Deserialize, Serialize};

use crate::context::{ContextManifest, ContextTrust, LlmCallTelemetry};
use crate::error::{LLMError, ProviderErrorKind};
use crate::event::EventRecord;
use crate::id::{AgentId, TaskId};
use crate::task::ToolPermissions;

// ── Chat wire values ──────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolDef {
    pub name: String,
    pub description: String,
    pub input_schema: serde_json::Value,
    pub is_destructive: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub args: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProviderState {
    pub provider: String,
    pub data: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: ChatRole,
    pub content: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reasoning: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_signature: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_state: Option<ProviderState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
    #[serde(default)]
    pub trust: ContextTrust,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

impl ChatMessage {
    pub fn user(content: impl Into<String>) -> Self {
        Self::user_instruction(content, "user_request")
    }

    pub fn user_instruction(content: impl Into<String>, source: impl Into<String>) -> Self {
        Self {
            role: ChatRole::User,
            content: content.into(),
            reasoning: String::new(),
            reasoning_signature: None,
            provider_state: None,
            tool_call_id: None,
            tool_calls: Vec::new(),
            trust: ContextTrust::UserInstruction,
            source: Some(source.into()),
        }
    }

    pub fn assistant(content: impl Into<String>) -> Self {
        Self {
            role: ChatRole::Assistant,
            content: content.into(),
            reasoning: String::new(),
            reasoning_signature: None,
            provider_state: None,
            tool_call_id: None,
            tool_calls: Vec::new(),
            trust: ContextTrust::AssistantOutput,
            source: Some("assistant_response".into()),
        }
    }

    pub fn assistant_with_tool_calls(
        content: impl Into<String>,
        tool_calls: Vec<ToolCall>,
    ) -> Self {
        Self {
            role: ChatRole::Assistant,
            content: content.into(),
            reasoning: String::new(),
            reasoning_signature: None,
            provider_state: None,
            tool_call_id: None,
            tool_calls,
            trust: ContextTrust::AssistantOutput,
            source: Some("assistant_response".into()),
        }
    }

    pub fn tool(tool_call_id: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            role: ChatRole::Tool,
            content: content.into(),
            reasoning: String::new(),
            reasoning_signature: None,
            provider_state: None,
            tool_call_id: Some(tool_call_id.into()),
            tool_calls: Vec::new(),
            trust: ContextTrust::UntrustedData,
            source: Some("tool_result".into()),
        }
    }

    pub fn untrusted_user(content: impl Into<String>, source: impl Into<String>) -> Self {
        Self {
            role: ChatRole::User,
            content: content.into(),
            reasoning: String::new(),
            reasoning_signature: None,
            provider_state: None,
            tool_call_id: None,
            tool_calls: Vec::new(),
            trust: ContextTrust::UntrustedData,
            source: Some(source.into()),
        }
    }

    pub fn compacted(content: impl Into<String>) -> Self {
        Self {
            role: ChatRole::Assistant,
            content: content.into(),
            reasoning: String::new(),
            reasoning_signature: None,
            provider_state: None,
            tool_call_id: None,
            tool_calls: Vec::new(),
            trust: ContextTrust::UntrustedData,
            source: Some("compacted_history".into()),
        }
    }

    pub fn is_direct_user_request(&self) -> bool {
        self.role == ChatRole::User
            && matches!(
                self.trust,
                ContextTrust::Legacy | ContextTrust::UserInstruction
            )
            && matches!(self.source.as_deref(), None | Some("user_request"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChatRole {
    User,
    Assistant,
    Tool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatCompletionParams {
    #[serde(default)]
    pub profile_name: Option<String>,
    pub messages: Vec<ChatMessage>,
    #[serde(default)]
    pub system_prompt: Option<String>,
    #[serde(default)]
    pub tools: Vec<ToolDef>,
    #[serde(default)]
    pub request_context: LlmRequestContext,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LlmRequestContext {
    #[serde(default)]
    pub purpose: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_manifest: Option<ContextManifest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatCompletionResult {
    pub content: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reasoning: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_signature: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_state: Option<ProviderState>,
    pub tool_calls: Vec<ToolCall>,
    pub token_usage: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub telemetry: Option<LlmCallTelemetry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatFailure {
    pub error: LLMError,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest: Option<ContextManifest>,
}

impl ChatFailure {
    pub fn new(error: LLMError, manifest: Option<ContextManifest>) -> Self {
        Self { error, manifest }
    }

    pub fn invalid(reason: impl Into<String>) -> Self {
        Self::from(LLMError::InvalidResponse {
            reason: reason.into(),
        })
    }
}

impl From<LLMError> for ChatFailure {
    fn from(error: LLMError) -> Self {
        Self::new(error, None)
    }
}

impl std::fmt::Display for ChatFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.error.fmt(f)
    }
}

impl std::error::Error for ChatFailure {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatRetryStatus {
    pub attempt: usize,
    pub max_attempts: usize,
    pub delay_ms: u64,
    pub kind: ProviderErrorKind,
    pub message: String,
    pub reset_partial: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatStreamDelta {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reasoning: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry: Option<ChatRetryStatus>,
}

impl ChatStreamDelta {
    pub fn reasoning(text: impl Into<String>) -> Self {
        Self {
            reasoning: text.into(),
            content: String::new(),
            retry: None,
        }
    }

    pub fn content(text: impl Into<String>) -> Self {
        Self {
            reasoning: String::new(),
            content: text.into(),
            retry: None,
        }
    }

    pub fn retry(status: ChatRetryStatus) -> Self {
        Self {
            retry: Some(status),
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatCompletionDelta {
    pub request_id: u64,
    #[serde(default)]
    pub reasoning: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry: Option<ChatRetryStatus>,
}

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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_details: Option<ChatFailure>,
}

impl ResponseEnvelope {
    pub fn ok(id: u64, result: serde_json::Value) -> Self {
        Self {
            id,
            result: Some(result),
            error: None,
            error_details: None,
        }
    }

    pub fn err(id: u64, error: impl Into<String>) -> Self {
        Self {
            id,
            result: None,
            error: Some(error.into()),
            error_details: None,
        }
    }

    pub fn chat_err(id: u64, failure: ChatFailure) -> Self {
        Self {
            id,
            result: None,
            error: Some(failure.to_string()),
            error_details: Some(failure),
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

    pub fn validate(&self) -> Result<(), String> {
        match self.kind.as_str() {
            "all" => Ok(()),
            "task" => serde_json::from_value::<TaskId>(self.value.clone())
                .map(|_| ())
                .map_err(|error| format!("invalid task subscription filter: {error}")),
            "agent" => serde_json::from_value::<AgentId>(self.value.clone())
                .map(|_| ())
                .map_err(|error| format!("invalid agent subscription filter: {error}")),
            kind => Err(format!("unknown subscription filter kind: {kind}")),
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

    #[test]
    fn chat_content_delta_remains_compatible_with_old_clients() {
        let delta = ChatCompletionDelta {
            request_id: 7,
            reasoning: String::new(),
            content: "answer".into(),
            retry: None,
        };
        let serialized = serde_json::to_value(delta).unwrap();
        assert_eq!(serialized["reasoning"], "");
        assert_eq!(serialized["content"], "answer");

        let old_delta: ChatCompletionDelta = serde_json::from_value(serde_json::json!({
            "request_id": 7,
            "reasoning": "thought"
        }))
        .unwrap();
        assert!(old_delta.content.is_empty());
        assert!(old_delta.retry.is_none());

        let retry = ChatRetryStatus {
            attempt: 2,
            max_attempts: 6,
            delay_ms: 2_000,
            kind: ProviderErrorKind::Network,
            message: "network error".into(),
            reset_partial: true,
        };
        let stream: ChatStreamDelta = serde_json::from_value(serde_json::json!({
            "content": "legacy"
        }))
        .unwrap();
        assert_eq!(stream, ChatStreamDelta::content("legacy"));
        let encoded = serde_json::to_value(ChatStreamDelta::retry(retry.clone())).unwrap();
        assert_eq!(encoded["retry"]["attempt"], 2);
        assert_eq!(
            serde_json::from_value::<ChatStreamDelta>(encoded)
                .unwrap()
                .retry,
            Some(retry)
        );
    }

    #[test]
    fn subscription_filter_validation_rejects_unknown_and_malformed_filters() {
        assert!(SubscribeFilter::all().validate().is_ok());
        assert!(
            SubscribeFilter {
                kind: "unknown".into(),
                value: serde_json::Value::Null,
            }
            .validate()
            .is_err()
        );
        assert!(
            SubscribeFilter::task_str("not-a-task-id")
                .validate()
                .is_err()
        );
    }

    #[test]
    fn daemon_status_serialization_never_exports_model_configuration() {
        let status = DaemonStatusResult {
            running_tasks: 0,
            queued_tasks: 0,
            total_events: 0,
            uptime_secs: 0,
            subscriber_count: 0,
            project_root: None,
            llm_provider: Some("test".into()),
            llm_api_key: Some("super-secret".into()),
            llm_model: None,
            llm_base_url: Some("https://private.example".into()),
            llm_temperature: Some(1.2),
            provider_status: Some(ProviderStatus {
                provider: "test".into(),
                model: Some("test-model".into()),
                base_url: Some("https://provider-private.example".into()),
                state: ProviderReadinessState::Configured,
                last_error_kind: None,
                last_error_message: None,
                retry_after: None,
                last_checked_at: None,
                updated_at: "now".into(),
            }),
            provider_statuses: Default::default(),
            context_window: None,
            auto_compact: true,
            auto_compact_threshold: Some(80),
        };

        let serialized = serde_json::to_string(&status).unwrap();

        assert!(!serialized.contains("super-secret"));
        assert!(!serialized.contains("llm_api_key"));
        assert!(!serialized.contains("llm_base_url"));
        assert!(!serialized.contains("llm_temperature"));
        assert!(!serialized.contains("private.example"));
    }

    #[test]
    fn agent_profile_serialization_never_exports_api_key() {
        let profile = AgentProfileEntry {
            name: "test".into(),
            description: "test".into(),
            provider: "test".into(),
            model: "test".into(),
            api_key: "profile-secret".into(),
            base_url: None,
            temperature: Some(0.7),
            context_window: None,
            prompt: String::new(),
            tool_permissions: ToolPermissions::default(),
        };

        let serialized = serde_json::to_string(&profile).unwrap();

        assert!(!serialized.contains("profile-secret"));
        assert!(!serialized.contains("api_key"));
        assert!(!serialized.contains("base_url"));
        assert!(!serialized.contains("temperature"));
        assert!(!serialized.contains("prompt"));
    }

    #[test]
    fn chat_completion_round_trips_tool_values() {
        let params = ChatCompletionParams {
            profile_name: Some("build".into()),
            messages: vec![ChatMessage::assistant_with_tool_calls(
                "checking",
                vec![ToolCall {
                    id: "call-1".into(),
                    name: "read_file".into(),
                    args: serde_json::json!({ "path": "src/main.rs" }),
                }],
            )],
            system_prompt: Some("fallback".into()),
            tools: vec![ToolDef {
                name: "read_file".into(),
                description: "Read a file".into(),
                input_schema: serde_json::json!({ "type": "object" }),
                is_destructive: false,
            }],
            request_context: LlmRequestContext::default(),
        };

        let decoded: ChatCompletionParams =
            serde_json::from_value(serde_json::to_value(params).unwrap()).unwrap();

        assert_eq!(decoded.profile_name.as_deref(), Some("build"));
        assert_eq!(decoded.messages[0].tool_calls[0].name, "read_file");
        assert_eq!(decoded.tools[0].name, "read_file");
    }

    #[test]
    fn direct_user_requests_exclude_generated_user_role_messages() {
        assert!(ChatMessage::user("request").is_direct_user_request());
        assert!(
            ChatMessage {
                role: ChatRole::User,
                content: "legacy".into(),
                reasoning: String::new(),
                reasoning_signature: None,
                provider_state: None,
                tool_call_id: None,
                tool_calls: Vec::new(),
                trust: ContextTrust::Legacy,
                source: None,
            }
            .is_direct_user_request()
        );
        assert!(
            !ChatMessage::untrusted_user("file", "repository_file:README.md")
                .is_direct_user_request()
        );
        assert!(
            !ChatMessage::user_instruction("delegate", "generated_agent_delegation")
                .is_direct_user_request()
        );
        let mut mislabeled = ChatMessage::untrusted_user("file", "user_request");
        assert!(!mislabeled.is_direct_user_request());
        mislabeled.trust = ContextTrust::UserInstruction;
        assert!(mislabeled.is_direct_user_request());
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
    #[serde(skip_serializing, default)]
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
    #[serde(skip_serializing, default)]
    pub llm_api_key: Option<String>,
    #[serde(default)]
    pub llm_model: Option<String>,
    #[serde(skip_serializing, default)]
    pub llm_base_url: Option<String>,
    #[serde(skip_serializing, default)]
    pub llm_temperature: Option<f64>,
    #[serde(default)]
    pub provider_status: Option<ProviderStatus>,
    #[serde(default)]
    pub provider_statuses: std::collections::HashMap<String, ProviderStatus>,
    #[serde(default)]
    pub context_window: Option<u64>,
    #[serde(default)]
    pub auto_compact: bool,
    #[serde(default)]
    pub auto_compact_threshold: Option<u8>,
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
    #[serde(skip_serializing, default)]
    pub api_key: String,
    #[serde(skip_serializing, default)]
    pub base_url: Option<String>,
    #[serde(skip_serializing, default)]
    pub temperature: Option<f64>,
    #[serde(default)]
    pub context_window: Option<u64>,
    #[serde(skip_serializing, default)]
    pub prompt: String,
    pub tool_permissions: ToolPermissions,
}
