use std::time::{Duration, Instant};

use koteli_shared::event::Event;

use crate::model::tasks::TaskListModel;

use super::DaemonHandle;
use super::service::{DaemonCommand, DaemonServiceEvent};

// ponytail: fixed local retry; add backoff only if daemon discovery becomes remote.
const RECONNECT_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Debug, Default, PartialEq, Eq)]
pub struct DaemonPollResult {
    pub disconnected: bool,
    pub error: Option<String>,
    pub visible_changed: bool,
}

impl DaemonHandle {
    pub fn poll_events(
        &mut self,
        tasks: &mut TaskListModel,
        token_usage: &mut u64,
    ) -> DaemonPollResult {
        let mut result = DaemonPollResult {
            error: self.pending_error.take(),
            ..DaemonPollResult::default()
        };
        result.visible_changed = result.error.is_some();
        loop {
            let service_event = match self.service.try_recv() {
                Ok(event) => event,
                Err(tokio::sync::mpsc::error::TryRecvError::Empty) => break,
                Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                    result.disconnected = true;
                    break;
                }
            };
            result.visible_changed = true;
            let frame = match service_event {
                DaemonServiceEvent::DaemonEvent(frame) => frame,
                DaemonServiceEvent::TasksRefreshed(new_tasks) => {
                    // Children follow their parent, so the list's rows and
                    // its selection index agree with the drawn tree.
                    tasks.tasks = koteli_protocol::task_tree(&new_tasks)
                        .into_iter()
                        .map(|(_, task)| task.clone())
                        .collect();
                    // The graph roots each session's agents at its chat.
                    tasks.graph.set_tasks(&new_tasks);
                    continue;
                }
                DaemonServiceEvent::StatusRefreshed(status) => {
                    self.apply_status(status);
                    continue;
                }
                DaemonServiceEvent::CommandFailed { operation, message } => {
                    result.error = Some(format!("Failed to {operation}: {message}"));
                    continue;
                }
                DaemonServiceEvent::Disconnected(message) => {
                    result.disconnected = true;
                    result.error = Some(format!("Daemon disconnected: {message}"));
                    continue;
                }
            };
            match &frame.event.event {
                Event::TaskCreated(_)
                | Event::TaskStarted(_)
                | Event::TaskCompleted(_, _)
                | Event::TaskFailed(_, _) => {
                    // A task's end settles its graph nodes, as the web does.
                    match &frame.event.event {
                        Event::TaskCompleted(task_id, result) => {
                            tasks.graph.settle_task(*task_id, result.is_err());
                        }
                        Event::TaskFailed(task_id, _) => tasks.graph.settle_task(*task_id, true),
                        _ => {}
                    }
                    self.auto_refresh_now();
                }
                Event::AIThinkStarted { .. } => {
                    tasks.start_thinking();
                }
                Event::AIThinkToken { token, .. } => {
                    tasks.add_think_token(token);
                }
                Event::AIThinkCompleted {
                    token_usage: usage, ..
                } => {
                    *token_usage = token_usage.saturating_add(*usage);
                    let reasoning = frame.event.reasoning.as_deref().unwrap_or("").to_string();
                    tasks.finish_thinking(reasoning);
                }
                Event::AgentNodeSpawned {
                    id,
                    parent_id,
                    label,
                    task_id,
                } => {
                    tasks
                        .graph
                        .add_node(*id, *parent_id, label, &task_id.to_string());
                }
                Event::AgentNodeThinking { id, step, .. } => {
                    tasks.graph.add_thinking_step(*id, step);
                }
                Event::AgentNodeToolCall {
                    id,
                    tool,
                    args,
                    result,
                    ..
                } => {
                    tasks.graph.add_tool_call(*id, tool, args, result);
                }
                Event::AgentNodeOutput { id, summary, .. } => {
                    tasks.graph.set_output(*id, summary);
                }
                Event::AgentNodeMessage {
                    id, role, content, ..
                } => {
                    tasks.graph.add_message(*id, *role, content);
                }
                Event::AgentNodeControl { id, mode, .. } => {
                    tasks.graph.set_control(*id, *mode);
                }
                Event::AgentNodeApproval {
                    id,
                    call_id,
                    tool,
                    args,
                    state,
                    ..
                } => {
                    tasks.graph.set_approval(*id, call_id, tool, args, *state);
                }
                _ => {
                    let s = frame
                        .event
                        .event
                        .format_readable_with_reasoning(frame.event.reasoning.as_deref());
                    tasks.push_event(&s);
                }
            }
        }

        result
    }

    pub fn reconnect_due(&mut self) -> bool {
        if self.client.is_some() || self.last_refresh.elapsed() < RECONNECT_INTERVAL {
            return false;
        }
        self.last_refresh = Instant::now();
        true
    }

    pub fn auto_refresh(&mut self) {
        if self.last_refresh.elapsed().as_secs() >= 5 {
            self.auto_refresh_now();
        }
    }

    fn auto_refresh_now(&mut self) {
        self.last_refresh = Instant::now();
        if let Err(error) = self.service.try_send(DaemonCommand::Refresh) {
            self.pending_error = Some(format!("Failed to refresh daemon: {error}"));
        }
    }

    pub fn refresh(&mut self) -> Result<(), super::DaemonCommandError> {
        self.last_refresh = Instant::now();
        self.service.try_send(DaemonCommand::Refresh)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disconnected_event_stream_and_reconnect_timer_are_reported() {
        let mut daemon = DaemonHandle::disconnected();
        let mut tasks = TaskListModel::new();
        let mut tokens = 0;

        assert!(daemon.poll_events(&mut tasks, &mut tokens).disconnected);
        assert!(!daemon.reconnect_due());

        daemon.last_refresh = Instant::now() - RECONNECT_INTERVAL;
        assert!(daemon.reconnect_due());
        assert!(!daemon.reconnect_due());
    }
}
