use koteli_shared::id::AgentId;

const MAX_GRAPH_NODES: usize = 256;
const MAX_NODE_THINKING_STEPS: usize = 100;
const MAX_NODE_TOOL_CALLS: usize = 100;

#[derive(Clone, Debug)]
pub enum GraphNodeState {
    Thinking,
    ToolCalling,
    Completed,
}

#[derive(Clone, Debug)]
pub struct ToolCallEntry {
    pub tool: String,
    pub args: String,
    pub result: String,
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
}

#[derive(Clone, Debug)]
pub struct GraphData {
    pub nodes: Vec<GraphNode>,
    pub selected: usize,
    pub expanded_nodes: Vec<String>,
}

impl GraphData {
    pub fn new() -> Self {
        Self {
            nodes: Vec::new(),
            selected: 0,
            expanded_nodes: Vec::new(),
        }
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
            self.expanded_nodes
                .retain(|expanded| expanded != &removed.id);
            self.selected = self.selected.saturating_sub(1);
        }
        self.nodes.push(GraphNode {
            id: id_str.clone(),
            label: label.to_string(),
            parent_id: parent_id.map(|p| p.to_string()),
            task_id: task_id.to_string(),
            state: GraphNodeState::Thinking,
            thinking_steps: Vec::new(),
            tool_calls: Vec::new(),
            output: None,
        });
        self.expanded_nodes.push(id_str);
    }

    pub fn add_thinking_step(&mut self, id: AgentId, step: &str) {
        let id_str = id.to_string();
        if let Some(node) = self.nodes.iter_mut().find(|n| n.id == id_str) {
            node.state = GraphNodeState::Thinking;
            if node.thinking_steps.len() == MAX_NODE_THINKING_STEPS {
                node.thinking_steps.remove(0);
            }
            node.thinking_steps.push(step.to_string());
        }
    }

    pub fn add_tool_call(&mut self, id: AgentId, tool: &str, args: &str, result: &str) {
        let id_str = id.to_string();
        if let Some(node) = self.nodes.iter_mut().find(|n| n.id == id_str) {
            node.state = GraphNodeState::ToolCalling;
            if node.tool_calls.len() == MAX_NODE_TOOL_CALLS {
                node.tool_calls.remove(0);
            }
            node.tool_calls.push(ToolCallEntry {
                tool: tool.to_string(),
                args: args.to_string(),
                result: result.to_string(),
            });
        }
    }

    pub fn set_output(&mut self, id: AgentId, summary: &str) {
        let id_str = id.to_string();
        if let Some(node) = self.nodes.iter_mut().find(|n| n.id == id_str) {
            node.state = GraphNodeState::Completed;
            node.output = Some(summary.to_string());
        }
    }

    fn visible_indices(&self, task_id: Option<&str>) -> Vec<usize> {
        self.nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| task_id.is_none_or(|id| node.task_id == id))
            .map(|(index, _)| index)
            .collect()
    }

    pub fn select_next(&mut self, task_id: Option<&str>) {
        let indices = self.visible_indices(task_id);
        if indices.is_empty() {
            return;
        }
        let pos = indices
            .iter()
            .position(|index| *index == self.selected)
            .unwrap_or(0);
        self.selected = indices[(pos + 1).min(indices.len() - 1)];
    }

    pub fn select_prev(&mut self, task_id: Option<&str>) {
        let indices = self.visible_indices(task_id);
        if indices.is_empty() {
            return;
        }
        let pos = indices
            .iter()
            .position(|index| *index == self.selected)
            .unwrap_or(0);
        self.selected = indices[pos.saturating_sub(1)];
    }

    pub fn toggle_expand(&mut self, task_id: Option<&str>) {
        if let Some(node) = self.selected_node(task_id) {
            let id = node.id.clone();
            if let Some(pos) = self.expanded_nodes.iter().position(|e| e == &id) {
                self.expanded_nodes.remove(pos);
            } else {
                self.expanded_nodes.push(id);
            }
        }
    }

    pub fn is_expanded(&self, id: &str) -> bool {
        self.expanded_nodes.iter().any(|e| e == id)
    }

    pub fn has_nodes(&self, task_id: Option<&str>) -> bool {
        self.nodes
            .iter()
            .any(|node| task_id.is_none_or(|id| node.task_id == id))
    }

    pub fn selected_node(&self, task_id: Option<&str>) -> Option<&GraphNode> {
        match self.nodes.get(self.selected) {
            Some(node) if task_id.is_none_or(|id| node.task_id == id) => Some(node),
            _ => self
                .visible_indices(task_id)
                .first()
                .and_then(|index| self.nodes.get(*index)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

        graph.toggle_expand(Some("task-b"));
        assert!(graph.is_expanded(&first.to_string()));
        assert!(!graph.is_expanded(&second.to_string()));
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
    }
}
