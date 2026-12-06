//! The TUI's agent graph: the shared model (`koteli-graph`) plus what only
//! the terminal has — the selection, each view's canvas in cells, the agent
//! pane, and where the last frame drew them.

pub mod canvas;

use std::collections::HashMap;
use std::ops::{Deref, DerefMut};

use koteli_protocol::GraphSnapshotResult;
use koteli_shared::event::Event;

pub use canvas::{CanvasState, PaneState};
pub use koteli_graph::{
    AgentGraph, GraphNode, GraphNodeState, GraphScope, RootState, SessionRoot, TimelineEntry,
    session_root_id,
};

#[derive(Clone, Debug, Default)]
pub struct GraphData {
    /// The agents and sessions, shared with the GUI.
    store: AgentGraph,
    /// The selected node's id.
    pub selected: Option<String>,
    /// Canvas state per view: `"all"`, a task id, or `"session.<id>"`.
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

/// The model's reads and updates go to the shared store.
impl Deref for GraphData {
    type Target = AgentGraph;

    fn deref(&self) -> &AgentGraph {
        &self.store
    }
}

impl DerefMut for GraphData {
    fn deref_mut(&mut self) -> &mut AgentGraph {
        &mut self.store
    }
}

impl GraphData {
    pub fn new() -> Self {
        Self::default()
    }

    /// Events add nodes through [`Self::apply`]; tests add them directly.
    #[cfg(test)]
    pub fn add_node(
        &mut self,
        id: koteli_shared::id::AgentId,
        parent_id: Option<koteli_shared::id::AgentId>,
        label: &str,
        task_id: &str,
    ) {
        let evicted = self.store.add_node(id, parent_id, label, task_id);
        self.forget(evicted);
    }

    /// Applies one daemon event to the graph.
    #[cfg(test)]
    pub fn apply(&mut self, event: &Event) {
        let evicted = self.store.apply(event);
        self.forget(evicted);
    }

    /// Applies the daemon event at `cursor` to the graph.
    pub fn apply_at(&mut self, event: &Event, cursor: u64) {
        let evicted = self.store.apply_at(event, cursor);
        self.forget(evicted);
    }

    /// The graph a daemon snapshot describes, with nothing selected.
    pub fn from_snapshot(snapshot: &GraphSnapshotResult) -> Self {
        Self {
            store: AgentGraph::from_snapshot(snapshot),
            ..Self::default()
        }
    }

    /// A node dropped to stay within bounds is no longer selected.
    fn forget(&mut self, evicted: Option<String>) {
        if evicted.is_some() && self.selected == evicted {
            self.selected = None;
        }
    }

