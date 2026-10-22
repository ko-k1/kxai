//! Agent nodes accumulated from the daemon's event stream, for the graph
//! canvas and the agent pane. Bounds and rules match the web dashboard's
//! model (`apps/kotelid/web/graph.js`).

pub mod canvas;

use std::collections::{HashMap, HashSet};

use koteli_shared::event::{AgentControlMode, AgentMessageRole, ApprovalState};
use koteli_shared::id::{AgentId, TaskId};

pub use canvas::{CanvasState, PaneState};

const MAX_GRAPH_NODES: usize = 256;
const MAX_NODE_THINKING_STEPS: usize = 100;
const MAX_NODE_TOOL_CALLS: usize = 100;
const MAX_NODE_TIMELINE: usize = 300;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GraphNodeState {
    Thinking,
    ToolCalling,
    Completed,
    Failed,
}

impl GraphNodeState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Thinking => "thinking",
            Self::ToolCalling => "calling tools",
            Self::Completed => "done",
            Self::Failed => "failed",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolCallEntry {
    pub tool: String,
    pub args: String,
    pub result: String,
}

/// One thing an agent did, in order, for the agent pane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TimelineEntry {
    Thinking(String),
    Tool(ToolCallEntry),
    Output(String),
    Message {
        role: AgentMessageRole,
        text: String,
    },
    Control(AgentControlMode),
    Approval {
        call_id: String,
        tool: String,
        args: String,
        state: ApprovalState,
    },
    /// The agent's task ended.
    Settled {
        failed: bool,
    },
}

/// What a human can do with an agent now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SteerActions {
    pub ask: bool,
    pub interrupt: bool,
    pub take_control: bool,
    pub release: bool,
}

#[derive(Clone, Debug)]
pub struct GraphNode {
    pub id: String,
    pub label: String,
    pub parent_id: Option<String>,
    pub task_id: String,
    pub state: GraphNodeState,
    pub thinking_steps: Vec<String>,
    pub tool_calls: Vec<ToolCallEntry>,
    pub output: Option<String>,
    pub timeline: Vec<TimelineEntry>,
    /// Workers publish their task prompt; only they read steering.
    pub steerable: bool,
    pub control: AgentControlMode,
}

impl GraphNode {
    pub fn is_settled(&self) -> bool {
        matches!(
            self.state,
            GraphNodeState::Completed | GraphNodeState::Failed
        )
    }

    /// Whether the agent is stopped until a human answers it.
    pub fn waits_for_human(&self) -> bool {
        !self.is_settled() && self.control.is_waiting()
    }

    /// The oldest tool call waiting for a decision.
    pub fn pending_approval(&self) -> Option<&str> {
        self.timeline.iter().find_map(|entry| match entry {
            TimelineEntry::Approval {
                call_id,
                state: ApprovalState::Pending,
                ..
            } => Some(call_id.as_str()),
            _ => None,
        })
    }

    pub fn steer_actions(&self) -> SteerActions {
        if !self.steerable || self.is_settled() {
            return SteerActions::default();
        }
        match self.control {
            AgentControlMode::Running => SteerActions {
                ask: true,
                interrupt: true,
                take_control: true,
                release: false,
            },
            AgentControlMode::Interrupting | AgentControlMode::Paused => SteerActions {
                ask: true,
                interrupt: false,
                take_control: true,
                release: true,
            },
            AgentControlMode::Controlled | AgentControlMode::Awaiting => SteerActions {
                ask: true,
                interrupt: false,
                take_control: false,
                release: true,
            },
        }
    }

    /// The newest step or the output, for the card body.
    pub fn latest_line(&self) -> Option<&str> {
        self.output
            .as_deref()
            .or_else(|| self.thinking_steps.last().map(String::as_str))
    }

    fn push_timeline(&mut self, entry: TimelineEntry) {
        if self.timeline.len() == MAX_NODE_TIMELINE {
            self.timeline.remove(0);
        }
        self.timeline.push(entry);
    }
}

#[derive(Clone, Debug, Default)]
pub struct GraphData {
    pub nodes: Vec<GraphNode>,
    /// The selected node's id.
    pub selected: Option<String>,
    /// Canvas state per view: `"all"` or a task id.
    pub canvases: HashMap<String, CanvasState>,
    /// The agent pane, when open.
    pub pane: Option<PaneState>,
    /// Where the last frame drew the canvas and the pane, for mouse input.
    pub areas: GraphAreas,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GraphAreas {
    /// Inside the canvas border.
    pub canvas: ratatui::layout::Rect,
    pub pane: Option<ratatui::layout::Rect>,
}

/// Event task ids are displayed with a `task-` prefix; both forms compare.
fn same_task(a: &str, b: &str) -> bool {
    a.trim_start_matches("task-") == b.trim_start_matches("task-")
}

impl GraphData {
    pub fn new() -> Self {
        Self::default()
    }

