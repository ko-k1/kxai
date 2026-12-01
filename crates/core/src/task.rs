use std::collections::{HashMap, HashSet, VecDeque};

use koteli_shared::error::TaskError;
use koteli_shared::id::TaskId;
use koteli_shared::task::{Task, TaskState};

pub struct TaskStateMachine;

impl TaskStateMachine {
    pub fn transition(task: &mut Task, next: TaskState) -> Result<(), TaskError> {
        if !task.state.can_transition_to(next) {
            return Err(TaskError::InvalidState {
                expected: next,
                actual: task.state,
            });
        }
        task.state = next;
        Ok(())
    }

    pub fn is_ready(task: &Task) -> bool {
        task.state == TaskState::Pending && task.dependencies.is_empty()
    }

    pub fn can_start(task: &Task) -> bool {
        task.state == TaskState::Queued
    }
}

pub struct Dag {
    nodes: HashSet<TaskId>,
    edges: HashMap<TaskId, Vec<TaskId>>,
    reverse_edges: HashMap<TaskId, Vec<TaskId>>,
}

impl Default for Dag {
    fn default() -> Self {
        Self::new()
    }
}

impl Dag {
    pub fn new() -> Self {
        Self {
            nodes: HashSet::new(),
            edges: HashMap::new(),
            reverse_edges: HashMap::new(),
        }
    }

    pub fn add_node(&mut self, id: TaskId) {
        self.nodes.insert(id);
        self.edges.entry(id).or_default();
        self.reverse_edges.entry(id).or_default();
    }

    pub fn contains_node(&self, id: TaskId) -> bool {
        self.nodes.contains(&id)
    }

    pub fn remove_node(&mut self, id: TaskId) {
        self.nodes.remove(&id);
        self.edges.remove(&id);
        self.reverse_edges.remove(&id);
        for dependents in self.edges.values_mut() {
            dependents.retain(|candidate| *candidate != id);
        }
        for dependencies in self.reverse_edges.values_mut() {
            dependencies.retain(|candidate| *candidate != id);
        }
    }

    pub fn add_edge(&mut self, from: TaskId, to: TaskId) -> Result<(), String> {
        if from == to {
            return Err("self-dependency not allowed".into());
        }
        if !self.nodes.contains(&from) {
            return Err(format!("dependency node {from} is not registered"));
        }
        if !self.nodes.contains(&to) {
            return Err(format!("dependent node {to} is not registered"));
        }
        if self
            .edges
            .get(&from)
            .is_some_and(|dependents| dependents.contains(&to))
        {
            return Err(format!("duplicate dependency edge {from} -> {to}"));
        }
        self.edges.entry(from).or_default().push(to);
        self.reverse_edges.entry(to).or_default().push(from);

        if !self.is_acyclic() {
            if let Some(dependents) = self.edges.get_mut(&from) {
                dependents.pop();
            }
            if let Some(dependencies) = self.reverse_edges.get_mut(&to) {
                dependencies.pop();
            }
            return Err("edge creates a cycle".into());
        }
        Ok(())
    }

    pub fn is_acyclic(&self) -> bool {
        let mut visited = HashSet::new();
        let mut in_progress = HashSet::new();

        for &node in &self.nodes {
            if !visited.contains(&node) && self.has_cycle(node, &mut visited, &mut in_progress) {
                return false;
            }
        }
        true
    }

    fn has_cycle(
        &self,
        node: TaskId,
        visited: &mut HashSet<TaskId>,
        in_progress: &mut HashSet<TaskId>,
    ) -> bool {
        if in_progress.contains(&node) {
            return true;
        }
        if visited.contains(&node) {
            return false;
        }

        in_progress.insert(node);
        if let Some(neighbors) = self.edges.get(&node) {
            for &next in neighbors {
                if self.has_cycle(next, visited, in_progress) {
                    return true;
                }
            }
        }
        in_progress.remove(&node);
        visited.insert(node);
        false
    }

    pub fn topological_sort(&self) -> Result<Vec<TaskId>, String> {
        let mut in_degree: HashMap<TaskId, usize> = HashMap::new();
        for &node in &self.nodes {
            in_degree.entry(node).or_insert(0);
        }
        for edges in self.edges.values() {
            for &to in edges {
                *in_degree.entry(to).or_insert(0) += 1;
            }
        }

        let mut queue: VecDeque<TaskId> = in_degree
            .iter()
            .filter(|&(_, deg)| *deg == 0)
            .map(|(&id, _)| id)
            .collect();

        let mut result = Vec::new();
        while let Some(node) = queue.pop_front() {
            result.push(node);
            if let Some(neighbors) = self.edges.get(&node) {
                for &next in neighbors {
                    if let Some(deg) = in_degree.get_mut(&next) {
                        *deg -= 1;
                        if *deg == 0 {
                            queue.push_back(next);
                        }
                    }
                }
            }
        }

        if result.len() != self.nodes.len() {
            return Err("graph contains a cycle".into());
        }
        Ok(result)
    }

