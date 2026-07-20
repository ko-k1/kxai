use std::collections::{HashMap, HashSet, VecDeque};

use kxai_shared::error::TaskError;
use kxai_shared::id::TaskId;
use kxai_shared::task::{Task, TaskBudget, TaskState};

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

    pub fn add_edge(&mut self, from: TaskId, to: TaskId) -> Result<(), String> {
        if from == to {
            return Err("self-dependency not allowed".into());
        }
        self.edges.entry(from).or_default().push(to);
        self.reverse_edges.entry(to).or_default().push(from);

        if !self.is_acyclic() {
            self.edges.get_mut(&from).unwrap().pop();
            self.reverse_edges.get_mut(&to).unwrap().pop();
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

pub struct BudgetEnforcer;

impl BudgetEnforcer {
    pub fn check_tokens(budget: &TaskBudget, used: u64) -> Result<(), TaskError> {
        if used > budget.max_tokens {
            return Err(TaskError::BudgetExceeded {
                kind: kxai_shared::error::BudgetKind::Tokens,
                limit: budget.max_tokens,
                actual: used,
            });
        }
        Ok(())
    }

    pub fn check_duration(budget: &TaskBudget, elapsed_secs: u64) -> Result<(), TaskError> {
        if elapsed_secs > budget.max_duration_secs {
            return Err(TaskError::BudgetExceeded {
                kind: kxai_shared::error::BudgetKind::Duration,
                limit: budget.max_duration_secs,
                actual: elapsed_secs,
            });
        }
        Ok(())
    }

    pub fn check_retries(budget: &TaskBudget, attempts: u8) -> Result<(), TaskError> {
        if attempts > budget.max_retries {
            return Err(TaskError::RetryExhausted {
                attempts,
                last_error: Box::new(kxai_shared::error::SystemError::Internal(
                    "retry count exceeded".into(),
                )),
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use kxai_shared::id::TaskId;
    use kxai_shared::task::{Task, TaskBudget, TaskState, ToolPermissions};

    use super::TaskStateMachine;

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
            tool_permissions: ToolPermissions::default(),
            retry_feedback: vec![],
        }
    }

    #[test]
    fn explicit_cancellation_is_allowed_from_every_non_final_state() {
        for state in [
            TaskState::Pending,
            TaskState::Queued,
            TaskState::Running,
            TaskState::Passed,
            TaskState::Failed,
            TaskState::Retry,
            TaskState::RetryExhausted,
            TaskState::Suspended,
        ] {
            let mut task = task(state);
            TaskStateMachine::transition(&mut task, TaskState::Cancelled).unwrap();
            assert_eq!(task.state, TaskState::Cancelled);
        }
    }

    #[test]
    fn final_states_cannot_be_cancelled_again() {
        for state in [TaskState::Cancelled, TaskState::Merged] {
            let mut task = task(state);
            assert!(TaskStateMachine::transition(&mut task, TaskState::Cancelled).is_err());
        }
    }
}
