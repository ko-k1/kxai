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

    /// Asks the daemon's graph for everything an agent did; the answer
    /// replaces the graph node when it arrives.
    pub fn load_agent_history(&self, agent_id: &AgentId) -> Result<(), DaemonCommandError> {
        self.service.try_send(DaemonCommand::LoadNode(*agent_id))
    }

    /// Asks for the events the daemon keeps for `task_id`; they merge into
    /// its open detail view when they arrive.
    pub fn load_task_events(&self, task_id: &TaskId) -> Result<(), DaemonCommandError> {
        self.service
            .try_send(DaemonCommand::LoadTaskEvents(*task_id))
    }

    /// Type one line into a running interactive `bash` call's terminal. The
    /// daemon delivers it to the call waiting on `(conversation_id, call_id)`.
    pub fn send_agent_input(
        &self,
        conversation_id: &str,
        call_id: &str,
        input: &str,
    ) -> Result<(), DaemonCommandError> {
        self.service.try_send(DaemonCommand::ChatInput {
            conversation_id: conversation_id.to_owned(),
            call_id: call_id.to_owned(),
            input: input.to_owned(),
        })
    }
}
