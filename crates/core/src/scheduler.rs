use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap, HashSet};
use std::sync::Arc;

use chrono::{DateTime, Utc};
use koteli_shared::id::TaskId;
use koteli_shared::task::{ContextKind, Scope, Task, TaskState, targets_overlap};

use crate::task::Dag;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SchedulerError {
    #[error("task {0} is already registered")]
    DuplicateTask(TaskId),
    #[error("task {task_id} depends on itself")]
    SelfDependency { task_id: TaskId },
    #[error("task {task_id} lists dependency {dependency} more than once")]
    DuplicateDependency { task_id: TaskId, dependency: TaskId },
    #[error("task {task_id} depends on unknown task {dependency}")]
    MissingDependency { task_id: TaskId, dependency: TaskId },
    #[error("task {task_id} has invalid dependency graph: {reason}")]
    InvalidGraph { task_id: TaskId, reason: String },
    #[error("task {0} is not registered")]
    NotRegistered(TaskId),
    #[error("task {task_id} cannot be queued from state {state:?}")]
    InvalidQueueState { task_id: TaskId, state: TaskState },
    #[error("task {0} is already queued, running, or completed")]
    AlreadyScheduled(TaskId),
}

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

/// The definitions a task locks in each of its writable targets, by target
/// as the task names it; a target absent is locked whole (I-056 S2).
pub type Locks = BTreeMap<String, BTreeSet<String>>;

/// Which definitions a task will change, asked once per task.
///
/// WHY a trait: finding definitions needs the files and a parser, which the
/// application owns; the scheduler only compares the answers.
pub trait DefinitionLocks: Send + Sync {
    /// The definitions `task` locks: for each writable target, the ids of
    /// the definitions its description names there; a target it names none
    /// of is left out, so it is locked whole.
    fn locks(&self, task: &Task) -> Locks;
}

/// Why a queued task waits (I-057 S4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum WaitKind {
    /// An overlapping target or a shared definition lock.
    Write,
    /// Its domain runs its limit.
    Domain,
    /// A dependency has not completed.
    Dependency,
}

impl WaitKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Write => "write",
            Self::Domain => "domain",
            Self::Dependency => "dependency",
        }
    }
}

/// One edge of the wait-for graph: `task` waits on `waits_on`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wait {
    pub task: TaskId,
    pub waits_on: TaskId,
    pub kind: WaitKind,
}

/// What a queued task's score is made of (I-057 S3).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScoreParts {
    /// `(255 - priority) * 1000`: an explicit priority still dominates.
    pub priority: u64,
    /// 1 per minute queued, at most 600.
    pub waited: u64,
    /// 50 per ancestor, so steps finish before their parents move on.
    pub depth: u64,
    /// 100 per task that depends on it.
    pub dependents: u64,
    /// 75 elevated, 150 high.
    pub risk: u64,
    /// 500 within 10 minutes of its deadline, 200 within an hour.
    pub deadline: u64,
}

impl ScoreParts {
    pub fn total(&self) -> u64 {
        self.priority + self.waited + self.depth + self.dependents + self.risk + self.deadline
    }

    /// Each part by name, in a fixed order.
    pub fn named(&self) -> [(&'static str, u64); 6] {
        [
            ("priority", self.priority),
            ("waited", self.waited),
            ("depth", self.depth),
            ("dependents", self.dependents),
            ("risk", self.risk),
            ("deadline", self.deadline),
        ]
    }
}

/// How many tasks of one domain may run at once (I-057 S2): `default` for
/// every domain, `by_domain` for named ones; 0 means no limit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DomainLimits {
    pub default: usize,
    pub by_domain: HashMap<String, usize>,
}

impl DomainLimits {
    /// The limit of `domain`; 0 when it has none.
    fn of(&self, domain: &str) -> usize {
        self.by_domain.get(domain).copied().unwrap_or(self.default)
    }
}

/// A task's domain: the area of its first writable target (`root` for the
/// project root's), or none without one.
///
/// WHY the area: it is how the Domain Lead groups a split task's steps
/// (I-052 S4), so a domain is the same part of the project both see.
pub fn domain_of(task: &Task) -> Option<String> {
    NamedDomains::default().domain_of(task)
}

/// Domains named by path prefix in config (I-073 S3), over the area a task
/// would otherwise belong to.
///
/// WHY the longest prefix, not the first in the file: the config map does not
/// keep its order, and the most specific prefix is what a reader expects to
/// win where two overlap.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NamedDomains {
    /// Each name with its path prefixes, without a trailing `/`.
    pub domains: Vec<(String, Vec<String>)>,
}

impl NamedDomains {
    /// The domain of `target`: the name whose prefix it starts with on whole
    /// path segments, the longest prefix winning, else its area (`root` for
    /// the project root's).
    pub fn of_target(&self, target: &str) -> String {
        let target = target.replace('\\', "/");
        let named = self
            .domains
            .iter()
            .flat_map(|(name, prefixes)| prefixes.iter().map(move |prefix| (name, prefix)))
            .filter(|(_, prefix)| {
                target == **prefix
                    || target
                        .strip_prefix(prefix.as_str())
                        .is_some_and(|rest| rest.starts_with('/'))
            })
            .max_by_key(|(_, prefix)| prefix.len());
        if let Some((name, _)) = named {
            return name.clone();
        }
        let area = crate::execution_plan::area_of(&target);
        if area.is_empty() { "root".into() } else { area }
    }

    /// A task's domain: its first writable target's, or none without one.
    pub fn domain_of(&self, task: &Task) -> Option<String> {
        writable_targets(task)
            .into_iter()
            .next()
            .map(|target| self.of_target(&target))
    }
}