    fn node_mut(&mut self, id: AgentId) -> Option<&mut GraphNode> {
        let id = id.to_string();
        self.nodes.iter_mut().find(|node| node.id == id)
    }

    pub fn node(&self, id: &str) -> Option<&GraphNode> {
        self.nodes.iter().find(|node| node.id == id)
    }

    pub fn add_node(
        &mut self,
        id: AgentId,
        parent_id: Option<AgentId>,
        label: &str,
        task_id: &str,
    ) {
        let id_str = id.to_string();
        if self.nodes.iter().any(|n| n.id == id_str) {
            return;
        }
        if self.nodes.len() == MAX_GRAPH_NODES {
            let removed = self.nodes.remove(0);
            if self.selected.as_deref() == Some(removed.id.as_str()) {
                self.selected = None;
            }
        }
        self.nodes.push(GraphNode {
            id: id_str,
            label: label.to_string(),
            parent_id: parent_id.map(|p| p.to_string()),
            task_id: task_id.to_string(),
            state: GraphNodeState::Thinking,
            thinking_steps: Vec::new(),
            tool_calls: Vec::new(),
            output: None,
            timeline: Vec::new(),
            steerable: false,
            control: AgentControlMode::Running,
        });
    }

    pub fn add_thinking_step(&mut self, id: AgentId, step: &str) {
        if let Some(node) = self.node_mut(id) {
            node.state = GraphNodeState::Thinking;
            if node.thinking_steps.len() == MAX_NODE_THINKING_STEPS {
                node.thinking_steps.remove(0);
            }
            node.thinking_steps.push(step.to_string());
            // A turn without reasoning repeats its content as the step.
            let repeat = matches!(
                node.timeline.last(),
                Some(TimelineEntry::Message { role: AgentMessageRole::Assistant, text }) if text == step
            );
            if !repeat {
                node.push_timeline(TimelineEntry::Thinking(step.to_string()));
            }
        }
    }

    pub fn add_tool_call(&mut self, id: AgentId, tool: &str, args: &str, result: &str) {
        if let Some(node) = self.node_mut(id) {
            node.state = GraphNodeState::ToolCalling;
            if node.tool_calls.len() == MAX_NODE_TOOL_CALLS {
                node.tool_calls.remove(0);
            }
            let entry = ToolCallEntry {
                tool: tool.to_string(),
                args: args.to_string(),
                result: result.to_string(),
            };
            node.tool_calls.push(entry.clone());
            node.push_timeline(TimelineEntry::Tool(entry));
        }
    }

    pub fn set_output(&mut self, id: AgentId, summary: &str) {
        if let Some(node) = self.node_mut(id) {
            node.state = GraphNodeState::Completed;
            node.output = Some(summary.to_string());
            node.push_timeline(TimelineEntry::Output(summary.to_string()));
        }
    }

    pub fn add_message(&mut self, id: AgentId, role: AgentMessageRole, text: &str) {
        if let Some(node) = self.node_mut(id) {
            if role == AgentMessageRole::Task {
                node.steerable = true;
            }
            node.push_timeline(TimelineEntry::Message {
                role,
                text: text.to_string(),
            });
        }
    }

    pub fn set_control(&mut self, id: AgentId, mode: AgentControlMode) {
        if let Some(node) = self.node_mut(id) {
            node.control = mode;
            node.push_timeline(TimelineEntry::Control(mode));
        }
    }

    pub fn set_approval(
        &mut self,
        id: AgentId,
        call_id: &str,
        tool: &str,
        args: &str,
        state: ApprovalState,
    ) {
        let Some(node) = self.node_mut(id) else {
            return;
        };
        let existing = node.timeline.iter_mut().find_map(|entry| match entry {
            TimelineEntry::Approval {
                call_id: known,
                state,
                ..
            } if known == call_id => Some(state),
            _ => None,
        });
        match existing {
            Some(known) => *known = state,
            None => node.push_timeline(TimelineEntry::Approval {
                call_id: call_id.to_string(),
                tool: tool.to_string(),
                args: args.to_string(),
                state,
            }),
        }
    }

