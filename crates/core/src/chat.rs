use std::sync::Arc;

use async_trait::async_trait;
use kxai_shared::context::LlmCallTelemetry;
use kxai_shared::protocol::LlmRequestContext;
use tokio::sync::mpsc;

use crate::tool::ToolResult;
use crate::tool::{ChatMessage, Tool, ToolCall, ToolDef};
use crate::tool_loop::{ToolDecision, ToolLoopConfig, ToolLoopObserver, run_tool_loop};

pub use kxai_shared::protocol::ChatCompletionResult as ChatResponse;

#[derive(Debug)]
pub enum ConfirmationAction {
    AllowOnce,
    AllowSession,
    AllowDir,
    AskAgent(String),
    Deny,
}

#[derive(Debug, Clone)]
pub struct ChatConfig {
    pub allow_destructive: bool,
    pub max_turns: u32,
    pub max_turn_continuations: u32,
    pub context_window: Option<u64>,
    pub auto_compact: bool,
    pub auto_compact_threshold: u8,
    pub system_prompt: String,
}

impl Default for ChatConfig {
    fn default() -> Self {
        Self {
            allow_destructive: false,
            max_turns: 50,
            max_turn_continuations: 4,
            context_window: None,
            auto_compact: true,
            auto_compact_threshold: 80,
            system_prompt: "\
You are kxai, a helpful AI assistant integrated with a codebase. \
You can search files, read and write code, run commands, and spawn coding tasks. \
Always explain what you are doing. \
When you use a tool, wait for its result before responding to the user."
                .into(),
        }
    }
}

#[derive(Debug)]
pub enum ChatEvent {
    Token(String),
    ToolCallMade {
        id: String,
        name: String,
        args: serde_json::Value,
    },
    ToolSuccess {
        id: String,
        output: String,
    },
    ToolError {
        id: String,
        name: String,
        error: String,
    },
    ConfirmRequest {
        id: String,
        name: String,
        details: String,
        response: tokio::sync::oneshot::Sender<ConfirmationAction>,
    },
    TokenUsage(u64),
    LlmCallCompleted(LlmCallTelemetry),
    ContextWarning {
        estimated_tokens: u64,
        percent: u8,
    },
    Done,
    Error(String),
}

#[async_trait]
pub trait ChatBackend: Send + Sync {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        system_prompt: Option<&str>,
        tools: &[ToolDef],
    ) -> Result<ChatResponse, String>;

    async fn chat_with_context(
        &self,
        messages: &[ChatMessage],
        system_prompt: Option<&str>,
        tools: &[ToolDef],
        _request_context: &LlmRequestContext,
    ) -> Result<ChatResponse, String> {
        self.chat(messages, system_prompt, tools).await
    }
}

pub struct Conversation {
    pub system_prompt: Option<String>,
    pub messages: Vec<ChatMessage>,
    pub request_context: LlmRequestContext,
}

impl Conversation {
    pub fn new(system_prompt: Option<String>) -> Self {
        Self {
            system_prompt,
            messages: Vec::new(),
            request_context: LlmRequestContext::default(),
        }
    }
}

pub struct ConversationalAgent {
    backend: Arc<dyn ChatBackend>,
    tools: Vec<Arc<dyn Tool>>,
    pub config: ChatConfig,
    pub conversation: Conversation,
    pub token_usage: u64,
}

impl ConversationalAgent {
    pub fn new(
        backend: Arc<dyn ChatBackend>,
        tools: Vec<Arc<dyn Tool>>,
        config: ChatConfig,
    ) -> Self {
        let system_prompt = Some(config.system_prompt.clone());
        let context_window = config.context_window;
        Self {
            backend,
            tools,
            config,
            conversation: Conversation {
                request_context: LlmRequestContext {
                    purpose: "chat".into(),
                    context_window,
                    ..LlmRequestContext::default()
                },
                ..Conversation::new(system_prompt)
            },
            token_usage: 0,
        }
    }

    pub async fn process_turn(
        &mut self,
        user_input: String,
        events: mpsc::UnboundedSender<ChatEvent>,
    ) -> Result<(), String> {
        self.conversation
            .messages
            .push(ChatMessage::user(&user_input));
        self.process_existing_turn(events).await
    }