pub struct Scheduler {
    queue: BinaryHeap<ScheduledTask>,
    queued_tasks: HashSet<TaskId>,
    dag: Dag,
    running_tasks: HashSet<TaskId>,
    capacity_yielding_tasks: HashSet<TaskId>,
    completed_tasks: HashSet<TaskId>,
    max_concurrent: usize,
    /// What each running task may write, and its parent.
    running_writes: HashMap<TaskId, RunningWrites>,
    /// Queued tasks waiting on a running task's writes, by the task they
    /// wait on.
    write_waits: HashMap<TaskId, TaskId>,
    /// Write waits not yet taken by [`Scheduler::take_new_write_waits`].
    new_write_waits: Vec<(TaskId, TaskId)>,
    /// Whether each of `write_waits` is a write or a domain wait.
    wait_kinds: HashMap<TaskId, WaitKind>,
    /// Cycles found and not yet taken by [`Scheduler::take_deadlocks`]:
    /// the task to fail and the cycle it closes.
    deadlocks: Vec<(TaskId, Vec<TaskId>)>,
    /// Tasks already reported in a cycle, so each is failed once.
    deadlocked: HashSet<TaskId>,
    /// Finds what each task locks; none locks every target whole.
    definition_locks: Option<Arc<dyn DefinitionLocks>>,
    /// Each queued task's locks, found once.
    queued_locks: HashMap<TaskId, Locks>,
    /// How many tasks of each domain may run at once.
    domain_limits: DomainLimits,
    named_domains: NamedDomains,
    /// Each scheduled task's parent, for its depth.
    parents: HashMap<TaskId, TaskId>,
}

struct RunningWrites {
    targets: Vec<String>,
    parent: Option<TaskId>,
    locks: Locks,
}

impl Scheduler {
    pub fn new(max_concurrent: usize) -> Self {
        Self {
            queue: BinaryHeap::new(),
            queued_tasks: HashSet::new(),
            dag: Dag::new(),
            running_tasks: HashSet::new(),
            capacity_yielding_tasks: HashSet::new(),
            completed_tasks: HashSet::new(),
            max_concurrent,
            running_writes: HashMap::new(),
            write_waits: HashMap::new(),
            new_write_waits: Vec::new(),
            wait_kinds: HashMap::new(),
            deadlocks: Vec::new(),
            deadlocked: HashSet::new(),
            definition_locks: None,
            queued_locks: HashMap::new(),
            domain_limits: DomainLimits::default(),
            named_domains: NamedDomains::default(),
            parents: HashMap::new(),
        }
    }

    /// Run at most `limits` tasks of each domain at once (I-057 S2).
    /// Name domains by path prefix (I-073 S3).
    pub fn with_named_domains(mut self, named: NamedDomains) -> Self {
        self.named_domains = named;
        self
    }

    /// The names domains are known by.
    pub fn named_domains(&self) -> &NamedDomains {
        &self.named_domains
    }

    pub fn with_domain_limits(mut self, limits: DomainLimits) -> Self {
        self.domain_limits = limits;
        self
    }

    /// The running task `task` must wait for because its domain is full,
    /// if any: the lowest-id running task of that domain.
    ///
    /// WHY a yielding task and `task`'s family are not counted: a parent
    /// waiting for its children holds no slot of their work, and a child
    /// must never wait on its own parent.
    fn domain_conflict(&self, task: &Task) -> Option<TaskId> {
        let domain = self.named_domains.domain_of(task)?;
        let limit = self.domain_limits.of(&domain);
        if limit == 0 {
            return None;
        }
        let running: Vec<TaskId> = self
            .running_writes
            .iter()
            .filter(|(id, _)| !self.capacity_yielding_tasks.contains(id))
            .filter(|(id, _)| !self.related(task, **id))
            .filter(|(_, writes)| {
                writes
                    .targets
                    .first()
                    .map(|target| self.named_domains.of_target(target))
                    == Some(domain.clone())
            })
            .map(|(id, _)| *id)
            .collect();
        (running.len() >= limit)
            .then(|| running.into_iter().min_by_key(|id| id.0))
            .flatten()
    }

    /// Let tasks on one file run together when the definitions they lock,
    /// as `locks` finds them, are disjoint (I-056 S2).
    pub fn with_definition_locks(mut self, locks: Arc<dyn DefinitionLocks>) -> Self {
        self.definition_locks = Some(locks);
        self
    }

    /// `task`'s locks, found once and kept while it is queued.
    fn locks_for(&mut self, task: &Task) -> Locks {
        let Some(finder) = &self.definition_locks else {
            return Locks::new();
        };
        self.queued_locks
            .entry(task.id)
            .or_insert_with(|| finder.locks(task))
            .clone()
    }

    pub fn register_task(&mut self, task: &Task) -> Result<(), SchedulerError> {
        if self.dag.contains_node(task.id) {
            return Err(SchedulerError::DuplicateTask(task.id));
        }

        let mut dependencies = HashSet::new();
        for dependency in &task.dependencies {
            if *dependency == task.id {
                return Err(SchedulerError::SelfDependency { task_id: task.id });
            }
            if !dependencies.insert(*dependency) {
                return Err(SchedulerError::DuplicateDependency {
                    task_id: task.id,
                    dependency: *dependency,
                });
            }
            if !self.dag.contains_node(*dependency) {
                return Err(SchedulerError::MissingDependency {
                    task_id: task.id,
                    dependency: *dependency,
                });
            }
        }

        self.dag.add_node(task.id);
        for dep in &task.dependencies {
            if let Err(reason) = self.dag.add_edge(*dep, task.id) {
                self.dag.remove_node(task.id);
                return Err(SchedulerError::InvalidGraph {
                    task_id: task.id,
                    reason,
                });
            }
        }
        Ok(())
    }

