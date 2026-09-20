use std::path::PathBuf;

use async_trait::async_trait;
use koteli_core::chat::ChatFailure;
use koteli_core::chat::ChatResponse;
use koteli_core::event::EventBus;
use koteli_core::tool::{ToolCall, ToolDef, ToolResult};
use koteli_core::tool_loop::{ToolDecision, ToolLoopObserver, tool_result_message};
use koteli_shared::event::Event;
use koteli_shared::id::{AgentId, TaskId};
use koteli_shared::message::Message as MailboxMessage;
use tokio::sync::mpsc;
use tracing::{info, warn};

use super::changes::ChangeTracker;

pub struct WorkerLoopObserver {
    agent_id: AgentId,
    task_id: TaskId,
    bus: EventBus,
    change_tracker: ChangeTracker,
    mailbox_rx: Option<mpsc::Receiver<MailboxMessage>>,
}

impl WorkerLoopObserver {
    pub fn new(
        agent_id: AgentId,
        task_id: TaskId,
        bus: EventBus,
        change_tracker: ChangeTracker,
        mailbox_rx: Option<mpsc::Receiver<MailboxMessage>>,
    ) -> Self {
        Self {
            agent_id,
            task_id,
            bus,
            change_tracker,
            mailbox_rx,
        }
    }

    pub fn into_change_tracker(self) -> ChangeTracker {
        self.change_tracker
    }
}

#[async_trait]
impl ToolLoopObserver for WorkerLoopObserver {
    async fn before_model_turn(&mut self, turn: u32) -> Result<(), ChatFailure> {
        if let Some(rx) = self.mailbox_rx.as_mut() {
            while let Ok(message) = rx.try_recv() {
                if matches!(message, MailboxMessage::Shutdown) {
                    info!(
                        agent = %self.agent_id,
                        task = %self.task_id,
                        "shutdown received, aborting tool loop"
                    );
                    return Err(ChatFailure::invalid("agent cancelled via shutdown message"));
                }
            }
        }
        info!(
            agent = %self.agent_id,
            task = %self.task_id,
            turn,
            "agent think turn"
        );
        Ok(())
    }

    async fn on_model_response(&mut self, response: &ChatResponse) {
        if let Some(telemetry) = &response.telemetry {
            let _ = self
                .bus
                .publish(
                    Event::LLMCallCompleted {
                        agent_id: self.agent_id,
                        task_id: self.task_id,
                        telemetry: telemetry.clone(),
                    },
                    Some(self.agent_id),
                    None,
                    None,
                )
                .await;
        }
        let step = if response.reasoning.is_empty() {
            response.content.clone()
        } else {
            response.reasoning.clone()
        };
        let _ = self
            .bus
            .publish(
                Event::AgentNodeThinking {
                    id: self.agent_id,
                    task_id: self.task_id,
                    step,
                },
                Some(self.agent_id),
                None,
                None,
            )
            .await;
    }

    async fn on_reasoning(&mut self, delta: &str) {
        let _ = self
            .bus
            .publish(
                Event::AIThinkToken {
                    agent_id: self.agent_id,
                    task_id: self.task_id,
                    token: delta.to_string(),
                },
                Some(self.agent_id),
                None,
                None,
            )
            .await;
    }

    async fn on_context_pressure(&mut self, estimated_tokens: u64, percent: u8) {
        warn!(
            agent = %self.agent_id,
            task = %self.task_id,
            estimated_tokens,
            percent,
            "worker context is nearing its configured window"
        );
    }

    async fn on_tool_result(&mut self, call: &ToolCall, result: &ToolResult) {
        let result_text = tool_result_message(result);
        let _ = self
            .bus
            .publish(
                Event::AgentNodeToolCall {
                    id: self.agent_id,
                    task_id: self.task_id,
                    tool: call.name.clone(),
                    args: serde_json::to_string(&call.args).unwrap_or_default(),
                    result: result_text,
                },
                Some(self.agent_id),
                None,
                None,
            )
            .await;

        match result {
            ToolResult::Text(_) => {
                info!(agent = %self.agent_id, tool = call.name, "tool succeeded");
                if call.name == "write_file"
                    && let (Some(path), Some(content)) = (
                        call.args.get("path").and_then(|value| value.as_str()),
                        call.args.get("content").and_then(|value| value.as_str()),
                    )
                {
                    self.change_tracker
                        .record_write(PathBuf::from(path), content.as_bytes().to_vec())
                        .await;
                }
                if call.name == "edit_file"
                    && let Some(path) = call.args.get("path").and_then(|value| value.as_str())
                {
                    self.change_tracker
                        .record_current_write(PathBuf::from(path))
                        .await;
                }
            }
            ToolResult::Error(error) => {
                warn!(
                    agent = %self.agent_id,
                    tool = call.name,
                    error = %error,
                    "tool failed"
                );
            }
        }
    }

    async fn before_tool_call(&mut self, call: &ToolCall, _def: &ToolDef) -> ToolDecision {
        if matches!(call.name.as_str(), "write_file" | "edit_file")
            && let Some(path) = call.args.get("path").and_then(|value| value.as_str())
        {
            self.change_tracker
                .observe_write_target(PathBuf::from(path))
                .await;
        }
        ToolDecision::Execute
    }
}
