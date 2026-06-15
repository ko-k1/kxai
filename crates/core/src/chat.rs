use std::sync::Arc;

use async_trait::async_trait;
use tokio::sync::mpsc;

use crate::tool::{ChatMessage, Tool, ToolCall, ToolDef};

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
    pub max_tokens: u64,
    pub system_prompt: String,
}

impl Default for ChatConfig {
    fn default() -> Self {
        Self {
            allow_destructive: false,
            max_turns: 50,
            max_tokens: 200_000,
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
        summary: String,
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
    Done,
    Error(String),
}

#[derive(Debug, Clone)]
pub struct ChatResponse {
    pub content: String,
    pub tool_calls: Vec<ToolCall>,
    pub token_usage: u64,
}

#[async_trait]
pub trait ChatBackend: Send + Sync {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        system_prompt: Option<&str>,
        tools: &[ToolDef],
    ) -> Result<ChatResponse, String>;
}

pub struct Conversation {
    pub system_prompt: Option<String>,
    pub messages: Vec<ChatMessage>,
}

impl Conversation {
    pub fn new(system_prompt: Option<String>) -> Self {
        Self {
            system_prompt,
            messages: Vec::new(),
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
        Self {
            backend,
            tools,
            config,
            conversation: Conversation::new(system_prompt),
            token_usage: 0,
        }
    }

    pub fn clear_conversation(&mut self) {
        self.conversation.messages.clear();
        self.token_usage = 0;
    }

    pub async fn process_turn(
        &mut self,
        user_input: String,
        events: mpsc::UnboundedSender<ChatEvent>,
    ) -> Result<(), String> {
        self.conversation
            .messages
            .push(ChatMessage::user(&user_input));

        let tool_defs: Vec<ToolDef> = self.tools.iter().map(|t| t.def()).collect();
        let mut turn_count = 0u32;

        loop {
            if turn_count >= self.config.max_turns {
                let msg = "Reached maximum turn limit.";
                self.conversation.messages.push(ChatMessage::assistant(msg));
                let _ = events.send(ChatEvent::Token(msg.into()));
                break;
            }
            turn_count += 1;

            let response = self
                .backend
                .chat(
                    &self.conversation.messages,
                    self.conversation.system_prompt.as_deref(),
                    &tool_defs,
                )
                .await?;

            self.token_usage = self.token_usage.saturating_add(response.token_usage);
            let _ = events.send(ChatEvent::TokenUsage(self.token_usage));

            for word in response.content.split_inclusive(' ') {
                let _ = events.send(ChatEvent::Token(word.to_string()));
            }

            if response.tool_calls.is_empty() {
                self.conversation
                    .messages
                    .push(ChatMessage::assistant(&response.content));
                let _ = events.send(ChatEvent::Done);
                return Ok(());
            }

            let tool_msg = if response.content.is_empty() {
                String::new()
            } else {
                format!("{}\n\n", response.content)
            };

            let mut tool_parts: Vec<String> = Vec::new();

            for tc in &response.tool_calls {
                let _ = events.send(ChatEvent::ToolCallMade {
                    id: tc.id.clone(),
                    name: tc.name.clone(),
                    args: tc.args.clone(),
                });

                let tool = match self.tools.iter().find(|t| t.def().name == tc.name) {
                    Some(t) => t.clone(),
                    None => {
                        let err = format!("unknown tool: {}", tc.name);
                        let _ = events.send(ChatEvent::ToolError {
                            id: tc.id.clone(),
                            name: tc.name.clone(),
                            error: err.clone(),
                        });
                        tool_parts.push(format!("[tool {} error: {err}]", tc.name));
                        continue;
                    }
                };

                let def = tool.def();
                if def.is_destructive && !self.config.allow_destructive {
                    let details = format!("{} with args: {}", tc.name, tc.args);
                    let (tx, rx) = tokio::sync::oneshot::channel::<ConfirmationAction>();
                    let _ = events.send(ChatEvent::ConfirmRequest {
                        id: tc.id.clone(),
                        name: tc.name.clone(),
                        details,
                        response: tx,
                    });

                    match rx.await {
                        Ok(ConfirmationAction::AllowOnce) => {}
                        Ok(ConfirmationAction::AllowSession) => {
                            self.config.allow_destructive = true;
                        }
                        Ok(ConfirmationAction::AllowDir) => {}
                        Ok(ConfirmationAction::AskAgent(msg)) => {
                            self.conversation.messages.push(ChatMessage::user(&msg));
                            tool_parts.push(format!("[tool {}: user asked agent to explain]", tc.name));
                            continue;
                        }
                        Ok(ConfirmationAction::Deny) | Err(_) => {
                            let err = "destructive tool blocked by user".to_string();
                            let _ = events.send(ChatEvent::ToolError {
                                id: tc.id.clone(),
                                name: tc.name.clone(),
                                error: err.clone(),
                            });
                            tool_parts.push(format!("[tool {} blocked by user]", tc.name));
                            continue;
                        }
                    }
                }

                match tool.call(tc.args.clone()).await {
                    crate::tool::ToolResult::Text(text) => {
                        let summary = if text.len() > 80 {
                            format!("{}... ({} chars)", &text[..80], text.len())
                        } else {
                            text.clone()
                        };
                        let _ = events.send(ChatEvent::ToolSuccess {
                            id: tc.id.clone(),
                            summary,
                        });
                        tool_parts.push(text);
                    }
                    crate::tool::ToolResult::Error(e) => {
                        let _ = events.send(ChatEvent::ToolError {
                            id: tc.id.clone(),
                            name: tc.name.clone(),
                            error: e.clone(),
                        });
                        tool_parts.push(format!("[tool {} error: {e}]", tc.name));
                    }
                }
            }

            let tool_results = tool_parts.join("\n\n---\n\n");
            let combined = format!("{tool_msg}Tool results:\n\n{tool_results}");
            self.conversation
                .messages
                .push(ChatMessage::assistant(&combined));
        }

        let _ = events.send(ChatEvent::Done);
        Ok(())
    }
}