    fn step_selection(&mut self, scope: GraphScope, forward: bool) {
        let ids = self.visible_ids(scope);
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

    pub fn select_next(&mut self, scope: GraphScope) {
        self.step_selection(scope, true);
    }

    pub fn select_prev(&mut self, scope: GraphScope) {
        self.step_selection(scope, false);
    }

    /// The selected card's id, or the first card's when the selection is
    /// not shown.
    pub fn selected_id(&self, scope: GraphScope) -> Option<String> {
        let ids = self.visible_ids(scope);
        self.selected
            .as_ref()
            .filter(|selected| ids.contains(selected))
            .or_else(|| ids.first())
            .cloned()
    }

    /// The canvas state for a view.
    pub fn canvas_mut(&mut self, scope: GraphScope) -> &mut CanvasState {
        self.canvases.entry(canvas_key(scope)).or_default()
    }

    pub fn canvas(&self, scope: GraphScope) -> Option<&CanvasState> {
        self.canvases.get(&canvas_key(scope))
    }

    /// Opens the agent pane on a node, keeping a draft for the same node.
    pub fn open_pane(&mut self, id: &str) {
        self.selected = Some(id.to_string());
        if self.pane.as_ref().is_none_or(|pane| pane.node_id != id) {
            self.pane = Some(PaneState::new(id));
        }
    }

    /// The agents of the chat whose conversation is `conversation_id`, in
    /// spawn order: those of its tasks and every agent they spawned. None
    /// for a chat that has not started a conversation.
    pub fn session_agents(&self, conversation_id: Option<&str>) -> Vec<&GraphNode> {
        let Some(session) = conversation_id.and_then(|id| id.parse::<uuid::Uuid>().ok()) else {
            return Vec::new();
        };
        // WHY no filter: the session's root card is not a node, so
        // `node` skips it.
        self.visible_ids(GraphScope::Session(session))
            .iter()
            .filter_map(|id| self.node(id))
            .collect()
    }
}

/// Whether an agent is at work: not finished, and waiting neither for a
/// human nor for its sub-agents.
pub fn is_working(node: &GraphNode) -> bool {
    !node.is_settled() && !node.waits_for_human() && !node.waits_for_sub_agents()
}

fn canvas_key(scope: GraphScope) -> String {
    match scope {
        GraphScope::All => "all".to_string(),
        GraphScope::Task(task_id) => task_id.to_string().trim_start_matches("task-").to_string(),
        GraphScope::Session(session) => format!("session.{session}"),
    }
}

#[cfg(test)]
mod tests {
    use koteli_shared::id::{AgentId, TaskId};

    use super::*;

    #[test]
    fn selection_respects_task_filter() {
        let mut graph = GraphData::new();
        let first = AgentId::new();
        let second = AgentId::new();
        let (task_a, task_b) = (TaskId::new(), TaskId::new());

        graph.add_node(first, None, "first", &task_a.to_string());
        graph.add_node(second, None, "second", &task_b.to_string());
        graph.select_next(GraphScope::Task(task_b));

        let selected = graph.selected_id(GraphScope::Task(task_b)).unwrap();
        assert_eq!(selected, second.to_string());
        graph.select_prev(GraphScope::All);
        assert_eq!(
            graph.selected_id(GraphScope::All).unwrap(),
            first.to_string()
        );
    }

    #[test]
    fn a_chat_lists_the_agents_of_its_own_session_only() {
        let mut graph = GraphData::new();
        let session = uuid::Uuid::now_v7();
        let (mine, theirs) = (TaskId::new(), TaskId::new());
        let summary = |id: TaskId, session: Option<String>| koteli_protocol::TaskSummary {
            id: id.to_string(),
            session,
            ..koteli_protocol::TaskSummary::default()
        };
        let tasks = [
            summary(mine, Some(session.to_string())),
            summary(theirs, Some(uuid::Uuid::now_v7().to_string())),
        ];
        graph.set_tasks(&tasks);
        let (coordinator, worker, other) = (AgentId::new(), AgentId::new(), AgentId::new());
        graph.add_node(coordinator, None, "coordinator", &mine.to_string());
        graph.add_node(other, None, "code", &theirs.to_string());
        // A coordinator's worker runs a task of its own, outside the session.
        graph.add_node(
            worker,
            Some(coordinator),
            "code",
            &TaskId::new().to_string(),
        );

        let ids: Vec<&str> = graph
            .session_agents(Some(&session.to_string()))
            .iter()
            .map(|node| node.id.as_str())
            .collect();
        assert_eq!(ids, [coordinator.to_string(), worker.to_string()]);
        assert!(graph.session_agents(None).is_empty());
        assert!(graph.session_agents(Some("not-a-session")).is_empty());
    }

    #[test]
    fn dropping_the_selected_node_clears_the_selection() {
        let mut graph = GraphData::new();
        let first = AgentId::new();
        graph.add_node(first, None, "first", "task-a");
        graph.selected = Some(first.to_string());
        for _ in 0..koteli_graph::MAX_GRAPH_NODES {
            graph.add_node(AgentId::new(), None, "later", "task-a");
        }
        assert_eq!(graph.selected, None);
    }
}