    pub fn enqueue(&mut self, task: Task) -> Result<(), SchedulerError> {
        if task.state != TaskState::Queued {
            return Err(SchedulerError::InvalidQueueState {
                task_id: task.id,
                state: task.state,
            });
        }
        self.register_task(&task)?;
        if let Err(error) = self.queue_registered(task.clone()) {
            self.dag.remove_node(task.id);
            return Err(error);
        }
        Ok(())
    }

    pub fn queue_registered(&mut self, task: Task) -> Result<(), SchedulerError> {
        if !self.dag.contains_node(task.id) {
            return Err(SchedulerError::NotRegistered(task.id));
        }
        if task.state != TaskState::Queued {
            return Err(SchedulerError::InvalidQueueState {
                task_id: task.id,
                state: task.state,
            });
        }
        if self.queued_tasks.contains(&task.id)
            || self.running_tasks.contains(&task.id)
            || self.completed_tasks.contains(&task.id)
        {
            return Err(SchedulerError::AlreadyScheduled(task.id));
        }

        if let Some(parent) = task.parent {
            self.parents.insert(task.id, parent);
        }
        let priority_score = self.calculate_priority(&task);
        self.queued_tasks.insert(task.id);
        self.queue.push(ScheduledTask {
            task,
            priority_score,
        });
        Ok(())
    }

    pub fn unregister_task(&mut self, task_id: TaskId) {
        self.cancel_task(task_id);
        self.completed_tasks.remove(&task_id);
        self.dag.remove_node(task_id);
    }

    fn calculate_priority(&self, task: &Task) -> u64 {
        self.calculate_priority_at(task, Utc::now())
    }

    fn calculate_priority_at(&self, task: &Task, now: DateTime<Utc>) -> u64 {
        self.score_parts_at(task, now).total()
    }

    /// `task`'s score at `now`, part by part (I-057 S3).
    ///
    /// WHY these inputs: agents create every task with priority 100 and no
    /// deadline (ADR-0012), so only what the system knows of a task (how
    /// long it waited, where it sits in its family, who waits on it, what is
    /// at stake) can tell queued tasks apart.
    pub fn score_parts_at(&self, task: &Task, now: DateTime<Utc>) -> ScoreParts {
        use koteli_shared::task::RiskLevel;
        let waited_minutes = (now - task.created_at).num_minutes().max(0) as u64;
        // INVARIANT: parents form no cycle; the bound only keeps a broken
        // chain from looping.
        let depth = std::iter::successors(task.parent, |id| self.parents.get(id).copied())
            .take(self.parents.len() + 1)
            .count() as u64;
        let deadline = task.deadline.map_or(0, |deadline| {
            let left = deadline - now;
            if left <= chrono::Duration::minutes(10) {
                500
            } else if left <= chrono::Duration::hours(1) {
                200
            } else {
                0
            }
        });
        ScoreParts {
            priority: (255 - task.priority) as u64 * 1000,
            waited: waited_minutes.min(600),
            depth: 50 * depth,
            dependents: 100 * self.dag.dependents_of(task.id).len() as u64,
            risk: match task.brief.risk.level {
                RiskLevel::Low => 0,
                RiskLevel::Elevated => 75,
                RiskLevel::High => 150,
            },
            deadline,
        }
    }

    /// Each queued task's score now, part by part.
    pub fn queued_scores(&self) -> HashMap<TaskId, ScoreParts> {
        let now = Utc::now();
        self.queue
            .iter()
            .map(|scheduled| (scheduled.task.id, self.score_parts_at(&scheduled.task, now)))
            .collect()
    }

    pub fn schedule_next(&mut self) -> Option<Task> {
        let capacity_consumers = self
            .running_tasks
            .len()
            .saturating_sub(self.capacity_yielding_tasks.len());
        if capacity_consumers >= self.max_concurrent {
            // WHY guarded here too: a full scheduler is where a cycle would
            // leave its tasks waiting for ever.
            self.guard_against_deadlock();
            return None;
        }

        self.refresh_priorities();
        let mut temp: Vec<ScheduledTask> = Vec::new();
        let mut result = None;

        while let Some(st) = self.queue.pop() {
            if !self.can_run(&st.task) {
                temp.push(st);
                continue;
            }
            // WHY wait instead of run: two tasks writing the same file both
            // spend a full attempt and validation, and the repository then
            // refuses the later commit. Waiting costs neither.
            let locks = self.locks_for(&st.task);
            let write_blocker = self.write_conflict(&st.task, &locks);
            let domain_blocker = write_blocker
                .is_none()
                .then(|| self.domain_conflict(&st.task))
                .flatten();
            if let Some(blocker) = write_blocker.or(domain_blocker) {
                let kind = if write_blocker.is_some() {
                    WaitKind::Write
                } else {
                    WaitKind::Domain
                };
                self.wait_kinds.insert(st.task.id, kind);
                if self.write_waits.insert(st.task.id, blocker) != Some(blocker) {
                    self.new_write_waits.push((st.task.id, blocker));
                    if domain_blocker.is_some() {
                        let domain = self.named_domains.domain_of(&st.task).unwrap_or_default();
                        tracing::info!(
                            task = %st.task.id,
                            %domain,
                            limit = self.domain_limits.of(&domain),
                            running = %blocker,
                            "the task waits: its domain is full"
                        );
                    }
                }
                temp.push(st);
                continue;
            }
            let id = st.task.id;
            let task = st.task;
            self.queued_tasks.remove(&id);
            self.write_waits.remove(&id);
            self.wait_kinds.remove(&id);
            self.running_tasks.insert(id);
            self.queued_locks.remove(&id);
            self.running_writes.insert(
                id,
                RunningWrites {
                    targets: writable_targets(&task),
                    parent: task.parent,
                    locks,
                },
            );
            result = Some(task);
            break;
        }

        for st in temp {
            self.queue.push(st);
        }
        self.guard_against_deadlock();

        result
    }