    pub fn parallelizable_groups(&self) -> Vec<Vec<TaskId>> {
        let order = match self.topological_sort() {
            Ok(o) => o,
            Err(_) => return vec![],
        };

        let mut depths: HashMap<TaskId, usize> = HashMap::new();
        for &node in &order {
            let depth = self
                .reverse_edges
                .get(&node)
                .map(|deps| {
                    deps.iter()
                        .filter_map(|d| depths.get(d))
                        .max()
                        .copied()
                        .unwrap_or(0)
                        + 1
                })
                .unwrap_or(1);
            depths.insert(node, depth);
        }

        let mut groups: HashMap<usize, Vec<TaskId>> = HashMap::new();
        for (&node, &depth) in &depths {
            groups.entry(depth).or_default().push(node);
        }

        let mut result: Vec<_> = groups.into_values().collect();
        result.sort_by_key(|g| depths.get(&g[0]).copied().unwrap_or(0));
        result
    }

    pub fn dependencies_of(&self, id: TaskId) -> Vec<TaskId> {
        self.reverse_edges.get(&id).cloned().unwrap_or_default()
    }

    pub fn dependents_of(&self, id: TaskId) -> Vec<TaskId> {
        self.edges.get(&id).cloned().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use koteli_shared::id::TaskId;
    use koteli_shared::task::{Task, TaskBudget, TaskState, ToolPermissions};

    use super::{Dag, TaskStateMachine};

    fn task(state: TaskState) -> Task {
        Task {
            id: TaskId::new(),
            description: "state test".into(),
            kind: "test".into(),
            state,
            priority: 0,
            dependencies: vec![],
            owner: None,
            context_refs: vec![],
            budget: TaskBudget::default(),
            created_at: Utc::now(),
            deadline: None,
            agent_profile: None,
            model: None,
            model_profile: None,
            tool_permissions: ToolPermissions::default(),
            retry_feedback: vec![],
            brief: Default::default(),
            session: None,
            parent: None,
            resumes: None,
        }
    }

    #[test]
    fn transition_table_covers_every_allowed_and_forbidden_edge() {
        let allowed = [
            (TaskState::Pending, TaskState::Queued),
            (TaskState::Queued, TaskState::Running),
            (TaskState::Running, TaskState::Passed),
            (TaskState::Running, TaskState::Failed),
            (TaskState::Running, TaskState::Retry),
            (TaskState::Running, TaskState::Suspended),
            (TaskState::Suspended, TaskState::Running),
            (TaskState::Suspended, TaskState::Queued),
            (TaskState::Retry, TaskState::Queued),
            (TaskState::Retry, TaskState::Running),
            (TaskState::Retry, TaskState::RetryExhausted),
            (TaskState::Passed, TaskState::Merged),
            (TaskState::Pending, TaskState::Cancelled),
            (TaskState::Queued, TaskState::Cancelled),
            (TaskState::Running, TaskState::Cancelled),
            (TaskState::Passed, TaskState::Cancelled),
            (TaskState::Retry, TaskState::Cancelled),
            (TaskState::Suspended, TaskState::Cancelled),
        ];

        for current in TaskState::ALL {
            for next in TaskState::ALL {
                let expected = allowed.contains(&(current, next));
                assert_eq!(
                    current.can_transition_to(next),
                    expected,
                    "predicate mismatch for {current:?} -> {next:?}"
                );

                let mut candidate = task(current);
                assert_eq!(
                    TaskStateMachine::transition(&mut candidate, next).is_ok(),
                    expected,
                    "transition mismatch for {current:?} -> {next:?}"
                );
                assert_eq!(
                    candidate.state,
                    if expected { next } else { current },
                    "state mutation mismatch for {current:?} -> {next:?}"
                );
            }
        }
    }

    #[test]
    fn terminal_states_have_no_outgoing_transitions() {
        for state in TaskState::ALL {
            let expected_terminal = matches!(
                state,
                TaskState::Failed
                    | TaskState::RetryExhausted
                    | TaskState::Cancelled
                    | TaskState::Merged
            );
            assert_eq!(state.is_terminal(), expected_terminal);
            if expected_terminal {
                assert!(
                    TaskState::ALL
                        .into_iter()
                        .all(|next| !state.can_transition_to(next))
                );
            }
        }
    }

    #[test]
    fn generated_acyclic_graphs_preserve_topological_order_and_reject_cycles() {
        for seed in 1_u64..=64 {
            let node_count = 2 + (seed as usize % 19);
            let nodes: Vec<_> = (0..node_count).map(|_| TaskId::new()).collect();
            let mut dag = Dag::new();
            for node in &nodes {
                dag.add_node(*node);
            }

            let mut edges = Vec::new();
            for pair in nodes.windows(2) {
                dag.add_edge(pair[0], pair[1]).unwrap();
                edges.push((pair[0], pair[1]));
            }

            let mut generated = seed;
            for from in 0..node_count {
                for to in (from + 2)..node_count {
                    generated = generated
                        .wrapping_mul(6_364_136_223_846_793_005)
                        .wrapping_add(1);
                    if generated % 4 == 0 {
                        dag.add_edge(nodes[from], nodes[to]).unwrap();
                        edges.push((nodes[from], nodes[to]));
                    }
                }
            }

            let order = dag.topological_sort().unwrap();
            for (from, to) in &edges {
                let from_position = order.iter().position(|node| node == from).unwrap();
                let to_position = order.iter().position(|node| node == to).unwrap();
                assert!(from_position < to_position);
            }

            assert!(dag.add_edge(nodes[node_count - 1], nodes[0]).is_err());
            assert!(dag.is_acyclic());
            assert_eq!(dag.topological_sort().unwrap().len(), node_count);
        }
    }
}
