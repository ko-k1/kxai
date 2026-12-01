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
    /// Conversations the daemon added a notice to (ADR-0017), for the tabs
    /// showing them to read again.
    pub noticed: Vec<String>,
}

/// An event as a task's Events pane shows it, or `None` for the kinds the
/// pane leaves out: graph-only agent events, chat turns, streamed thinking,
/// and conversation notices.
pub(super) fn event_text(frame: &koteli_protocol::EventFrame) -> Option<String> {
    match &frame.event.event {
        Event::AIThinkStarted { .. }
        | Event::AIThinkToken { .. }
        | Event::AIThinkCompleted { .. }
        | Event::AgentNodeSpawned { .. }
        | Event::AgentNodeThinking { .. }
        | Event::AgentNodeToolCall { .. }
        | Event::AgentNodeOutput { .. }
        | Event::AgentNodeMessage { .. }
        | Event::AgentNodeControl { .. }
        | Event::AgentNodeApproval { .. }
        | Event::ChatTurnStarted { .. }
        | Event::ChatTurnAwaiting { .. }
        | Event::ChatTurnEnded { .. }
        | Event::ConversationNoticeAdded { .. } => None,
        event => Some(event.format_readable_with_reasoning(frame.event.reasoning.as_deref())),
    }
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
                // WHY the graph only: the task list was just fetched, and old
                // thinking, tokens, and log lines are not this session's.
                DaemonServiceEvent::History(frame) => {
                    tasks.graph.apply_at(&frame.event.event, frame.cursor);
                    continue;
                }
                DaemonServiceEvent::NodeLoaded(detail) => {
                    tasks.graph.load_detail(&detail);
                    continue;
                }
                DaemonServiceEvent::TaskEventsLoaded { task_id, events } => {
                    tasks.load_task_events(task_id, events);
                    continue;
                }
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
            // Agent events build the graph, and a task's end settles its
            // nodes, as the web does.
            tasks.graph.apply_at(&frame.event.event, frame.cursor);
            match &frame.event.event {
                Event::TaskCreated(_)
                | Event::TaskStarted(_)
                | Event::TaskCompleted(_, _)
                | Event::TaskFailed(_, _) => {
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
                Event::AgentNodeSpawned { .. }
                | Event::AgentNodeThinking { .. }
                | Event::AgentNodeToolCall { .. }
                | Event::AgentNodeOutput { .. }
                | Event::AgentNodeMessage { .. }
                | Event::AgentNodeControl { .. }
                | Event::AgentNodeApproval { .. }
                | Event::ChatTurnStarted { .. }
                | Event::ChatTurnAwaiting { .. }
                | Event::ChatTurnEnded { .. } => {}
                Event::ConversationNoticeAdded { session } => {
                    result.noticed.push(session.clone());
                }
                _ => {
                    let s = frame
                        .event
                        .event
                        .format_readable_with_reasoning(frame.event.reasoning.as_deref());
                    tasks.push_event(&s);
                    if let Some(task_id) = frame.event.event.task_id() {
                        tasks.record_task_event(task_id, frame.cursor, s);
                    }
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
    use koteli_protocol::EventFrame;
    use koteli_shared::id::{AgentId, TaskId};

    use super::super::service::DaemonService;
    use super::*;

    fn frame(cursor: u64, event: Event) -> EventFrame {
        EventFrame {
            subscription_id: 1,
            cursor,
            event: koteli_shared::event::EventRecord {
                id: koteli_shared::id::EventId::new(),
                timestamp: "2026-10-27T00:00:00Z".parse().unwrap(),
                agent_id: None,
                event,
                reasoning: None,
                parent_id: None,
            },
        }
    }

    #[test]
    fn history_rebuilds_the_graph_and_nothing_else() {
        let task = TaskId::new();
        let agent = AgentId::new();
        let history = [
            Event::TaskCreated(task),
            Event::AgentNodeSpawned {
                id: agent,
                parent_id: None,
                label: "implement".into(),
                task_id: task,
            },
            Event::AIThinkStarted {
                agent_id: agent,
                task_id: task,
                model: "fake".into(),
            },
            Event::AIThinkCompleted {
                agent_id: agent,
                task_id: task,
                token_usage: 50,
                latency_ms: 10,
                model: "fake".into(),
            },
            Event::TaskCompleted(task, Ok(())),
        ];
        let mut daemon = DaemonHandle::disconnected();
        daemon.service = DaemonService::with_events(
            history
                .into_iter()
                .enumerate()
                .map(|(cursor, event)| DaemonServiceEvent::History(frame(cursor as u64, event)))
                .collect(),
        );
        let mut tasks = TaskListModel::new();
        let mut tokens = 0;

        daemon.poll_events(&mut tasks, &mut tokens);

        let node = tasks.graph.node(&agent.to_string()).expect("replayed node");
        assert!(node.is_settled());
        assert_eq!(tokens, 0);
        assert!(!tasks.is_thinking());
        assert!(tasks.events.is_empty());
        // No refresh was asked of the (disconnected) service.
        assert_eq!(daemon.pending_error, None);

        // The same kind of event, live, counts and refreshes.
        daemon.service = DaemonService::with_events(vec![
            DaemonServiceEvent::DaemonEvent(frame(
                5,
                Event::AIThinkCompleted {
                    agent_id: agent,
                    task_id: task,
                    token_usage: 7,
                    latency_ms: 10,
                    model: "fake".into(),
                },
            )),
            DaemonServiceEvent::DaemonEvent(frame(6, Event::TaskCreated(TaskId::new()))),
        ]);
        daemon.poll_events(&mut tasks, &mut tokens);
        assert_eq!(tokens, 7);
        assert!(daemon.pending_error.unwrap().contains("refresh"));
    }

    #[test]
    fn a_loaded_agent_history_fills_the_pane_and_skips_events_it_holds() {
        let (agent, task) = (AgentId::new(), TaskId::new());
        let mut daemon_graph = koteli_graph::AgentGraph::new();
        daemon_graph.add_node(agent, None, "implement", &task.to_string());
        daemon_graph.add_message(
            agent,
            koteli_shared::event::AgentMessageRole::Task,
            "edit src/lib.rs",
        );
        let mut tasks = TaskListModel::new();
        tasks.graph =
            crate::model::graph::GraphData::from_snapshot(&daemon_graph.snapshot(5, true));
        let thought = |step: &str| Event::AgentNodeThinking {
            id: agent,
            task_id: task,
            step: step.into(),
        };
        daemon_graph.add_thinking_step(agent, "before the pane opened");
        let detail = daemon_graph.node_detail(&agent.to_string(), 8).unwrap();
        let mut daemon = DaemonHandle::disconnected();
        daemon.service = DaemonService::with_events(vec![
            DaemonServiceEvent::NodeLoaded(Box::new(detail)),
            DaemonServiceEvent::DaemonEvent(frame(6, thought("before the pane opened"))),
            DaemonServiceEvent::DaemonEvent(frame(8, thought("after it"))),
        ]);

        daemon.poll_events(&mut tasks, &mut 0);

        let node = tasks.graph.node(&agent.to_string()).unwrap();
        assert!(!node.history_partial());
        let steps: Vec<_> = node
            .timeline
            .iter()
            .filter_map(|entry| match entry {
                koteli_graph::TimelineEntry::Thinking(step) => Some(step.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(steps, ["before the pane opened", "after it"]);
    }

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
