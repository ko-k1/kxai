//! The graph as the daemon serves it ([`koteli_protocol::GraphSnapshotResult`]):
//! cards and sessions for every view, one node's timeline for its pane.

use koteli_protocol::{
    GraphCard, GraphMetrics, GraphNodeDetail, GraphNodeState as WireNodeState, GraphSession,
    GraphSnapshotResult, GraphTimelineEntry,
};

use crate::{AgentGraph, AgentMetrics, GraphNode, GraphNodeState, TimelineEntry};

impl AgentGraph {
    /// Every card and session, as of the event before `next_cursor`.
    pub fn snapshot(&self, next_cursor: u64, complete: bool) -> GraphSnapshotResult {
        GraphSnapshotResult {
            next_cursor,
            complete,
            sessions: self.wire_sessions(),
            nodes: self.nodes.iter().map(|node| self.card(node)).collect(),
        }
    }

    /// One node with its timeline, or none for an id the graph lacks.
    pub fn node_detail(&self, id: &str) -> Option<GraphNodeDetail> {
        let node = self.node(id)?;
        Some(GraphNodeDetail {
            card: self.card(node),
            timeline: node.timeline.iter().map(wire_entry).collect(),
        })
    }

    fn wire_sessions(&self) -> Vec<GraphSession> {
        self.sessions
            .iter()
            .map(|root| {
                let turns = self
                    .turns
                    .iter()
                    .find(|(session, _)| *session == root.session)
                    .map(|(_, turns)| turns);
                GraphSession {
                    session: root.session.clone(),
                    title: root.title.clone(),
                    tasks: root.tasks,
                    open_tasks: root.open_tasks,
                    running_turn: turns.and_then(|turns| turns.running.clone()),
                    last_turn: root.last_turn,
                }
            })
            .collect()
    }

    fn card(&self, node: &GraphNode) -> GraphCard {
        GraphCard {
            id: node.id.clone(),
            label: node.label.clone(),
            title: node.title(),
            parent_id: node.parent_id.clone(),
            task_id: node.task_id.clone(),
            session: self.session_of(&node.task_id).map(str::to_string),
            state: wire_state(node.state),
            control: node.control,
            steerable: node.steerable,
            latest_line: node.latest_line().map(str::to_string),
            pending_approval: node.pending_approval().map(str::to_string),
            metrics: wire_metrics(&node.metrics),
        }
    }
}

fn wire_state(state: GraphNodeState) -> WireNodeState {
    match state {
        GraphNodeState::Thinking => WireNodeState::Thinking,
        GraphNodeState::ToolCalling => WireNodeState::ToolCalling,
        GraphNodeState::Completed => WireNodeState::Completed,
        GraphNodeState::Failed => WireNodeState::Failed,
    }
}

fn wire_metrics(metrics: &AgentMetrics) -> GraphMetrics {
    GraphMetrics {
        model_calls: metrics.model_calls,
        tokens: metrics.tokens,
        estimated: metrics.estimated,
        model: metrics.model.clone(),
        run_ms: metrics.run_ms,
    }
}

fn wire_entry(entry: &TimelineEntry) -> GraphTimelineEntry {
    match entry {
        TimelineEntry::Thinking(text) => GraphTimelineEntry::Thinking { text: text.clone() },
        TimelineEntry::Tool(call) => GraphTimelineEntry::Tool {
            tool: call.tool.clone(),
            args: call.args.clone(),
            result: call.result.clone(),
        },
        TimelineEntry::Output(text) => GraphTimelineEntry::Output { text: text.clone() },
        TimelineEntry::Message { role, text } => GraphTimelineEntry::Message {
            role: *role,
            text: text.clone(),
        },
        TimelineEntry::Control(mode) => GraphTimelineEntry::Control { mode: *mode },
        TimelineEntry::Approval {
            call_id,
            tool,
            args,
            state,
        } => GraphTimelineEntry::Approval {
            call_id: call_id.clone(),
            tool: tool.clone(),
            args: args.clone(),
            state: *state,
        },
        TimelineEntry::Settled { failed } => GraphTimelineEntry::Settled { failed: *failed },
    }
}

