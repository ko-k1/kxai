use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use koteli_core::chat::{ChatBackend, ChatConfig, ChatResponse, ConfirmationAction};
use koteli_core::tool::{ChatMessage, ToolDef};

use crate::app::App;
use crate::model::Mode;
use crate::model::chat::{AgentType, ChatModel, PendingConfirmation};
use crate::session::{SessionInfo, SessionStore};

pub(super) struct NoopBackend;

#[async_trait]
impl ChatBackend for NoopBackend {
    async fn chat(
        &self,
        _messages: &[ChatMessage],
        _system_prompt: Option<&str>,
        _tools: &[ToolDef],
    ) -> Result<ChatResponse, koteli_core::chat::ChatFailure> {
        Ok(ChatResponse {
            content: String::new(),
            reasoning: String::new(),
            reasoning_signature: None,
            provider_state: None,
            tool_calls: Vec::new(),
            token_usage: 0,
            telemetry: None,
        })
    }
}

/// A backend whose turns never resolve: interruptible on demand.
pub(super) struct HangBackend;

#[async_trait]
impl ChatBackend for HangBackend {
    async fn chat(
        &self,
        _messages: &[ChatMessage],
        _system_prompt: Option<&str>,
        _tools: &[ToolDef],
    ) -> Result<ChatResponse, koteli_core::chat::ChatFailure> {
        std::future::pending().await
    }
}

/// A backend that runs one `probe` tool call, then hangs: its turn is
/// interruptible after visible tool work.
#[derive(Default)]
pub(super) struct ProbeThenHangBackend {
    calls: std::sync::atomic::AtomicUsize,
}

#[async_trait]
impl ChatBackend for ProbeThenHangBackend {
    async fn chat(
        &self,
        _messages: &[ChatMessage],
        _system_prompt: Option<&str>,
        _tools: &[ToolDef],
    ) -> Result<ChatResponse, koteli_core::chat::ChatFailure> {
        if self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) > 0 {
            return std::future::pending().await;
        }
        Ok(ChatResponse {
            content: String::new(),
            reasoning: "planning the probe".into(),
            reasoning_signature: None,
            provider_state: None,
            tool_calls: vec![koteli_core::tool::ToolCall {
                id: "call-probe".into(),
                name: "probe".into(),
                args: serde_json::json!({}),
            }],
            token_usage: 0,
            telemetry: None,
        })
    }
}

pub(super) struct ProbeTool;

#[async_trait]
impl koteli_core::tool::Tool for ProbeTool {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "probe".into(),
            description: "probe".into(),
            input_schema: serde_json::json!({"type": "object"}),
            is_destructive: false,
        }
    }

    async fn call(&self, _args: serde_json::Value) -> koteli_core::tool::ToolResult {
        koteli_core::tool::ToolResult::Text("probe output".into())
    }
}

/// A backend whose turns always fail before producing output.
pub(super) struct FailBackend;

#[async_trait]
impl ChatBackend for FailBackend {
    async fn chat(
        &self,
        _messages: &[ChatMessage],
        _system_prompt: Option<&str>,
        _tools: &[ToolDef],
    ) -> Result<ChatResponse, koteli_core::chat::ChatFailure> {
        Err(koteli_core::chat::ChatFailure::invalid("boom"))
    }
}

pub(super) fn test_root(name: &str) -> PathBuf {
    let suffix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "koteli-new-session-{name}-{}-{suffix}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    root
}

pub(super) fn test_app(root: &Path) -> App {
    let mut app = App::new_disconnected();
    app.session.store = SessionStore::new(root);

    let backend = Arc::new(NoopBackend);
    let config = ChatConfig {
        context_window: Some(1234),
        system_prompt: "test".into(),
        ..Default::default()
    };
    let mut chat = ChatModel::new(backend, Vec::new(), config);
    chat.current_agent = AgentType::Refactor;
    chat.model_name = "unit-model".into();
    app.set_chat_model(chat);
    app.mode = Mode::Chat;
    app
}

pub(super) fn pending_confirmation_for_test(
    app: &mut App,
) -> tokio::sync::oneshot::Receiver<ConfirmationAction> {
    let (response_tx, response_rx) = tokio::sync::oneshot::channel();
    app.chat_model_mut().unwrap().pending_confirmation = Some(PendingConfirmation {
        id: "c1".to_string(),
        details: "rm -rf target".to_string(),
        name: "run_command".to_string(),
        response_tx,
        selection: 0,
        ask_text: String::new(),
        ask_mode: false,
    });
    response_rx
}

pub(super) fn session_info_for_test(
    id: uuid::Uuid,
    title: &str,
    agent: &str,
    model: &str,
    updated_at: DateTime<Utc>,
) -> SessionInfo {
    SessionInfo {
        id,
        title: title.to_string(),
        created_at: updated_at,
        updated_at,
        compact_head: 0,
        token_usage: 0,
        message_count: 0,
        agent: agent.to_string(),
        model: model.to_string(),
        last_telemetry: None,
        auto_compact_override: None,
        last_compaction: None,
        model_profile: None,
        model_id: None,
        reasoning_effort: None,
    }
}