    /// Who each queued task waits on now, and why, sorted.
    pub fn waits(&self) -> Vec<Wait> {
        let mut waits: Vec<Wait> = self
            .write_waits
            .iter()
            .filter(|(task, _)| self.queued_tasks.contains(task))
            .map(|(task, waits_on)| Wait {
                task: *task,
                waits_on: *waits_on,
                kind: self
                    .wait_kinds
                    .get(task)
                    .copied()
                    .unwrap_or(WaitKind::Write),
            })
            .collect();
        for scheduled in &self.queue {
            for dependency in self.dag.dependencies_of(scheduled.task.id) {
                if !self.completed_tasks.contains(&dependency) {
                    waits.push(Wait {
                        task: scheduled.task.id,
                        waits_on: dependency,
                        kind: WaitKind::Dependency,
                    });
                }
            }
        }
        waits.sort_by_key(|wait| (wait.task.0, wait.waits_on.0, wait.kind));
        waits.dedup();
        waits
    }

    /// Cycles found since the last call: the youngest task of each, to be
    /// failed, and the cycle (I-057 S4).
    pub fn take_deadlocks(&mut self) -> Vec<(TaskId, Vec<TaskId>)> {
        std::mem::take(&mut self.deadlocks)
    }

    /// Look for a cycle in the wait-for graph and name its youngest task.
    ///
    /// WHY a guard: only running tasks hold locks and a running task never
    /// waits here, so no cycle should form; one that does would stall its
    /// tasks for ever, so it is broken where it costs least, at the task
    /// that started waiting last (ids are time-ordered).
    fn guard_against_deadlock(&mut self) {
        let waits = self.waits();
        let mut on: HashMap<TaskId, Vec<TaskId>> = HashMap::new();
        for wait in &waits {
            on.entry(wait.task).or_default().push(wait.waits_on);
        }
        let mut starts: Vec<TaskId> = on.keys().copied().collect();
        starts.sort_by_key(|id| id.0);
        for start in starts {
            if self.deadlocked.contains(&start) {
                continue;
            }
            if let Some(cycle) = cycle_from(start, &on) {
                if cycle.iter().any(|task| self.deadlocked.contains(task)) {
                    continue;
                }
                let youngest = *cycle
                    .iter()
                    .max_by_key(|id| id.0)
                    .expect("a cycle has tasks");
                self.deadlocked.extend(cycle.iter().copied());
                self.deadlocks.push((youngest, cycle));
            }
        }
    }

    /// Test only: make `task` wait on `waits_on`, as no scheduling can.
    #[cfg(test)]
    pub(crate) fn inject_wait(&mut self, task: TaskId, waits_on: TaskId) {
        self.write_waits.insert(task, waits_on);
        self.wait_kinds.insert(task, WaitKind::Write);
    }

    fn refresh_priorities(&mut self) {
        let now = Utc::now();
        let mut queued = std::mem::take(&mut self.queue).into_vec();
        for scheduled in &mut queued {
            scheduled.priority_score = self.calculate_priority_at(&scheduled.task, now);
        }
        self.queue = BinaryHeap::from(queued);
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
        self.capacity_yielding_tasks.remove(&task_id);
        self.running_writes.remove(&task_id);
        self.queued_locks.remove(&task_id);
        self.parents.remove(&task_id);
        self.completed_tasks.insert(task_id);
    }

    pub fn fail_task(&mut self, task_id: TaskId) {
        self.running_tasks.remove(&task_id);
        self.capacity_yielding_tasks.remove(&task_id);
        self.running_writes.remove(&task_id);
        self.queued_locks.remove(&task_id);
    }

    pub fn cancel_task(&mut self, task_id: TaskId) {
        self.running_tasks.remove(&task_id);
        self.capacity_yielding_tasks.remove(&task_id);
        self.running_writes.remove(&task_id);
        self.queued_locks.remove(&task_id);
        self.write_waits.remove(&task_id);
        self.queue.retain(|scheduled| scheduled.task.id != task_id);
        self.queued_tasks.remove(&task_id);
    }

    pub fn retry_task(&mut self, task_id: TaskId) {
        self.running_tasks.remove(&task_id);
        self.capacity_yielding_tasks.remove(&task_id);
        self.running_writes.remove(&task_id);
        self.queued_locks.remove(&task_id);
    }

    /// Queued tasks that started waiting on a running task's writes since
    /// the last call, each with the task it waits on. A task is reported
    /// again only when it comes to wait on a different task.
    pub fn take_new_write_waits(&mut self) -> Vec<(TaskId, TaskId)> {
        std::mem::take(&mut self.new_write_waits)
    }

    /// The running task `task` (locking `locks`) must wait for, if any: one
    /// whose writable targets overlap `task`'s and that is neither its
    /// ancestor nor its descendant. The lowest id wins, so the answer is
    /// stable.
    ///
    /// WHY one file locked by definitions on both sides is no overlap when
    /// they are disjoint: the two changes touch different definitions, and
    /// if a guess was wrong the commit's entity check retries the later one
    /// (I-055 S4).
    fn write_conflict(&self, task: &Task, locks: &Locks) -> Option<TaskId> {
        let targets = writable_targets(task);
        if targets.is_empty() {
            return None;
        }
        self.running_writes
            .iter()
            .filter(|(running, writes)| {
                !self.related(task, **running)
                    && writes.targets.iter().any(|held| {
                        targets.iter().any(|wanted| {
                            targets_overlap(held, wanted)
                                && !disjoint_definitions(held, wanted, &writes.locks, locks)
                        })
                    })
            })
            .map(|(running, _)| *running)
            .min_by_key(|running| running.0)
    }

