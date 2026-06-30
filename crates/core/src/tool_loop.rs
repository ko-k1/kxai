use std::sync::Arc;

use async_trait::async_trait;

use crate::chat::{ChatBackend, ChatResponse, Conversation};
use crate::tool::{ChatMessage, Tool, ToolCall, ToolDef, ToolResult};

#[derive(Debug, Clone)]
pub struct ToolLoopConfig {
    pub max_turns: u32,
    pub max_turn_message: String,
}

impl ToolLoopConfig {
    pub fn new(max_turns: u32) -> Self {
        Self {
            max_turns,
            max_turn_message: "Reached maximum turn limit.".into(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ToolLoopOutcome {
    pub final_content: String,
    pub token_usage: u64,
    pub turns: u32,
    pub hit_turn_limit: bool,
}

#[derive(Debug, Clone)]
pub enum ToolDecision {
    Execute,
    Skip(ToolResult),
    AddUserMessage { message: String, result: ToolResult },
}

#[async_trait]
pub trait ToolLoopObserver: Send {
    async fn before_model_turn(&mut self, _turn: u32) -> Result<(), String> {
        Ok(())
    }

    async fn on_model_response(&mut self, _response: &ChatResponse) {}

    async fn on_token(&mut self, _token: &str) {}

    async fn on_token_usage(&mut self, _total: u64) {}

    async fn on_tool_call(&mut self, _call: &ToolCall) {}

    async fn before_tool_call(&mut self, _call: &ToolCall, _def: &ToolDef) -> ToolDecision {
        ToolDecision::Execute
    }

    async fn on_tool_result(&mut self, _call: &ToolCall, _result: &ToolResult) {}

    async fn on_max_turns(&mut self, _message: &str) {}
}

pub struct NoopToolLoopObserver;

#[async_trait]
impl ToolLoopObserver for NoopToolLoopObserver {}

pub async fn run_tool_loop(
    backend: &dyn ChatBackend,
    tools: &[Arc<dyn Tool>],
    conversation: &mut Conversation,
    config: ToolLoopConfig,
    observer: &mut dyn ToolLoopObserver,
) -> Result<ToolLoopOutcome, String> {
    let tool_defs: Vec<ToolDef> = tools.iter().map(|t| t.def()).collect();
    let mut accumulated_tokens = 0u64;

    for turn in 0..config.max_turns {
        observer.before_model_turn(turn).await?;

        let response = backend
            .chat(
                &conversation.messages,
                conversation.system_prompt.as_deref(),
                &tool_defs,
            )
            .await?;

        accumulated_tokens = accumulated_tokens.saturating_add(response.token_usage);
        observer.on_model_response(&response).await;
        observer.on_token_usage(accumulated_tokens).await;

        for token in response.content.split_inclusive(' ') {
            observer.on_token(token).await;
        }

        if response.tool_calls.is_empty() {
            conversation
                .messages
                .push(ChatMessage::assistant(&response.content));
            return Ok(ToolLoopOutcome {
                final_content: response.content,
                token_usage: accumulated_tokens,
                turns: turn + 1,
                hit_turn_limit: false,
            });
        }

        conversation
            .messages
            .push(ChatMessage::assistant_with_tool_calls(
                &response.content,
                response.tool_calls.clone(),
            ));

        for call in &response.tool_calls {
            observer.on_tool_call(call).await;
            let result = execute_tool_call(tools, call, conversation, observer).await;
            observer.on_tool_result(call, &result).await;
            conversation
                .messages
                .push(ChatMessage::tool(&call.id, tool_result_message(&result)));
        }
    }

    let message = config.max_turn_message;
    conversation.messages.push(ChatMessage::assistant(&message));
    observer.on_max_turns(&message).await;
    Ok(ToolLoopOutcome {
        final_content: message,
        token_usage: accumulated_tokens,
        turns: config.max_turns,
        hit_turn_limit: true,
    })
}

async fn execute_tool_call(
    tools: &[Arc<dyn Tool>],
    call: &ToolCall,
    conversation: &mut Conversation,
    observer: &mut dyn ToolLoopObserver,
) -> ToolResult {
    let Some(tool) = tools.iter().find(|tool| tool.def().name == call.name) else {
        return ToolResult::Error(format!("unknown tool: {}", call.name));
    };

    let def = tool.def();
    match observer.before_tool_call(call, &def).await {
        ToolDecision::Execute => tool.call(call.args.clone()).await,
        ToolDecision::Skip(result) => result,
        ToolDecision::AddUserMessage { message, result } => {
            conversation.messages.push(ChatMessage::user(message));
            result
        }
    }
}

pub fn tool_result_message(result: &ToolResult) -> String {
    match result {
        ToolResult::Text(text) => text.clone(),
        ToolResult::Error(error) => format!("error: {error}"),
    }
}