    pub async fn process_existing_turn(
        &mut self,
        events: mpsc::UnboundedSender<ChatEvent>,
    ) -> Result<(), String> {
        let mut observer = ChatLoopObserver {
            events: events.clone(),
            allow_destructive: self.config.allow_destructive,
            starting_token_usage: self.token_usage,
        };
        let outcome = run_tool_loop(
            self.backend.as_ref(),
            &self.tools,
            &mut self.conversation,
            ToolLoopConfig::new(self.config.max_turns)
                .with_max_continuations(self.config.max_turn_continuations),
            &mut observer,
        )
        .await?;
        self.config.allow_destructive = observer.allow_destructive;
        self.token_usage = self.token_usage.saturating_add(outcome.token_usage);
        let _ = events.send(ChatEvent::Done);
        Ok(())
    }
}

struct ChatLoopObserver {
    events: mpsc::UnboundedSender<ChatEvent>,
    allow_destructive: bool,
    starting_token_usage: u64,
}

#[async_trait]
impl ToolLoopObserver for ChatLoopObserver {
    async fn on_model_response(&mut self, response: &ChatResponse) {
        if let Some(telemetry) = &response.telemetry {
            let _ = self
                .events
                .send(ChatEvent::LlmCallCompleted(telemetry.clone()));
        }
    }

    async fn on_context_pressure(&mut self, estimated_tokens: u64, percent: u8) {
        let _ = self.events.send(ChatEvent::ContextWarning {
            estimated_tokens,
            percent,
        });
    }

    async fn on_token(&mut self, token: &str) {
        let _ = self.events.send(ChatEvent::Token(token.to_string()));
    }

    async fn on_token_usage(&mut self, total: u64) {
        let _ = self
            .events
            .send(ChatEvent::TokenUsage(self.starting_token_usage + total));
    }

    async fn on_tool_call(&mut self, call: &ToolCall) {
        let _ = self.events.send(ChatEvent::ToolCallMade {
            id: call.id.clone(),
            name: call.name.clone(),
            args: call.args.clone(),
        });
    }

    async fn before_tool_call(&mut self, call: &ToolCall, def: &ToolDef) -> ToolDecision {
        if !def.is_destructive || self.allow_destructive {
            return ToolDecision::Execute;
        }

        let details = format!("{} with args: {}", call.name, call.args);
        let (tx, rx) = tokio::sync::oneshot::channel::<ConfirmationAction>();
        let _ = self.events.send(ChatEvent::ConfirmRequest {
            id: call.id.clone(),
            name: call.name.clone(),
            details,
            response: tx,
        });

        match rx.await {
            Ok(ConfirmationAction::AllowOnce) => ToolDecision::Execute,
            Ok(ConfirmationAction::AllowSession) => {
                self.allow_destructive = true;
                ToolDecision::Execute
            }
            Ok(ConfirmationAction::AllowDir) => ToolDecision::Execute,
            Ok(ConfirmationAction::AskAgent(message)) => ToolDecision::AddUserMessage {
                result: ToolResult::Error(format!(
                    "destructive tool '{}' was not executed; user asked agent: {}",
                    call.name, message
                )),
                message,
            },
            Ok(ConfirmationAction::Deny) | Err(_) => {
                ToolDecision::Skip(ToolResult::Error("destructive tool blocked by user".into()))
            }
        }
    }

    async fn on_tool_result(&mut self, call: &ToolCall, result: &ToolResult) {
        match result {
            ToolResult::Text(text) => {
                let _ = self.events.send(ChatEvent::ToolSuccess {
                    id: call.id.clone(),
                    output: text.clone(),
                });
            }
            ToolResult::Error(error) => {
                let _ = self.events.send(ChatEvent::ToolError {
                    id: call.id.clone(),
                    name: call.name.clone(),
                    error: error.clone(),
                });
            }
        }
    }

    async fn on_max_turns(&mut self, message: &str) {
        let _ = self.events.send(ChatEvent::Token(message.into()));
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[tokio::test]
    async fn tool_success_event_keeps_the_complete_output() {
        let (events, mut rx) = mpsc::unbounded_channel();
        let mut observer = ChatLoopObserver {
            events,
            allow_destructive: false,
            starting_token_usage: 0,
        };
        let call = ToolCall {
            id: "call-1".into(),
            name: "read_file".into(),
            args: json!({}),
        };
        let output = "界".repeat(200);

        observer
            .on_tool_result(&call, &ToolResult::Text(output.clone()))
            .await;

        assert!(matches!(
            rx.recv().await,
            Some(ChatEvent::ToolSuccess {
                id,
                output: event_output
            }) if id == "call-1" && event_output == output
        ));
    }
}
