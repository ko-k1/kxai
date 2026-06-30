use kxai_shared::id::AgentId;

#[derive(Clone, Debug)]
pub enum GraphNodeState {
    Thinking,
    ToolCalling,
    Completed,
}

#[derive(Clone, Debug)]
pub struct ToolCallEntry {
    pub tool: String,
    #[allow(dead_code)]
    pub args: String,
    pub result: String,
}

#[derive(Clone, Debug)]
pub struct GraphNode {
    pub id: String,
    pub label: String,
    #[allow(dead_code)]
    pub parent_id: Option<String>,
    #[allow(dead_code)]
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
            node.thinking_steps.push(step.to_string());
        }
    }

    pub fn add_tool_call(&mut self, id: AgentId, tool: &str, args: &str, result: &str) {
        let id_str = id.to_string();
        if let Some(node) = self.nodes.iter_mut().find(|n| n.id == id_str) {
            node.state = GraphNodeState::ToolCalling;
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

    pub fn select_next(&mut self) {
        if !self.nodes.is_empty() {
            self.selected = (self.selected + 1).min(self.nodes.len() - 1);
        }
    }

    pub fn select_prev(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    pub fn toggle_expand(&mut self) {
        if let Some(node) = self.nodes.get(self.selected) {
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

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    pub fn selected_node(&self) -> Option<&GraphNode> {
        self.nodes.get(self.selected)
    }
}
