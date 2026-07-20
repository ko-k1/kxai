use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap, HashSet};

use chrono::Utc;
use kxai_shared::id::{AgentId, TaskId};
use kxai_shared::task::{Task, TaskState};

use crate::task::Dag;

#[derive(Debug, Clone)]
pub struct ScheduledTask {
    pub task: Task,
    pub priority_score: u64,
}

impl Eq for ScheduledTask {}

impl PartialEq for ScheduledTask {
    fn eq(&self, other: &Self) -> bool {
        self.task.id == other.task.id
    }
}

impl PartialOrd for ScheduledTask {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for ScheduledTask {
    fn cmp(&self, other: &Self) -> Ordering {
        self.priority_score
            .cmp(&other.priority_score)
            .then_with(|| self.task.created_at.cmp(&other.task.created_at).reverse())
    }
}

pub struct Scheduler {
    queue: BinaryHeap<ScheduledTask>,
    dag: Dag,
    running_tasks: HashMap<TaskId, AgentId>,
    completed_tasks: HashSet<TaskId>,
    max_concurrent: usize,
    domain_limits: HashMap<String, usize>,
}

impl Scheduler {
    pub fn new(max_concurrent: usize) -> Self {
        Self {
            queue: BinaryHeap::new(),
            dag: Dag::new(),
            running_tasks: HashMap::new(),
            completed_tasks: HashSet::new(),
            max_concurrent,
            domain_limits: HashMap::new(),
        }
    }

    pub fn enqueue(&mut self, task: Task) {
        self.dag.add_node(task.id);
        for dep in &task.dependencies {
            let _ = self.dag.add_edge(*dep, task.id);
        }

        let priority_score = self.calculate_priority(&task);
        self.queue.push(ScheduledTask {
            task,
            priority_score,
        });
    }

    fn calculate_priority(&self, task: &Task) -> u64 {
        let priority_weight = (255 - task.priority) as u64;
        let elapsed = Utc::now() - task.created_at;
        let age_hours = elapsed.num_hours().max(0) as u64;
        priority_weight * 1000 + age_hours.min(999)
    }

    pub fn schedule_next(&mut self) -> Option<Task> {
        if self.running_tasks.len() >= self.max_concurrent {
            return None;
        }

        let mut temp: Vec<ScheduledTask> = Vec::new();
        let mut result = None;

        while let Some(st) = self.queue.pop() {
            if self.can_run(&st.task) {
                let id = st.task.id;
                let task = st.task;
                self.running_tasks.insert(id, AgentId::new());
                result = Some(task);
                break;
            }
            temp.push(st);
        }

        for st in temp {
            self.queue.push(st);
        }

        result
    }

    fn can_run(&self, task: &Task) -> bool {
        if task.state != TaskState::Queued {
            return false;
        }

        let deps = self.dag.dependencies_of(task.id);

        deps.iter()
            .all(|dep_id| self.completed_tasks.contains(dep_id))
    }

    pub fn complete_task(&mut self, task_id: TaskId) {
        self.running_tasks.remove(&task_id);
        self.completed_tasks.insert(task_id);
    }

    pub fn fail_task(&mut self, task_id: TaskId) {
        self.running_tasks.remove(&task_id);
    }

    pub fn cancel_task(&mut self, task_id: TaskId) {
        self.running_tasks.remove(&task_id);
        self.queue.retain(|scheduled| scheduled.task.id != task_id);
    }

    pub fn retry_task(&mut self, task_id: TaskId) {
        self.running_tasks.remove(&task_id);
    }

    pub fn set_concurrency_limit(&mut self, limit: usize) {
        self.max_concurrent = limit;
    }

    pub fn set_domain_limit(&mut self, domain: &str, limit: usize) {
        self.domain_limits.insert(domain.to_string(), limit);
    }

    pub fn queued_count(&self) -> usize {
        self.queue.len()
    }

    pub fn running_count(&self) -> usize {
        self.running_tasks.len()
    }

    pub fn dag(&self) -> &Dag {
        &self.dag
    }

    pub fn queued_tasks(&self) -> Vec<Task> {
        self.queue.iter().map(|st| st.task.clone()).collect()
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use kxai_shared::task::{TaskBudget, ToolPermissions};

    use super::*;

    fn queued_task() -> Task {
        Task {
            id: TaskId::new(),
            description: "queued cancellation".into(),
            kind: "test".into(),
            state: TaskState::Queued,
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
    fn cancellation_removes_queued_task() {
        let mut scheduler = Scheduler::new(0);
        let task = queued_task();
        scheduler.enqueue(task.clone());

        scheduler.cancel_task(task.id);

        assert_eq!(scheduler.queued_count(), 0);
        scheduler.set_concurrency_limit(1);
        assert!(scheduler.schedule_next().is_none());
    }
}
