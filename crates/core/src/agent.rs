use async_trait::async_trait;
use kxai_shared::capability::Capability;
use kxai_shared::error::AgentError;
use kxai_shared::event::Event;
use kxai_shared::id::AgentId;
use kxai_shared::message::Message;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

use crate::event::EventBus;
use crate::message::Mailbox;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AgentRole {
    Coordinator,
    DomainLead,
    Worker,
    Reviewer,
    Planner,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AgentState {
    Spawned,
    Assembling,
    Executing,
    Validating,
    Passing,
    Failing,
    Retrying,
    Suspended,
    Destroyed,
}

impl AgentState {
    pub fn is_active(&self) -> bool {
        !matches!(self, AgentState::Destroyed)
    }

    pub fn can_transition_to(&self, next: AgentState) -> bool {
        match (self, next) {
            (AgentState::Spawned, AgentState::Assembling) => true,
            (AgentState::Assembling, AgentState::Executing) => true,
            (AgentState::Executing, AgentState::Validating) => true,
            (AgentState::Executing, AgentState::Suspended) => true,
            (AgentState::Suspended, AgentState::Executing) => true,
            (AgentState::Validating, AgentState::Passing) => true,
            (AgentState::Validating, AgentState::Failing) => true,
            (AgentState::Failing, AgentState::Retrying) => true,
            (AgentState::Failing, AgentState::Destroyed) => true,
            (AgentState::Retrying, AgentState::Executing) => true,
            (AgentState::Passing, AgentState::Destroyed) => true,
            _ => false,
        }
    }
}

#[async_trait]
pub trait AgentBehavior: Send + Sync {
    async fn handle_event(&self, event: &Event, bus: &EventBus);
    async fn execute(&self, mailbox: &mut Mailbox) -> Result<(), AgentError>;
    async fn suspend(&self);
    async fn resume(&self);
}

pub struct Agent {
    pub id: AgentId,
    pub role: AgentRole,
    pub capabilities: Vec<Capability>,
    pub state: AgentState,
    pub mailbox: Mailbox,
}

impl Agent {
    pub fn new(role: AgentRole, capabilities: Vec<Capability>) -> Self {
        let id = AgentId::new();
        Self {
            id,
            role,
            capabilities,
            state: AgentState::Spawned,
            mailbox: Mailbox::new(id),
        }
    }

    pub fn transition(&mut self, next: AgentState) -> Result<(), AgentError> {
        if !self.state.can_transition_to(next) {
            return Err(AgentError::SpawnFailed(format!(
                "invalid state transition: {:?} -> {:?}",
                self.state, next
            )));
        }
        self.state = next;
        Ok(())
    }

    pub fn sender(&self) -> mpsc::Sender<Message> {
        self.mailbox.sender()
    }
}