    /// `running` is an ancestor or a descendant of `task`.
    ///
    /// WHY exempt: a coordinator's targets contain every child's, and its
    /// children run while it waits for them.
    fn related(&self, task: &Task, running: TaskId) -> bool {
        let ancestors = |start: Option<TaskId>| {
            std::iter::successors(start, |id| {
                self.running_writes.get(id).and_then(|writes| writes.parent)
            })
            // INVARIANT: parents form no cycle; the bound only keeps a broken
            // chain from looping.
            .take(self.running_writes.len() + 1)
        };
        ancestors(task.parent).any(|id| id == running)
            || ancestors(
                self.running_writes
                    .get(&running)
                    .and_then(|writes| writes.parent),
            )
            .any(|id| id == task.id)
    }

    /// Keep an orchestration task visible as running while allowing its child
    /// work to consume the bounded execution slot.
    pub fn yield_task_capacity(&mut self, task_id: TaskId) -> bool {
        self.running_tasks.contains(&task_id)
            && (self.capacity_yielding_tasks.contains(&task_id)
                || self.capacity_yielding_tasks.insert(task_id))
    }

    pub fn set_concurrency_limit(&mut self, limit: usize) {
        self.max_concurrent = limit;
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

    pub fn dependencies_satisfied(&self, task_id: TaskId) -> bool {
        self.dag
            .dependencies_of(task_id)
            .iter()
            .all(|dependency| self.completed_tasks.contains(dependency))
    }

    pub fn dependents_of(&self, task_id: TaskId) -> Vec<TaskId> {
        self.dag.dependents_of(task_id)
    }

    pub fn queued_tasks(&self) -> Vec<Task> {
        self.queue.iter().map(|st| st.task.clone()).collect()
    }
}

/// The cycle through `start` in `on` (each task's waits), in order from
/// `start`, if following its waits returns to it.
///
/// INVARIANT: bounded by the graph's size, so a long chain ends.
fn cycle_from(start: TaskId, on: &HashMap<TaskId, Vec<TaskId>>) -> Option<Vec<TaskId>> {
    let mut stack: Vec<(TaskId, Vec<TaskId>)> = vec![(start, vec![start])];
    let mut seen: HashSet<TaskId> = HashSet::new();
    while let Some((at, path)) = stack.pop() {
        for next in on.get(&at).into_iter().flatten() {
            if *next == start {
                return Some(path);
            }
            if path.len() <= on.len() && seen.insert(*next) {
                let mut longer = path.clone();
                longer.push(*next);
                stack.push((*next, longer));
            }
        }
    }
    None
}

/// Whether `held` and `wanted` are one file that both sides lock by
/// definitions, and no definition is locked by both.
fn disjoint_definitions(
    held: &str,
    wanted: &str,
    held_locks: &Locks,
    wanted_locks: &Locks,
) -> bool {
    if held != wanted {
        return false;
    }
    match (held_locks.get(held), wanted_locks.get(wanted)) {
        (Some(held), Some(wanted)) => held.is_disjoint(wanted),
        _ => false,
    }
}

/// The targets `task` may write, as the task names them.
fn writable_targets(task: &Task) -> Vec<String> {
    task.context_refs
        .iter()
        .filter(|context| {
            matches!(context.kind, ContextKind::File) && context.scope == Scope::ReadWrite
        })
        .map(|context| context.id.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use koteli_shared::task::{TaskBudget, ToolPermissions};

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

    fn writing(targets: &[&str]) -> Task {
        use koteli_shared::task::ContextRef;
        Task {
            context_refs: targets
                .iter()
                .map(|target| ContextRef {
                    kind: ContextKind::File,
                    id: (*target).into(),
                    scope: Scope::ReadWrite,
                })
                .collect(),
            ..queued_task()
        }
    }

    #[test]
    fn an_overlapping_task_waits_until_the_writer_ends_and_is_reported_once() {
        let mut scheduler = Scheduler::new(4);
        let writer = writing(&["src/auth/"]);
        let overlapping = writing(&["src/auth/session.rs"]);
        let disjoint = writing(&["docs/notes.md"]);
        scheduler.enqueue(writer.clone()).unwrap();
        assert_eq!(scheduler.schedule_next().unwrap().id, writer.id);
        scheduler.enqueue(overlapping.clone()).unwrap();
        scheduler.enqueue(disjoint.clone()).unwrap();

        assert_eq!(scheduler.schedule_next().unwrap().id, disjoint.id);
        assert!(scheduler.schedule_next().is_none());
        assert!(scheduler.schedule_next().is_none());
        assert_eq!(
            scheduler.take_new_write_waits(),
            vec![(overlapping.id, writer.id)]
        );
        assert!(scheduler.take_new_write_waits().is_empty());

        scheduler.complete_task(writer.id);
        assert_eq!(scheduler.schedule_next().unwrap().id, overlapping.id);
    }

    /// Locks the definitions each task's description lists after `locks:`,
    /// in every target; a task listing none locks nothing.
    struct DescribedLocks;

    impl DefinitionLocks for DescribedLocks {
        fn locks(&self, task: &Task) -> Locks {
            let Some(names) = task.description.split("locks:").nth(1) else {
                return Locks::new();
            };
            let names: BTreeSet<String> = names.split_whitespace().map(str::to_owned).collect();
            writable_targets(task)
                .into_iter()
                .map(|target| (target, names.clone()))
                .collect()
        }
    }

    fn locking(targets: &[&str], names: &str) -> Task {
        let mut task = writing(targets);
        task.description = format!("change locks: {names}");
        task
    }

    #[test]
    fn tasks_on_one_file_run_together_only_when_their_definitions_are_disjoint() {
        let mut scheduler = Scheduler::new(4).with_definition_locks(Arc::new(DescribedLocks));
        let first = locking(&["src/lib.rs"], "first");
        let last = locking(&["src/lib.rs"], "last");
        let last_too = locking(&["src/lib.rs"], "last other");
        let whole = writing(&["src/lib.rs"]);
        let directory = locking(&["src/"], "first");
        for task in [&first, &last, &last_too, &whole, &directory] {
            scheduler.enqueue(task.clone()).unwrap();
        }

        let mut started = Vec::new();
        while let Some(task) = scheduler.schedule_next() {
            started.push(task.id);
        }

        assert!(
            started.contains(&first.id) && started.contains(&last.id),
            "disjoint run together"
        );
        assert!(!started.contains(&last_too.id), "a shared definition waits");
        assert!(
            !started.contains(&whole.id),
            "a task locking the file whole waits"
        );
        assert!(!started.contains(&directory.id), "a directory target waits");

        scheduler.complete_task(last.id);
        scheduler.complete_task(first.id);
        assert_eq!(scheduler.schedule_next().unwrap().id, last_too.id);
    }

    fn capped(default: usize, by_domain: &[(&str, usize)]) -> Scheduler {
        Scheduler::new(8).with_domain_limits(DomainLimits {
            default,
            by_domain: by_domain
                .iter()
                .map(|(area, n)| ((*area).to_owned(), *n))
                .collect(),
        })
    }

    fn named(domains: &[(&str, &[&str])]) -> NamedDomains {
        NamedDomains {
            domains: domains
                .iter()
                .map(|(name, prefixes)| {
                    (
                        (*name).to_owned(),
                        prefixes.iter().map(|prefix| (*prefix).to_owned()).collect(),
                    )
                })
                .collect(),
        }
    }

    #[test]
    fn a_named_domain_takes_whole_path_segments_and_the_longest_prefix() {
        let names = named(&[
            ("auth", &["src/auth", "crates/login"]),
            ("tokens", &["src/auth/tokens"]),
        ]);
        let cases = [
            ("src/auth/session.rs", "auth"),
            ("src/auth", "auth"),
            ("src/auth/tokens/jwt.rs", "tokens"),
            ("crates/login/src/lib.rs", "auth"),
            ("src/authz/lib.rs", "root"),
            ("crates/loginx/src/lib.rs", "crates/loginx"),
            ("docs/a.md", "docs"),
            ("src\\auth\\x.rs", "auth"),
        ];
        for (target, domain) in cases {
            assert_eq!(names.of_target(target), domain, "{target}");
        }
        assert_eq!(
            names.domain_of(&writing(&["src/auth/a.rs"])).as_deref(),
            Some("auth")
        );
        assert_eq!(names.domain_of(&writing(&[])), None);
    }

    #[test]
    fn a_named_domain_s_limit_holds_its_tasks_and_not_others_of_the_same_area() {
        let mut scheduler =
            capped(0, &[("auth", 1)]).with_named_domains(named(&[("auth", &["src/auth"])]));
        let first = writing(&["src/auth/a.rs"]);
        let second = writing(&["src/auth/b.rs"]);
        let root = writing(&["src/lib.rs"]);
        for task in [&first, &second, &root] {
            scheduler.enqueue(task.clone()).unwrap();
        }

        let mut started = Vec::new();
        while let Some(task) = scheduler.schedule_next() {
            started.push(task.id);
        }

        assert_eq!(
            started.len(),
            2,
            "one auth task and the root one: {started:?}"
        );
        assert!(started.contains(&root.id), "root is another domain now");
    }

    #[test]
    fn a_capped_domain_runs_its_tasks_one_after_the_other_beside_other_domains() {
        // WHY root: a root crate's `src/` is the project root's area.
        let mut scheduler = capped(0, &[("root", 1)]);
        let first = writing(&["src/a.rs"]);
        let second = writing(&["src/b.rs"]);
        let docs = writing(&["docs/a.md"]);
        let free = writing(&[]);
        for task in [&first, &second, &docs, &free] {
            scheduler.enqueue(task.clone()).unwrap();
        }

        let mut started = Vec::new();
        while let Some(task) = scheduler.schedule_next() {
            started.push(task.id);
        }

        assert!(started.contains(&first.id) || started.contains(&second.id));
        assert!(
            !(started.contains(&first.id) && started.contains(&second.id)),
            "src runs one"
        );
        assert!(started.contains(&docs.id) && started.contains(&free.id));
        let waiting = if started.contains(&first.id) {
            second.id
        } else {
            first.id
        };
        let running = if waiting == first.id {
            second.id
        } else {
            first.id
        };
        assert_eq!(
            scheduler.take_new_write_waits(),
            vec![(waiting, running)],
            "reported once"
        );
        assert!(scheduler.schedule_next().is_none());
        assert!(scheduler.take_new_write_waits().is_empty());

        scheduler.complete_task(running);
        assert_eq!(scheduler.schedule_next().unwrap().id, waiting);
    }

    #[test]
    fn the_default_cap_applies_to_every_domain_and_a_named_one_beats_it() {
        let mut scheduler = capped(1, &[("docs", 2)]);
        let docs = [writing(&["docs/a.md"]), writing(&["docs/b.md"])];
        let crates = [
            writing(&["crates/x/src/a.rs"]),
            writing(&["crates/x/src/b.rs"]),
        ];
        for task in docs.iter().chain(crates.iter()) {
            scheduler.enqueue(task.clone()).unwrap();
        }
        let mut started = 0;
        while scheduler.schedule_next().is_some() {
            started += 1;
        }
        assert_eq!(started, 3, "both docs, one of crates/x");
    }

    #[test]
    fn a_parent_waiting_for_its_children_does_not_fill_their_domain() {
        let mut scheduler = capped(1, &[]);
        let parent = writing(&["src/a.rs", "src/b.rs"]);
        scheduler.enqueue(parent.clone()).unwrap();
        assert_eq!(scheduler.schedule_next().unwrap().id, parent.id);
        let mut child = writing(&["src/a.rs"]);
        child.parent = Some(parent.id);
        let stranger = writing(&["src/c.rs"]);
        scheduler.enqueue(child.clone()).unwrap();
        assert!(
            scheduler
                .schedule_next()
                .is_some_and(|task| task.id == child.id),
            "family never waits"
        );
        scheduler.enqueue(stranger.clone()).unwrap();
        assert!(scheduler.schedule_next().is_none(), "the child fills src");
        assert!(scheduler.yield_task_capacity(parent.id));
        scheduler.complete_task(child.id);
        assert_eq!(
            scheduler.schedule_next().unwrap().id,
            stranger.id,
            "the yielding parent does not count"
        );
    }

    #[test]
    fn each_part_of_the_score_comes_from_what_the_system_knows() {
        use koteli_shared::task::RiskLevel;
        let mut scheduler = Scheduler::new(4);
        let now = Utc::now();
        let parent = writing(&["src/a.rs"]);
        scheduler.enqueue(parent.clone()).unwrap();
        let mut child = writing(&["src/b.rs"]);
        child.parent = Some(parent.id);
        child.created_at = now - chrono::Duration::minutes(12);
        child.brief.risk.level = RiskLevel::High;
        child.deadline = Some(now + chrono::Duration::minutes(5));
        scheduler.enqueue(child.clone()).unwrap();
        let mut waiting = queued_task();
        waiting.dependencies = vec![child.id];
        scheduler.enqueue(waiting).unwrap();

        let parts = scheduler.score_parts_at(&child, now);

        assert_eq!(
            parts,
            ScoreParts {
                priority: (255 - child.priority) as u64 * 1000,
                waited: 12,
                depth: 50,
                dependents: 100,
                risk: 150,
                deadline: 500,
            }
        );
        assert_eq!(
            parts.total(),
            parts.named().iter().map(|(_, value)| value).sum::<u64>()
        );
        let mut old = queued_task();
        old.created_at = now - chrono::Duration::days(3);
        assert_eq!(
            scheduler.score_parts_at(&old, now).waited,
            600,
            "waiting is capped"
        );
        let mut later = queued_task();
        later.deadline = Some(now + chrono::Duration::minutes(30));
        assert_eq!(scheduler.score_parts_at(&later, now).deadline, 200);
    }

    #[test]
    fn the_queue_runs_in_score_order_not_arrival_order() {
        use koteli_shared::task::RiskLevel;
        let mut scheduler = Scheduler::new(1);
        let blocker = writing(&["src/a.rs"]);
        scheduler.enqueue(blocker.clone()).unwrap();
        assert_eq!(scheduler.schedule_next().unwrap().id, blocker.id);
        let first = writing(&["src/b.rs"]);
        let second = writing(&["src/c.rs"]);
        let mut risky = writing(&["src/auth.rs"]);
        risky.brief.risk.level = RiskLevel::High;
        for task in [&first, &second, &risky] {
            scheduler.enqueue(task.clone()).unwrap();
        }
        assert_eq!(scheduler.queued_scores()[&risky.id].risk, 150);

        scheduler.complete_task(blocker.id);
        assert_eq!(
            scheduler.schedule_next().unwrap().id,
            risky.id,
            "high risk overtakes"
        );
        scheduler.complete_task(risky.id);
        assert_eq!(
            scheduler.schedule_next().unwrap().id,
            first.id,
            "then arrival order"
        );
    }

    #[test]
    fn the_waits_say_who_waits_on_whom_and_why() {
        let mut scheduler = capped(0, &[("docs", 1)]);
        let writer = writing(&["src/a.rs"]);
        let docs = writing(&["docs/a.md"]);
        scheduler.enqueue(writer.clone()).unwrap();
        scheduler.enqueue(docs.clone()).unwrap();
        while scheduler.schedule_next().is_some() {}
        let overlapping = writing(&["src/a.rs"]);
        let more_docs = writing(&["docs/b.md"]);
        let mut later = queued_task();
        later.dependencies = vec![overlapping.id];
        for task in [&overlapping, &more_docs] {
            scheduler.enqueue(task.clone()).unwrap();
        }
        scheduler.enqueue(later.clone()).unwrap();
        assert!(scheduler.schedule_next().is_none());

        let waits: Vec<(TaskId, TaskId, WaitKind)> = scheduler
            .waits()
            .into_iter()
            .map(|wait| (wait.task, wait.waits_on, wait.kind))
            .collect();
        assert!(
            waits.contains(&(overlapping.id, writer.id, WaitKind::Write)),
            "{waits:?}"
        );
        assert!(
            waits.contains(&(more_docs.id, docs.id, WaitKind::Domain)),
            "{waits:?}"
        );
        assert!(
            waits.contains(&(later.id, overlapping.id, WaitKind::Dependency)),
            "{waits:?}"
        );

        scheduler.complete_task(writer.id);
        assert_eq!(scheduler.schedule_next().unwrap().id, overlapping.id);
        assert!(
            scheduler
                .waits()
                .iter()
                .all(|wait| wait.task != overlapping.id),
            "running: no wait"
        );
        assert!(
            scheduler.take_deadlocks().is_empty(),
            "no cycle, no deadlock"
        );
    }

    #[test]
    fn a_wait_cycle_is_found_once_and_broken_at_its_youngest_task() {
        let mut scheduler = Scheduler::new(4);
        let older = writing(&["src/a.rs"]);
        let middle = writing(&["src/b.rs"]);
        let youngest = writing(&["src/c.rs"]);
        let blocker = writing(&["src/a.rs"]);
        scheduler.enqueue(blocker.clone()).unwrap();
        assert!(scheduler.schedule_next().is_some());
        for task in [&older, &middle, &youngest] {
            scheduler.enqueue(task.clone()).unwrap();
        }
        // WHY injected: no scheduling makes a cycle (only running tasks
        // hold locks); the guard is for one that would.
        scheduler.inject_wait(older.id, middle.id);
        scheduler.inject_wait(middle.id, youngest.id);
        scheduler.inject_wait(youngest.id, older.id);

        scheduler.guard_against_deadlock();
        scheduler.guard_against_deadlock();

        let deadlocks = scheduler.take_deadlocks();
        assert_eq!(deadlocks.len(), 1, "found once: {deadlocks:?}");
        let (failed, cycle) = &deadlocks[0];
        assert_eq!(*failed, youngest.id, "the youngest is failed");
        assert_eq!(cycle.len(), 3);
        assert!(
            [older.id, middle.id, youngest.id]
                .iter()
                .all(|id| cycle.contains(id))
        );
    }

    #[test]
    fn a_long_chain_is_no_cycle() {
        let chain: Vec<Task> = (0..50).map(|_| writing(&[])).collect();
        let mut on: HashMap<TaskId, Vec<TaskId>> = HashMap::new();
        for pair in chain.windows(2) {
            on.entry(pair[0].id).or_default().push(pair[1].id);
        }
        assert_eq!(cycle_from(chain[0].id, &on), None);
    }

    #[test]
    fn a_task_never_waits_on_its_ancestors_or_for_read_only_work() {
        let mut scheduler = Scheduler::new(4);
        let parent = writing(&["src/"]);
        let child = Task {
            parent: Some(parent.id),
            resumes: None,
            ..writing(&["src/a.rs"])
        };
        let grandchild = Task {
            parent: Some(child.id),
            resumes: None,
            ..writing(&["src/a.rs"])
        };
        let reader = queued_task();
        scheduler.enqueue(parent.clone()).unwrap();
        scheduler.schedule_next().unwrap();
        scheduler.enqueue(child.clone()).unwrap();
        assert_eq!(scheduler.schedule_next().unwrap().id, child.id);
        scheduler.enqueue(grandchild.clone()).unwrap();
        assert_eq!(scheduler.schedule_next().unwrap().id, grandchild.id);
        scheduler.enqueue(reader.clone()).unwrap();
        assert_eq!(scheduler.schedule_next().unwrap().id, reader.id);
        assert!(scheduler.take_new_write_waits().is_empty());
    }

    #[test]
    fn a_cancelled_or_failed_writer_releases_its_targets() {
        let mut scheduler = Scheduler::new(4);
        let first = writing(&["src/lib.rs"]);
        let second = writing(&["src/lib.rs"]);
        let third = writing(&["./src/lib.rs"]);
        scheduler.enqueue(first.clone()).unwrap();
        scheduler.schedule_next().unwrap();
        scheduler.enqueue(second.clone()).unwrap();
        assert!(scheduler.schedule_next().is_none());

        scheduler.fail_task(first.id);
        assert_eq!(scheduler.schedule_next().unwrap().id, second.id);
        scheduler.enqueue(third.clone()).unwrap();
        assert!(scheduler.schedule_next().is_none());
        scheduler.cancel_task(second.id);
        assert_eq!(scheduler.schedule_next().unwrap().id, third.id);
    }

    #[test]
    fn cancellation_removes_queued_task() {
        let mut scheduler = Scheduler::new(0);
        let task = queued_task();
        scheduler.enqueue(task.clone()).unwrap();

        scheduler.cancel_task(task.id);

        assert_eq!(scheduler.queued_count(), 0);
        scheduler.set_concurrency_limit(1);
        assert!(scheduler.schedule_next().is_none());
    }

    #[test]
    fn orchestration_task_can_yield_capacity_without_leaving_running_state() {
        let mut scheduler = Scheduler::new(1);
        scheduler.enqueue(queued_task()).unwrap();
        scheduler.enqueue(queued_task()).unwrap();

        let orchestration = scheduler.schedule_next().unwrap();
        assert!(scheduler.schedule_next().is_none());

        assert!(scheduler.yield_task_capacity(orchestration.id));
        assert!(scheduler.yield_task_capacity(orchestration.id));
        let child = scheduler.schedule_next().unwrap();

        assert_ne!(child.id, orchestration.id);
        assert_eq!(scheduler.running_count(), 2);
        assert!(scheduler.schedule_next().is_none());

        scheduler.complete_task(child.id);
        scheduler.complete_task(orchestration.id);
        assert_eq!(scheduler.running_count(), 0);
    }

    #[test]
    fn registration_rejects_missing_dependencies_without_partial_mutation() {
        let mut scheduler = Scheduler::new(1);
        let mut task = queued_task();
        let missing = TaskId::new();
        task.dependencies.push(missing);

        assert_eq!(
            scheduler.register_task(&task),
            Err(SchedulerError::MissingDependency {
                task_id: task.id,
                dependency: missing,
            })
        );
        assert!(!scheduler.dag().contains_node(task.id));
    }

    #[test]
    fn completed_dependency_makes_registered_task_runnable() {
        let mut scheduler = Scheduler::new(1);
        let dependency = queued_task();
        scheduler.enqueue(dependency.clone()).unwrap();
        assert_eq!(scheduler.schedule_next().unwrap().id, dependency.id);

        let mut dependent = queued_task();
        dependent.state = TaskState::Pending;
        dependent.dependencies.push(dependency.id);
        scheduler.register_task(&dependent).unwrap();
        assert!(!scheduler.dependencies_satisfied(dependent.id));

        scheduler.complete_task(dependency.id);
        assert!(scheduler.dependencies_satisfied(dependent.id));
        dependent.state = TaskState::Queued;
        scheduler.queue_registered(dependent.clone()).unwrap();

        assert_eq!(scheduler.schedule_next().unwrap().id, dependent.id);
    }
}
