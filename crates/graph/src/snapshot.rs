//! The graph as the daemon serves it ([`koteli_protocol::GraphSnapshotResult`]):
//! cards and sessions for every view, one node's timeline for its pane; and
//! a client's graph started from them.

use koteli_protocol::{
    GraphCard, GraphMetrics, GraphNodeDetail, GraphNodeState as WireNodeState, GraphSession,
    GraphSnapshotResult, GraphTimelineEntry,
};

use crate::{
    AgentGraph, AgentMetrics, GraphNode, GraphNodeState, MAX_NODE_THINKING_STEPS,
    MAX_NODE_TOOL_CALLS, SessionRoot, SessionTurns, TimelineEntry, ToolCallEntry, session_root_id,
};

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

    /// One node with its timeline, as of the event before `next_cursor`, or
    /// none for an id the graph lacks.
    pub fn node_detail(&self, id: &str, next_cursor: u64) -> Option<GraphNodeDetail> {
        let node = self.node(id)?;
        Some(GraphNodeDetail {
            next_cursor,
            card: self.card(node),
            timeline: node.timeline.iter().map(wire_entry).collect(),
        })
    }

    /// The graph a daemon snapshot describes; a client goes on with the
    /// events from its `next_cursor`. Cards carry no timeline, so each node's
    /// history stays partial until [`Self::load_detail`] fills it in.
    pub fn from_snapshot(snapshot: &GraphSnapshotResult) -> Self {
        let mut graph = Self::new();
        for card in &snapshot.nodes {
            if let Some(session) = &card.session {
                graph.task_sessions.insert(
                    card.task_id.trim_start_matches("task-").to_string(),
                    session.clone(),
                );
            }
            graph.nodes.push(GraphNode {
                id: card.id.clone(),
                label: card.label.clone(),
                parent_id: card.parent_id.clone(),
                task_id: card.task_id.clone(),
                state: local_state(card.state),
                lifecycle: card.lifecycle,
                thinking_steps: Vec::new(),
                tool_calls: Vec::new(),
                output: None,
                timeline: Vec::new(),
                steerable: card.steerable,
                control: card.control,
                metrics: local_metrics(&card.metrics),
                timeline_bytes: 0,
                seed_title: Some(card.title.clone()),
                seed_line: card.latest_line.clone(),
                seed_approval: card.pending_approval.clone(),
                seed_steps: card.steps,
                seed_tools: card.tool_calls,
                partial_history: true,
                fresh_from: snapshot.next_cursor,
            });
        }
        for session in &snapshot.sessions {
            if session.tasks > 0 {
                graph.task_roots.push(SessionRoot {
                    id: session_root_id(&session.session),
                    session: session.session.clone(),
                    title: session.title.clone(),
                    tasks: session.tasks,
                    open_tasks: session.open_tasks,
                    ..SessionRoot::default()
                });
            }
            if session.running_turn.is_some() || session.last_turn.is_some() {
                graph.turns.push((
                    session.session.clone(),
                    SessionTurns {
                        running: session.running_turn.clone(),
                        last: session.last_turn,
                    },
                ));
            }
        }
        graph.merge_sessions();
        graph
    }

    /// Replaces a node with the daemon's detail of it: its whole timeline
    /// and its card. Events before the detail's cursor are then already in
    /// it, so [`Self::apply_at`] skips them for this node. Returns whether
    /// the graph has the node.
    ///
    /// The caller asks for the detail with `min_cursor` at the first event it
    /// has not applied, so the detail holds everything the node had here.
    pub fn load_detail(&mut self, detail: &GraphNodeDetail) -> bool {
        let Some(node) = self.nodes.iter_mut().find(|node| node.id == detail.card.id) else {
            return false;
        };
        let card = &detail.card;
        node.state = local_state(card.state);
        node.lifecycle = card.lifecycle;
        node.control = card.control;
        node.steerable = card.steerable;
        node.metrics = local_metrics(&card.metrics);
        node.seed_title = Some(card.title.clone());
        node.seed_line = card.latest_line.clone();
        // The timeline now holds every approval.
        node.seed_approval = None;
        node.timeline.clear();
        node.timeline_bytes = 0;
        node.thinking_steps.clear();
        node.tool_calls.clear();
        node.output = None;
        for entry in &detail.timeline {
            let entry = local_entry(entry);
            match &entry {
                TimelineEntry::Thinking(step) => node.thinking_steps.push(step.clone()),
                TimelineEntry::Tool(call) => node.tool_calls.push(call.clone()),
                TimelineEntry::Output(summary) => node.output = Some(summary.clone()),
                _ => {}
            }
            node.push_timeline(entry);
        }
        // WHY: a step that repeats the turn's content is left out of the
        // timeline, so the newest step and the counts come from the card.
        if node.output.is_none()
            && let Some(line) = &card.latest_line
            && node.thinking_steps.last() != Some(line)
        {
            node.thinking_steps.push(line.clone());
        }
        let steps = node.thinking_steps.len();
        node.thinking_steps
            .drain(..steps.saturating_sub(MAX_NODE_THINKING_STEPS));
        let calls = node.tool_calls.len();
        node.tool_calls
            .drain(..calls.saturating_sub(MAX_NODE_TOOL_CALLS));
        node.seed_steps = card.steps.saturating_sub(node.thinking_steps.len());
        node.seed_tools = card.tool_calls.saturating_sub(node.tool_calls.len());
        node.partial_history = false;
        node.fresh_from = detail.next_cursor;
        true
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
            lifecycle: node.lifecycle,
            control: node.control,
            steerable: node.steerable,
            latest_line: node.latest_line().map(str::to_string),
            pending_approval: node.pending_approval().map(str::to_string),
            steps: node.step_count(),
            tool_calls: node.tool_count(),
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

fn local_state(state: WireNodeState) -> GraphNodeState {
    match state {
        WireNodeState::Thinking => GraphNodeState::Thinking,
        WireNodeState::ToolCalling => GraphNodeState::ToolCalling,
        WireNodeState::Completed => GraphNodeState::Completed,
        WireNodeState::Failed => GraphNodeState::Failed,
    }
}

fn local_metrics(metrics: &GraphMetrics) -> AgentMetrics {
    AgentMetrics {
        model_calls: metrics.model_calls,
        tokens: metrics.tokens,
        estimated: metrics.estimated,
        model: metrics.model.clone(),
        run_ms: metrics.run_ms,
    }
}

fn local_entry(entry: &GraphTimelineEntry) -> TimelineEntry {
    match entry {
        GraphTimelineEntry::Thinking { text } => TimelineEntry::Thinking(text.clone()),
        GraphTimelineEntry::Tool { tool, args, result } => TimelineEntry::Tool(ToolCallEntry {
            tool: tool.clone(),
            args: args.clone(),
            result: result.clone(),
        }),
        GraphTimelineEntry::Output { text } => TimelineEntry::Output(text.clone()),
        GraphTimelineEntry::Message { role, text } => TimelineEntry::Message {
            role: *role,
            text: text.clone(),
        },
        GraphTimelineEntry::Control { mode } => TimelineEntry::Control(*mode),
        GraphTimelineEntry::Approval {
            call_id,
            tool,
            args,
            state,
        } => TimelineEntry::Approval {
            call_id: call_id.clone(),
            tool: tool.clone(),
            args: args.clone(),
            state: *state,
        },
        GraphTimelineEntry::Settled { failed } => TimelineEntry::Settled { failed: *failed },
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
    fn a_parent_waiting_on_its_sub_agents_says_so_through_a_snapshot() {
        use koteli_shared::lifecycle::LifecycleState;

        let mut graph = AgentGraph::new();
        let (task, agent) = (TaskId::new(), AgentId::new());
        graph.add_node(agent, None, "coordinate", &format!("task-{task}"));
        let moved = |from, to| Event::AgentLifecycleChanged {
            id: agent,
            task_id: task,
            from,
            to,
        };
        graph.apply(&moved(LifecycleState::Running, LifecycleState::Waiting));

        let card = &graph.snapshot(3, true).nodes[0];
        assert_eq!(card.lifecycle, Some(LifecycleState::Waiting));
        let restored = AgentGraph::from_snapshot(&graph.snapshot(3, true));
        assert_eq!(
            restored.nodes[0].state_text(),
            "waiting for sub-agents",
            "a client that loads the snapshot shows the wait"
        );

        graph.apply(&moved(LifecycleState::Waiting, LifecycleState::Running));
        assert_eq!(graph.nodes[0].state_text(), "thinking");
        graph.apply(&moved(LifecycleState::Running, LifecycleState::Waiting));
        graph.apply(&Event::TaskCompleted(task, Ok(())));
        assert_eq!(
            graph.nodes[0].state_text(),
            "done",
            "a settled node waits for nothing"
        );
    }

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
            ..Default::default()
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

        let detail = graph.node_detail(&agent.to_string(), 5).unwrap();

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
        assert!(graph.node_detail("missing", 5).is_none());
    }

    /// A daemon graph with a session, a coordinator, and its worker, which
    /// has thought and waits on an approval.
    fn daemon_graph() -> (AgentGraph, AgentId, AgentId, TaskId, Uuid) {
        let mut graph = AgentGraph::new();
        let (coordinator, worker) = (AgentId::new(), AgentId::new());
        let (task, child, session) = (TaskId::new(), TaskId::new(), Uuid::now_v7());
        graph.add_node(coordinator, None, "implement", &format!("task-{task}"));
        graph.add_node(
            worker,
            Some(coordinator),
            "implement",
            &format!("task-{child}"),
        );
        graph.add_message(worker, AgentMessageRole::Task, "task: edit src/lib.rs");
        graph.add_thinking_step(worker, "reading");
        graph.set_approval(worker, "c1", "bash", "ls", ApprovalState::Pending);
        let summary = |id: TaskId, parent: Option<TaskId>| TaskSummary {
            id: format!("task-{id}"),
            description: format!("work {id}"),
            kind: "implement".into(),
            state: "Running".into(),
            created_at: "2026-10-27T00:00:00Z".into(),
            session: Some(session.to_string()),
            parent_id: parent.map(|parent| format!("task-{parent}")),
            ..Default::default()
        };
        graph.set_tasks(&[summary(task, None), summary(child, Some(task))]);
        graph.apply(&Event::ChatTurnStarted {
            session: session.to_string(),
            turn_id: "t1".into(),
        });
        (graph, coordinator, worker, child, session)
    }

    #[test]
    fn a_graph_from_a_snapshot_shows_the_same_cards_sessions_and_tree() {
        let (daemon, coordinator, worker, _, session) = daemon_graph();
        let snapshot = daemon.snapshot(12, true);

        let client = AgentGraph::from_snapshot(&snapshot);

        assert_eq!(client.snapshot(12, true), snapshot);
        let scope = crate::GraphScope::Session(session);
        assert_eq!(client.visible_ids(scope), daemon.visible_ids(scope));
        let ids = [coordinator.to_string(), worker.to_string()];
        let shown: std::collections::HashSet<&str> = ids.iter().map(String::as_str).collect();
        assert_eq!(
            client.card_parent(&worker.to_string(), &shown),
            Some(coordinator.to_string())
        );
        let node = client.node(&worker.to_string()).unwrap();
        assert!(node.history_partial());
        assert!(node.timeline.is_empty());
        assert_eq!(node.title(), "edit src/lib.rs");
        assert_eq!(node.latest_line(), Some("reading"));
        assert_eq!(node.pending_approval(), Some("c1"));
        assert!(client.sessions[0].turn_running);

        let mut client = client;
        client.set_approval(worker, "c1", "bash", "ls", ApprovalState::Approved);
        let node = client.node(&worker.to_string()).unwrap();
        assert_eq!(node.pending_approval(), None, "the approval was answered");
    }

    #[test]
    fn a_loaded_detail_keeps_a_step_the_timeline_left_out() {
        let (mut daemon, _, worker, _, _) = daemon_graph();
        // A turn without reasoning repeats its content as the step, which
        // the timeline does not show twice.
        daemon.add_message(worker, AgentMessageRole::Assistant, "writing it now");
        daemon.add_thinking_step(worker, "writing it now");
        let mut client = AgentGraph::from_snapshot(&daemon.snapshot(10, true));

        client.load_detail(&daemon.node_detail(&worker.to_string(), 10).unwrap());

        let (ours, theirs) = (
            client.node(&worker.to_string()).unwrap(),
            daemon.node(&worker.to_string()).unwrap(),
        );
        assert_eq!(ours.step_count(), theirs.step_count());
        assert_eq!(ours.step_count(), 2);
        assert_eq!(ours.latest_line(), Some("writing it now"));
        assert_eq!(ours.timeline, theirs.timeline);
    }

    #[test]
    fn a_loaded_detail_fills_in_the_history_and_skips_the_events_it_holds() {
        let (mut daemon, _, worker, child, _) = daemon_graph();
        let mut client = AgentGraph::from_snapshot(&daemon.snapshot(10, true));
        // The daemon goes on to cursor 12 before the client asks.
        let thought = Event::AgentNodeThinking {
            id: worker,
            task_id: child,
            step: "editing".into(),
        };
        daemon.apply(&thought);
        client.apply_at(&thought, 10);
        daemon.apply(&Event::TaskCompleted(child, Ok(())));
        let detail = daemon.node_detail(&worker.to_string(), 12).unwrap();

        assert!(client.load_detail(&detail));
        // Events 10 and 11 reach the client again after the detail.
        client.apply_at(&thought, 10);
        client.apply_at(&Event::TaskCompleted(child, Ok(())), 11);
        client.apply_at(
            &Event::AgentNodeOutput {
                id: worker,
                task_id: child,
                summary: "done".into(),
            },
            12,
        );

        let node = client.node(&worker.to_string()).unwrap();
        assert!(!node.history_partial());
        let mut expected = daemon.node(&worker.to_string()).unwrap().timeline.clone();
        expected.push(TimelineEntry::Output("done".into()));
        assert_eq!(node.timeline, expected);
        assert_eq!(node.state, GraphNodeState::Completed);
        assert_eq!(node.thinking_steps, ["reading", "editing"]);
        assert_eq!(node.latest_line(), Some("done"));
        assert!(!client.load_detail(&GraphNodeDetail {
            card: GraphCard {
                id: "agent-gone".into(),
                ..detail.card.clone()
            },
            ..detail
        }));
    }
}
