//! Runs turns with the core agent inside this process — a test fake.
//!
//! WHY: production turns run in the daemon, but the model's state machine
//! (busy flags, retry staging, footers) is what these tests pin down. Driving it
//! with the real core agent against fake backends keeps those tests about the
//! model rather than about a transport.

use std::sync::Arc;

use koteli_core::chat::{CHAT_EVENT_CHANNEL_CAPACITY, ChatBackend, ChatEvent, ConversationalAgent};
use koteli_core::tool::AgentToolRuntime;
use tokio::sync::{mpsc, oneshot};

use super::AgentTurnResult;
use super::turn_launch::{TurnInput, TurnLauncher, TurnRequest, TurnStream};

pub(crate) struct InProcessTurns {
    backend: Arc<dyn ChatBackend>,
    tools: AgentToolRuntime,
}

impl InProcessTurns {
    pub(crate) fn new(backend: Arc<dyn ChatBackend>, tools: impl Into<AgentToolRuntime>) -> Self {
        Self {
            backend,
            tools: tools.into(),
        }
    }
}

impl TurnLauncher for InProcessTurns {
    fn launch(&self, request: TurnRequest) -> TurnStream {
        let backend = self.backend.clone();
        let tools = self.tools.clone();
        let (tx, events) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        let (done_tx, result) = oneshot::channel::<AgentTurnResult>();
        let task = tokio::spawn(async move {
            let TurnRequest {
                skill: _,
                history,
                input,
                config,
                previous_manifest,
                conversation_id,
                model_profile: _,
                model: _,
                // WHY ignored: nothing outlives this client, so nothing runs
                // unattended.
                unattended: _,
            } = request;
            let mut agent = ConversationalAgent::with_runtime(backend, tools, config);
            agent.conversation.messages = history;
            agent.conversation.request_context.previous_manifest = previous_manifest;
            agent.conversation.request_context.conversation_id = Some(conversation_id);
            let outcome = match input {
                TurnInput::Retry(failed) => {
                    agent.restore_failed_turn(failed);
                    agent.retry_failed_turn(tx.clone()).await
                }
                TurnInput::Fresh(prepared) => {
                    agent.process_prepared_turn(prepared, tx.clone()).await
                }
            };
            if let Err(error) = outcome {
                let _ = tx.send(ChatEvent::Error(error)).await;
            }
            let failed_turn = agent.take_failed_turn();
            let _ = done_tx.send(AgentTurnResult {
                messages: agent.conversation.messages,
                failed_turn,
                session_id: None,
            });
        });
        TurnStream {
            events,
            result,
            task,
            run: Default::default(),
        }
    }
}
