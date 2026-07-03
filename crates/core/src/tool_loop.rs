use std::sync::Arc;

use async_trait::async_trait;

use crate::chat::{ChatBackend, ChatResponse, Conversation};
use crate::tool::{ChatMessage, ChatRole, Tool, ToolCall, ToolDef, ToolResult};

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
        normalize_tool_call_messages(&mut conversation.messages);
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

        let mut deferred_user_messages = Vec::new();
        for call in &response.tool_calls {
            observer.on_tool_call(call).await;
            let execution = execute_tool_call(tools, call, observer).await;
            observer.on_tool_result(call, &execution.result).await;
            conversation.messages.push(ChatMessage::tool(
                &call.id,
                tool_result_message(&execution.result),
            ));
            if let Some(message) = execution.deferred_user_message {
                deferred_user_messages.push(message);
            }
        }

        for message in deferred_user_messages {
            conversation.messages.push(ChatMessage::user(message));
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

#[derive(Debug, Clone)]
struct ToolExecution {
    result: ToolResult,
    deferred_user_message: Option<String>,
}

async fn execute_tool_call(
    tools: &[Arc<dyn Tool>],
    call: &ToolCall,
    observer: &mut dyn ToolLoopObserver,
) -> ToolExecution {
    let Some(tool) = tools.iter().find(|tool| tool.def().name == call.name) else {
        return ToolExecution {
            result: ToolResult::Error(format!("unknown tool: {}", call.name)),
            deferred_user_message: None,
        };
    };

    let def = tool.def();
    match observer.before_tool_call(call, &def).await {
        ToolDecision::Execute => ToolExecution {
            result: tool.call(call.args.clone()).await,
            deferred_user_message: None,
        },
        ToolDecision::Skip(result) => ToolExecution {
            result,
            deferred_user_message: None,
        },
        ToolDecision::AddUserMessage { message, result } => ToolExecution {
            result,
            deferred_user_message: Some(message),
        },
    }
}

pub(crate) fn normalize_tool_call_messages(messages: &mut Vec<ChatMessage>) {
    let mut normalized = Vec::with_capacity(messages.len());
    let mut i = 0;

    while i < messages.len() {
        let message = messages[i].clone();
        if message.role != ChatRole::Assistant || message.tool_calls.is_empty() {
            normalized.push(message);
            i += 1;
            continue;
        }

        let required_ids: Vec<&str> = message
            .tool_calls
            .iter()
            .map(|call| call.id.as_str())
            .collect();
        let mut matched_positions: Vec<usize> = Vec::with_capacity(required_ids.len());
        let mut scan = i + 1;

        while scan < messages.len() && matched_positions.len() < required_ids.len() {
            let candidate = &messages[scan];
            if candidate.role == ChatRole::Assistant && !candidate.tool_calls.is_empty() {
                break;
            }

            if candidate.role == ChatRole::Tool
                && let Some(tool_call_id) = candidate.tool_call_id.as_deref()
                && required_ids.contains(&tool_call_id)
                && !matched_positions
                    .iter()
                    .any(|pos| messages[*pos].tool_call_id.as_deref() == Some(tool_call_id))
            {
                matched_positions.push(scan);
            }

            scan += 1;
        }

        if matched_positions.len() != required_ids.len() {
            normalized.push(message);
            i += 1;
            continue;
        }

        normalized.push(message);
        for pos in &matched_positions {
            normalized.push(messages[*pos].clone());
        }

        let last_matched_position = *matched_positions
            .iter()
            .max()
            .expect("matched positions are non-empty");
        for (pos, message) in messages
            .iter()
            .enumerate()
            .take(last_matched_position + 1)
            .skip(i + 1)
        {
            if !matched_positions.contains(&pos) {
                normalized.push(message.clone());
            }
        }

        i = last_matched_position + 1;
    }

    *messages = normalized;
}

pub fn tool_result_message(result: &ToolResult) -> String {
    match result {
        ToolResult::Text(text) => text.clone(),
        ToolResult::Error(error) => format!("error: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tool_call(id: &str) -> ToolCall {
        ToolCall {
            id: id.into(),
            name: "search".into(),
            args: json!({}),
        }
    }

    #[test]
    fn normalizes_legacy_tool_result_after_user_message() {
        let mut messages = vec![
            ChatMessage::assistant_with_tool_calls("running", vec![tool_call("call_1")]),
            ChatMessage::user("explain first"),
            ChatMessage::tool("call_1", "result"),
        ];

        normalize_tool_call_messages(&mut messages);

        assert_eq!(messages[0].role, ChatRole::Assistant);
        assert_eq!(messages[1].role, ChatRole::Tool);
        assert_eq!(messages[1].tool_call_id.as_deref(), Some("call_1"));
        assert_eq!(messages[2].role, ChatRole::User);
        assert_eq!(messages[2].content, "explain first");
    }

    #[test]
    fn normalizes_multiple_tool_results_before_deferred_users() {
        let mut messages = vec![
            ChatMessage::assistant_with_tool_calls(
                "running",
                vec![tool_call("call_1"), tool_call("call_2")],
            ),
            ChatMessage::user("why call one?"),
            ChatMessage::tool("call_1", "one"),
            ChatMessage::user("why call two?"),
            ChatMessage::tool("call_2", "two"),
        ];

        normalize_tool_call_messages(&mut messages);

        assert_eq!(messages[0].role, ChatRole::Assistant);
        assert_eq!(messages[1].role, ChatRole::Tool);
        assert_eq!(messages[1].tool_call_id.as_deref(), Some("call_1"));
        assert_eq!(messages[2].role, ChatRole::Tool);
        assert_eq!(messages[2].tool_call_id.as_deref(), Some("call_2"));
        assert_eq!(messages[3].role, ChatRole::User);
        assert_eq!(messages[3].content, "why call one?");
        assert_eq!(messages[4].role, ChatRole::User);
        assert_eq!(messages[4].content, "why call two?");
    }

    #[test]
    fn leaves_missing_tool_result_history_unchanged() {
        let mut messages = vec![
            ChatMessage::assistant_with_tool_calls(
                "running",
                vec![tool_call("call_1"), tool_call("call_2")],
            ),
            ChatMessage::user("explain first"),
            ChatMessage::tool("call_1", "one"),
        ];

        normalize_tool_call_messages(&mut messages);

        assert_eq!(messages[0].role, ChatRole::Assistant);
        assert_eq!(messages[1].role, ChatRole::User);
        assert_eq!(messages[2].role, ChatRole::Tool);
        assert_eq!(messages[2].tool_call_id.as_deref(), Some("call_1"));
    }
}
