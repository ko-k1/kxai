use koteli_shared::id::{AgentId, TaskId};
use koteli_shared::message::AgentSteer;

use super::service::DaemonCommand;
use super::{DaemonCommandError, DaemonHandle};

impl DaemonHandle {
    pub fn cancel_task(&self, id: &TaskId) -> Result<(), DaemonCommandError> {
        self.service.try_send(DaemonCommand::Cancel(*id))
    }

    pub fn retry_task(&self, id: &TaskId) -> Result<(), DaemonCommandError> {
        self.service.try_send(DaemonCommand::Retry(*id))
    }

    pub fn steer_agent(
        &self,
        agent_id: &AgentId,
        steer: AgentSteer,
    ) -> Result<(), DaemonCommandError> {
        self.service.try_send(DaemonCommand::Steer {
            agent_id: *agent_id,
            steer,
        })
    }

    pub fn submit_task(&self, description: &str, targets: &str) -> Result<(), DaemonCommandError> {
        let targets = targets
            .lines()
            .map(str::trim)
            .filter(|target| !target.is_empty())
            .map(str::to_owned)
            .collect();
        self.service.try_send(DaemonCommand::Submit {
            description: description.to_owned(),
            targets,
        })
    }
}
