//! Typed running-agent use cases.

use koteli_core::runtime::{RuntimeError, RuntimeHandle};
use koteli_protocol::{AgentKilledResult, AgentProfileEntry, AgentSteeredResult};
use koteli_shared::id::AgentId;
use koteli_shared::message::{AgentSteer, Message};
use std::collections::HashMap;
use std::sync::Arc;
use tracing::info;

use crate::ApplicationBehaviorFactory;

use super::DaemonApplicationError;
use super::tasks::map_runtime_error;

#[derive(Clone)]
pub struct AgentService {
    runtime: RuntimeHandle,
    behaviors: Arc<ApplicationBehaviorFactory>,
}

impl AgentService {
    pub fn new(runtime: RuntimeHandle, behaviors: Arc<ApplicationBehaviorFactory>) -> Self {
        Self { runtime, behaviors }
    }

    pub async fn list_agents(&self) -> Result<Vec<String>, DaemonApplicationError> {
        let snapshot = self
            .runtime
            .snapshot()
            .await
            .map_err(|error| map_runtime_error("list agents", error))?;
        let mut ids: Vec<_> = snapshot
            .running_agents()
            .keys()
            .map(ToString::to_string)
            .collect();
        ids.sort();
        Ok(ids)
    }

    pub async fn kill_agent(
        &self,
        agent_id: AgentId,
    ) -> Result<AgentKilledResult, DaemonApplicationError> {
        let task_id = self
            .runtime
            .snapshot()
            .await
            .map_err(|error| map_runtime_error("query agent", error))?
            .running_agents()
            .get(&agent_id)
            .copied()
            .ok_or_else(|| {
                DaemonApplicationError::NotFound(format!("agent {agent_id} not found"))
            })?;
        info!("daemon application killing agent {agent_id} (task {task_id})");
        self.runtime
            .cancel_task(task_id)
            .await
            .map_err(|error| map_runtime_error("kill agent", error))?;
        Ok(AgentKilledResult {
            killed: agent_id.to_string(),
            task_id: task_id.to_string(),
        })
    }

    /// Puts a steering action in a running agent's mailbox. Workers act on
    /// it at their next boundary and report through events; a coordinator
    /// does not read steering messages.
    pub async fn steer(
        &self,
        agent_id: AgentId,
        steer: AgentSteer,
    ) -> Result<AgentSteeredResult, DaemonApplicationError> {
        validate_steer(&steer)?;
        let task_id = self
            .runtime
            .snapshot()
            .await
            .map_err(|error| map_runtime_error("query agent", error))?
            .running_agents()
            .get(&agent_id)
            .copied()
            .ok_or_else(|| {
                DaemonApplicationError::NotFound(format!("agent {agent_id} is not running"))
            })?;
        info!("daemon application steering agent {agent_id} (task {task_id})");
        self.runtime
            .send_to_agent(agent_id, Message::Steer(steer))
            .await
            .map_err(|error| match error {
                RuntimeError::AgentNotFound(_) | RuntimeError::AgentMailboxClosed(_) => {
                    DaemonApplicationError::NotFound(format!("agent {agent_id} is not running"))
                }
                RuntimeError::AgentMailboxFull(_) => DaemonApplicationError::InvalidInput(format!(
                    "agent {agent_id} has too many unread messages; try again shortly"
                )),
                error => map_runtime_error("steer agent", error),
            })?;
        Ok(AgentSteeredResult {
            agent_id: agent_id.to_string(),
            task_id: task_id.to_string(),
        })
    }

    pub fn profiles(&self) -> HashMap<String, AgentProfileEntry> {
        self.behaviors
            .profiles()
            .iter()
            .map(|(name, profile)| {
                (
                    name.clone(),
                    AgentProfileEntry {
                        name: profile.name.clone(),
                        description: profile.description.clone(),
                        provider: profile.provider.clone(),
                        model: profile.model.clone(),
                        context_window: profile.context_window,
                        tool_permissions: profile.tool_permissions,
                    },
                )
            })
            .collect()
    }
}

/// Longest message a human may send a worker in one ask.
const MAX_STEER_TEXT_CHARS: usize = 16 * 1024;

fn validate_steer(steer: &AgentSteer) -> Result<(), DaemonApplicationError> {
    let invalid = |reason: &str| Err(DaemonApplicationError::InvalidInput(reason.to_string()));
    match steer {
        AgentSteer::Ask { text } if text.trim().is_empty() => invalid("ask needs a non-empty text"),
        AgentSteer::Ask { text } if text.chars().count() > MAX_STEER_TEXT_CHARS => {
            invalid("ask text is longer than 16384 characters")
        }
        AgentSteer::Approve { call_id } | AgentSteer::Deny { call_id, .. }
            if call_id.trim().is_empty() =>
        {
            invalid("a tool decision needs the call_id it answers")
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steering_input_is_validated() {
        assert!(validate_steer(&AgentSteer::Ask { text: "hi".into() }).is_ok());
        assert!(validate_steer(&AgentSteer::Interrupt).is_ok());
        for bad in [
            AgentSteer::Ask { text: "  ".into() },
            AgentSteer::Ask {
                text: "x".repeat(MAX_STEER_TEXT_CHARS + 1),
            },
            AgentSteer::Approve {
                call_id: String::new(),
            },
            AgentSteer::Deny {
                call_id: " ".into(),
                reason: None,
            },
        ] {
            assert!(
                matches!(
                    validate_steer(&bad),
                    Err(DaemonApplicationError::InvalidInput(_))
                ),
                "{bad:?}"
            );
        }
    }
}
