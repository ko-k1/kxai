//! Typed running-agent use cases.

use koteli_core::runtime::RuntimeHandle;
use koteli_protocol::{AgentKilledResult, AgentProfileEntry};
use koteli_shared::id::AgentId;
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