    /// A task's end settles its nodes: a coordinator never gets an output
    /// event, and a worker's output does not say whether its task failed.
    pub fn settle_task(&mut self, task_id: TaskId, failed: bool) {
        let task_id = task_id.to_string();
        for node in &mut self.nodes {
            if !same_task(&node.task_id, &task_id) || node.state == GraphNodeState::Failed {
                continue;
            }
            node.state = if failed {
                GraphNodeState::Failed
            } else {
                GraphNodeState::Completed
            };
            node.push_timeline(TimelineEntry::Settled { failed });
        }
    }

    /// The ids shown for a view: a task's nodes and their descendants, which
    /// a coordinator's children are (each runs as a task of its own), or all.
    pub fn visible_ids(&self, task_id: Option<&str>) -> Vec<String> {
        let Some(task_id) = task_id else {
            return self.nodes.iter().map(|node| node.id.clone()).collect();
        };
        let mut shown: HashSet<&str> = self
            .nodes
            .iter()
            .filter(|node| same_task(&node.task_id, task_id))
            .map(|node| node.id.as_str())
            .collect();
        loop {
            let before = shown.len();
            for node in &self.nodes {
                if node
                    .parent_id
                    .as_deref()
                    .is_some_and(|parent| shown.contains(parent))
                {
                    shown.insert(node.id.as_str());
                }
            }
            if shown.len() == before {
                break;
            }
        }
        self.nodes
            .iter()
            .filter(|node| shown.contains(node.id.as_str()))
            .map(|node| node.id.clone())
            .collect()
    }

    pub fn has_nodes(&self, task_id: Option<&str>) -> bool {
        !self.visible_ids(task_id).is_empty()
    }

    fn step_selection(&mut self, task_id: Option<&str>, forward: bool) {
        let ids = self.visible_ids(task_id);
        if ids.is_empty() {
            return;
        }
        let position = self
            .selected
            .as_ref()
            .and_then(|selected| ids.iter().position(|id| id == selected));
        let next = match (position, forward) {
            (None, _) => 0,
            (Some(at), true) => (at + 1).min(ids.len() - 1),
            (Some(at), false) => at.saturating_sub(1),
        };
        self.selected = Some(ids[next].clone());
    }

    pub fn select_next(&mut self, task_id: Option<&str>) {
        self.step_selection(task_id, true);
    }

    pub fn select_prev(&mut self, task_id: Option<&str>) {
        self.step_selection(task_id, false);
    }

    pub fn selected_node(&self, task_id: Option<&str>) -> Option<&GraphNode> {
        let ids = self.visible_ids(task_id);
        let selected = self
            .selected
            .as_ref()
            .filter(|selected| ids.contains(selected))
            .or_else(|| ids.first())?;
        self.node(selected)
    }

    /// The canvas state for a view.
    pub fn canvas_mut(&mut self, task_id: Option<&str>) -> &mut CanvasState {
        self.canvases.entry(canvas_key(task_id)).or_default()
    }

    pub fn canvas(&self, task_id: Option<&str>) -> Option<&CanvasState> {
        self.canvases.get(&canvas_key(task_id))
    }

