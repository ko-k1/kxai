//! Typed running-agent use cases.

use koteli_core::runtime::{RuntimeError, RuntimeHandle};
use koteli_protocol::{AgentKilledResult, AgentProfileEntry, AgentSteeredResult};
use koteli_shared::id::AgentId;
use koteli_shared::message::{AgentSteer, Message};
use std::collections::HashMap;
use std::sync::Arc;
use tracing::{info, warn};

use crate::ApplicationBehaviorFactory;

use super::DaemonApplicationError;
use super::tasks::map_runtime_error;

#[derive(Clone)]
pub struct AgentService {
    /// The task runtime its agents run on; `None` without one (I-098 S5),
    /// when no agent runs.
    runtime: Option<RuntimeHandle>,
    behaviors: Arc<ApplicationBehaviorFactory>,
}

impl AgentService {
    pub fn new(runtime: Option<RuntimeHandle>, behaviors: Arc<ApplicationBehaviorFactory>) -> Self {
        Self { runtime, behaviors }
    }

    /// The task runtime, or `not_running` for `agent_id` without one.
    fn runtime_of(&self, agent_id: AgentId) -> Result<&RuntimeHandle, DaemonApplicationError> {
        self.runtime.as_ref().ok_or_else(|| {
            DaemonApplicationError::NotFound(format!("agent {agent_id} is not running"))
        })
    }

    pub async fn list_agents(&self) -> Result<Vec<String>, DaemonApplicationError> {
        let Some(runtime) = &self.runtime else {
            return Ok(Vec::new());
        };
        let snapshot = runtime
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
        let runtime = self.runtime_of(agent_id)?;
        let task_id = runtime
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
        runtime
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
        let runtime = self.runtime_of(agent_id)?;
        let task_id = runtime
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
        // WHY kept before it is sent: a worker resumed after a restart must
        // still get the human's words (I-059 S4b) and stay paused or under
        // the human's control (I-072 S3); a decision on one tool call means
        // nothing after a restart, which repeats the call.
        if let AgentSteer::Ask { text } = &steer
            && let Some(store) = self.behaviors.checkpoint_store()
            && let Err(error) = store.append_ask(task_id, text).await
        {
            warn!(agent = %agent_id, task = %task_id, %error, "an ask was not kept; it reaches the running worker but not one resumed after a restart");
        }
        if let Some(control) = kept_control(&steer)
            && let Some(store) = self.behaviors.checkpoint_store()
            && let Err(error) = store.set_control(task_id, control).await
        {
            warn!(agent = %agent_id, task = %task_id, %error, "a control request was not kept; it steers the running worker but not one resumed after a restart");
        }
        runtime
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
            .map(|(name, profile)| (name.clone(), profile_entry(profile)))
            .collect()
    }
}

/// The public view of `profile`, without its key, endpoint, or prompt.
fn profile_entry(profile: &koteli_core::agent::AgentProfile) -> AgentProfileEntry {
    AgentProfileEntry {
        name: profile.name.clone(),
        description: profile.description.clone(),
        provider: profile.provider.clone(),
        model: profile.model.clone(),
        context_window: profile.context_window,
        tool_permissions: profile.tool_permissions,
        // WHY always `Some`, even empty: it tells clients this daemon honors
        // model and reasoning overrides (I-043).
        reasoning: Some(profile.reasoning.clone()),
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

/// What `steer` keeps as the task's control request: `Some(Some(_))` to
/// keep one, `Some(None)` to forget it (`release`), `None` to leave it.
fn kept_control(steer: &AgentSteer) -> Option<Option<koteli_core::execution::ControlRequest>> {
    use koteli_core::execution::ControlRequest;
    match steer {
        AgentSteer::Interrupt => Some(Some(ControlRequest::Interrupt)),
        AgentSteer::TakeControl => Some(Some(ControlRequest::TakeControl)),
        AgentSteer::Release => Some(None),
        AgentSteer::Ask { .. } | AgentSteer::Approve { .. } | AgentSteer::Deny { .. } => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_profile_entry_reports_its_reasoning_levels_as_the_override_signal() {
        use koteli_shared::reasoning::ReasoningEffort;

        let mut profile = koteli_core::agent::AgentProfile {
            consistency: None,
            name: "fast".into(),
            description: "fast".into(),
            provider: "openai".into(),
            model: "small".into(),
            api_key: "secret".into(),
            base_url: Some("https://private.example".into()),
            temperature: None,
            context_window: None,
            prompt: "private".into(),
            tool_permissions: Default::default(),
            fallback: Vec::new(),
            escalate: None,
            budget_usd: None,
            reasoning: Vec::new(),
            capabilities: Vec::new(),
        };
        assert_eq!(profile_entry(&profile).reasoning, Some(Vec::new()));

        profile.reasoning = vec![ReasoningEffort::Medium];
        let entry = profile_entry(&profile);
        assert_eq!(entry.reasoning, Some(vec![ReasoningEffort::Medium]));
        let wire = serde_json::to_string(&entry).unwrap();
        assert!(wire.contains("\"reasoning\":[\"medium\"]"), "{wire}");
        assert!(
            !wire.contains("secret") && !wire.contains("private"),
            "{wire}"
        );
    }

    #[test]
    fn interrupt_and_control_are_kept_release_forgets_and_decisions_leave_them() {
        use koteli_core::execution::ControlRequest;
        let cases = [
            (AgentSteer::Interrupt, Some(Some(ControlRequest::Interrupt))),
            (
                AgentSteer::TakeControl,
                Some(Some(ControlRequest::TakeControl)),
            ),
            (AgentSteer::Release, Some(None)),
            (AgentSteer::Ask { text: "hi".into() }, None),
            (
                AgentSteer::Approve {
                    call_id: "c".into(),
                },
                None,
            ),
            (
                AgentSteer::Deny {
                    call_id: "c".into(),
                    reason: None,
                },
                None,
            ),
        ];
        for (steer, expected) in cases {
            assert_eq!(super::kept_control(&steer), expected, "{steer:?}");
        }
    }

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