#[cfg(test)]
mod tests {
    use koteli_protocol::TaskSummary;
    use koteli_shared::event::{AgentMessageRole, ApprovalState, ChatTurnOutcome, Event};
    use koteli_shared::id::{AgentId, TaskId};
    use uuid::Uuid;

    use super::*;

    #[test]
    fn a_snapshot_names_each_cards_session_and_each_sessions_turn() {
        let mut graph = AgentGraph::new();
        let (task, session) = (TaskId::new(), Uuid::now_v7());
        let agent = AgentId::new();
        graph.add_node(agent, None, "implement", &format!("task-{task}"));
        graph.add_message(agent, AgentMessageRole::Task, "task: edit src/lib.rs\nmore");
        graph.add_thinking_step(agent, "reading the file");
        graph.set_tasks(&[TaskSummary {
            id: format!("task-{task}"),
            description: "fix the build".into(),
            kind: "implement".into(),
            state: "Running".into(),
            created_at: "2026-10-27T00:00:00Z".into(),
            session: Some(session.to_string()),
            parent_id: None,
        }]);
        graph.apply(&Event::ChatTurnStarted {
            session: session.to_string(),
            turn_id: "turn-2".into(),
        });

        let snapshot = graph.snapshot(7, true);

        assert_eq!(snapshot.next_cursor, 7);
        assert!(snapshot.complete);
        let [root] = snapshot.sessions.as_slice() else {
            panic!("{:?}", snapshot.sessions)
        };
        assert_eq!(root.session, session.to_string());
        assert_eq!(root.title, "fix the build");
        assert_eq!((root.tasks, root.open_tasks), (1, 1));
        assert_eq!(root.running_turn.as_deref(), Some("turn-2"));
        let [card] = snapshot.nodes.as_slice() else {
            panic!("{:?}", snapshot.nodes)
        };
        assert_eq!(card.id, agent.to_string());
        assert_eq!(card.title, "edit src/lib.rs");
        assert_eq!(card.session.as_deref(), Some(session.to_string().as_str()));
        assert_eq!(card.state, WireNodeState::Thinking);
        assert!(card.steerable);
        assert_eq!(card.latest_line.as_deref(), Some("reading the file"));
    }

    #[test]
    fn a_finished_turn_reports_its_outcome_and_no_running_turn() {
        let mut graph = AgentGraph::new();
        for event in [
            Event::ChatTurnStarted {
                session: "s".into(),
                turn_id: "t".into(),
            },
            Event::ChatTurnEnded {
                session: "s".into(),
                turn_id: "t".into(),
                outcome: ChatTurnOutcome::Failed,
            },
        ] {
            graph.apply(&event);
        }
        let snapshot = graph.snapshot(2, true);
        assert_eq!(snapshot.sessions[0].running_turn, None);
        assert_eq!(
            snapshot.sessions[0].last_turn,
            Some(ChatTurnOutcome::Failed)
        );
    }

    #[test]
    fn a_node_detail_carries_its_timeline_in_order() {
        let mut graph = AgentGraph::new();
        let agent = AgentId::new();
        let task = TaskId::new();
        graph.add_node(agent, None, "implement", &task.to_string());
        graph.add_message(agent, AgentMessageRole::Task, "edit");
        graph.add_tool_call(agent, "read_file", "{}", "ok");
        graph.set_approval(agent, "c1", "bash", "ls", ApprovalState::Pending);
        graph.settle_task(task, true);

        let detail = graph.node_detail(&agent.to_string()).unwrap();

        assert_eq!(detail.card.state, WireNodeState::Failed);
        assert_eq!(
            detail.card.pending_approval, None,
            "a settled node waits for nothing"
        );
        assert_eq!(
            detail.timeline,
            vec![
                GraphTimelineEntry::Message {
                    role: AgentMessageRole::Task,
                    text: "edit".into()
                },
                GraphTimelineEntry::Tool {
                    tool: "read_file".into(),
                    args: "{}".into(),
                    result: "ok".into()
                },
                GraphTimelineEntry::Approval {
                    call_id: "c1".into(),
                    tool: "bash".into(),
                    args: "ls".into(),
                    state: ApprovalState::Pending
                },
                GraphTimelineEntry::Settled { failed: true },
            ]
        );
        assert!(graph.node_detail("missing").is_none());
    }
}