    /// Opens the agent pane on a node, keeping a draft for the same node.
    pub fn open_pane(&mut self, id: &str) {
        self.selected = Some(id.to_string());
        if self.pane.as_ref().is_none_or(|pane| pane.node_id != id) {
            self.pane = Some(PaneState::new(id));
        }
    }
}

fn canvas_key(task_id: Option<&str>) -> String {
    task_id.map_or_else(
        || "all".to_string(),
        |task| task.trim_start_matches("task-").to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worker(graph: &mut GraphData, task: &str) -> AgentId {
        let id = AgentId::new();
        graph.add_node(id, None, "implement", task);
        graph.add_message(id, AgentMessageRole::Task, "edit src/lib.rs");
        id
    }

    #[test]
    fn selection_respects_task_filter() {
        let mut graph = GraphData::new();
        let first = AgentId::new();
        let second = AgentId::new();

        graph.add_node(first, None, "first", "task-a");
        graph.add_node(second, None, "second", "task-b");
        graph.select_next(Some("task-b"));

        let selected = graph.selected_node(Some("task-b")).unwrap();
        assert_eq!(selected.id, second.to_string());
        graph.select_prev(None);
        assert_eq!(graph.selected_node(None).unwrap().id, first.to_string());
    }

    #[test]
    fn a_task_view_includes_the_children_its_nodes_spawned() {
        let mut graph = GraphData::new();
        let coordinator = AgentId::new();
        let child = AgentId::new();
        graph.add_node(coordinator, None, "implement", "task-a");
        graph.add_node(child, Some(coordinator), "implement", "task-b");
        graph.add_node(AgentId::new(), None, "other", "task-c");

        assert_eq!(
            graph.visible_ids(Some("task-a")),
            vec![coordinator.to_string(), child.to_string()]
        );
        assert_eq!(graph.visible_ids(Some("b")), vec![child.to_string()]);
        assert_eq!(graph.visible_ids(None).len(), 3);
    }

    #[test]
    fn graph_and_per_node_histories_are_bounded() {
        let mut graph = GraphData::new();
        for index in 0..MAX_GRAPH_NODES + 5 {
            graph.add_node(AgentId::new(), None, &format!("node-{index}"), "task");
        }
        assert_eq!(graph.nodes.len(), MAX_GRAPH_NODES);
        assert_eq!(graph.nodes.first().unwrap().label, "node-5");

        let node_id: AgentId = graph.nodes[0].id.parse().unwrap();
        for index in 0..MAX_NODE_THINKING_STEPS + 5 {
            graph.add_thinking_step(node_id, &format!("step-{index}"));
            graph.add_tool_call(node_id, "tool", &index.to_string(), "result");
        }
        assert_eq!(graph.nodes[0].thinking_steps.len(), MAX_NODE_THINKING_STEPS);
        assert_eq!(graph.nodes[0].thinking_steps[0], "step-5");
        assert_eq!(graph.nodes[0].tool_calls.len(), MAX_NODE_TOOL_CALLS);
        assert_eq!(graph.nodes[0].tool_calls[0].args, "5");
        for index in 0..MAX_NODE_TIMELINE {
            graph.set_output(node_id, &format!("output-{index}"));
        }
        assert_eq!(graph.nodes[0].timeline.len(), MAX_NODE_TIMELINE);
        assert_eq!(
            graph.nodes[0].timeline[0],
            TimelineEntry::Output("output-0".into())
        );
    }

    #[test]
    fn a_task_end_settles_its_nodes_and_a_failure_sticks() {
        let mut graph = GraphData::new();
        let task = TaskId::new();
        let id = AgentId::new();
        graph.add_node(id, None, "implement", &task.to_string());
        graph.set_output(id, "wrote it");

        graph.settle_task(task, true);
        assert_eq!(graph.nodes[0].state, GraphNodeState::Failed);
        graph.settle_task(task, false);
        assert_eq!(graph.nodes[0].state, GraphNodeState::Failed);
        assert_eq!(
            graph.nodes[0].timeline.last(),
            Some(&TimelineEntry::Settled { failed: true })
        );
    }

    #[test]
    fn steering_actions_follow_the_mode_and_need_a_worker() {
        let mut graph = GraphData::new();
        let id = worker(&mut graph, "task-a");
        let coordinator = AgentId::new();
        graph.add_node(coordinator, None, "implement", "task-a");

        let node = graph.node(&id.to_string()).unwrap();
        assert!(node.steer_actions().interrupt && node.steer_actions().ask);
        assert_eq!(
            graph
                .node(&coordinator.to_string())
                .unwrap()
                .steer_actions(),
            SteerActions::default()
        );

        graph.set_control(id, AgentControlMode::Awaiting);
        let node = graph.node(&id.to_string()).unwrap();
        assert!(node.waits_for_human());
        assert!(node.steer_actions().release && !node.steer_actions().interrupt);
    }

    #[test]
    fn an_approval_is_updated_in_place() {
        let mut graph = GraphData::new();
        let id = worker(&mut graph, "task-a");
        graph.set_approval(id, "c1", "write_file", "{}", ApprovalState::Pending);
        assert_eq!(
            graph.node(&id.to_string()).unwrap().pending_approval(),
            Some("c1")
        );
        graph.set_approval(id, "c1", "write_file", "{}", ApprovalState::Denied);
        let node = graph.node(&id.to_string()).unwrap();
        assert_eq!(node.pending_approval(), None);
        let approvals = node
            .timeline
            .iter()
            .filter(|entry| matches!(entry, TimelineEntry::Approval { .. }))
            .count();
        assert_eq!(approvals, 1);
    }

    #[test]
    fn a_step_that_repeats_the_answer_is_not_shown_twice() {
        let mut graph = GraphData::new();
        let id = worker(&mut graph, "task-a");
        graph.add_message(id, AgentMessageRole::Assistant, "done it");
        graph.add_thinking_step(id, "done it");
        let node = graph.node(&id.to_string()).unwrap();
        assert_eq!(node.timeline.len(), 2);
        assert_eq!(node.thinking_steps, vec!["done it"]);
    }
}
