//! Running an execution plan's steps as child tasks, and reconciling their
//! outcomes.

use koteli_shared::task::Handoff;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use koteli_core::agent::{AgentBehavior, AgentOutput};
use koteli_core::event::EventBus;
use koteli_core::execution_plan::{ExecutionPlan, PlanStep, split_tokens};
use koteli_core::message::Mailbox;
use koteli_core::re_evaluation::{ReEvaluation, missed_coupling};
use koteli_core::runtime::{RuntimeError, RuntimeHandle};
use koteli_core::staging::StagingRegistry;
use koteli_core::task_policy::{PolicyReason, is_tester_target};
use koteli_core::validation::ValidationResult;
use koteli_shared::error::{AgentError, RepoError, SystemError};
use koteli_shared::id::{AgentId, TaskId};
use koteli_shared::message::Message as MailboxMessage;
use koteli_shared::task::{ContextKind, ContextRef, Scope, Task, TaskBudget, TaskState};

use crate::task_shape::{FileContextError, validate_file_context_refs};
use tracing::{info, warn};

const OUTCOME_RECONCILE_INTERVAL: Duration = Duration::from_millis(50);

/// Runtime operations required by coordinator behavior.
///
/// Child completion is read from the runtime's reliable task snapshot rather
/// than inferred from the lossy observation event bus.
#[async_trait]
pub trait ChildTaskRuntime: Send + Sync {
    async fn submit_child_task(
        &self,
        parent_agent: AgentId,
        task: Task,
    ) -> Result<TaskId, RuntimeError>;
    async fn task_states(
        &self,
        task_ids: &[TaskId],
    ) -> Result<HashMap<TaskId, TaskState>, RuntimeError>;
    /// The checks the runtime recorded for `task_id`'s latest validated
    /// attempt; empty when none ran.
    async fn task_checks(&self, task_id: TaskId) -> Result<Vec<ValidationResult>, RuntimeError>;
    async fn cancel_task(&self, task_id: TaskId) -> Result<(), RuntimeError>;
}

#[async_trait]
impl ChildTaskRuntime for RuntimeHandle {
    async fn submit_child_task(
        &self,
        parent_agent: AgentId,
        task: Task,
    ) -> Result<TaskId, RuntimeError> {
        RuntimeHandle::submit_child_task(self, parent_agent, task).await
    }

    async fn task_states(
        &self,
        task_ids: &[TaskId],
    ) -> Result<HashMap<TaskId, TaskState>, RuntimeError> {
        let snapshot = self.snapshot().await?;
        task_ids
            .iter()
            .map(|task_id| {
                snapshot
                    .task(*task_id)
                    .map(|task| (*task_id, task.state))
                    .ok_or(RuntimeError::TaskNotFound(*task_id))
            })
            .collect()
    }

    async fn task_checks(&self, task_id: TaskId) -> Result<Vec<ValidationResult>, RuntimeError> {
        Ok(self.snapshot().await?.checks(task_id).to_vec())
    }

    async fn cancel_task(&self, task_id: TaskId) -> Result<(), RuntimeError> {
        RuntimeHandle::cancel_task(self, task_id).await
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CoordinatorBuildError {
    #[error("coordinator requires a plan of at least two steps, found {count}")]
    TooFewSteps { count: usize },
    #[error("plan step writes {target}, which is not a writable target of the task")]
    StepTargetNotWritable { target: String },
    #[error("writable target {target} is in no plan step, or in more than one")]
    TargetNotCoveredOnce { target: String },
    #[error("coordinator does not support {kind:?} context {id:?}")]
    UnsupportedContextKind { kind: ContextKind, id: String },
    #[error("coordinator context path {path} is invalid: {source}")]
    InvalidContextPath {
        path: PathBuf,
        #[source]
        source: Box<RepoError>,
    },
}

#[derive(Debug, thiserror::Error)]
enum CoordinatorExecutionError {
    #[error("failed to submit child task: {0}")]
    Submit(#[source] RuntimeError),
    #[error("failed to query child task outcomes: {0}")]
    Query(#[source] RuntimeError),
    #[error("runtime returned {actual} child outcomes; expected {expected}")]
    IncompleteOutcomeSnapshot { expected: usize, actual: usize },
    #[error("coordinator mailbox is unavailable")]
    MailboxUnavailable,
    #[error("coordinator was cancelled")]
    Cancelled,
    #[error("child tasks did not complete successfully: {0:?}")]
    ChildFailures(Vec<(TaskId, TaskState)>),
}

/// Coordinates one child code task per step of the task's execution plan.
pub struct CoordinatorAgent {
    task: Task,
    agent_id: AgentId,
    runtime: Arc<dyn ChildTaskRuntime>,
    sub_tasks: Arc<[Task]>,
    /// The plan's steps; `sub_tasks[i]` runs `steps[i]`.
    steps: Arc<[PlanStep]>,
    /// With it, each step stages its accepted change and the coordinator
    /// proposes them together as its own change (I-012 S3).
    staging: Option<Arc<StagingRegistry>>,
    /// Whether its implementer steps are areas, each led by a Domain Lead
    /// (I-052 S4).
    areas: bool,
    /// Whether it is itself a Domain Lead: its children inherit its
    /// dependencies' staged changes (I-052 S4).
    leads_area: bool,
    /// What its planning left unknown, handed to each step (I-078).
    unknowns: Vec<String>,
}

/// Stops expecting every step's staged change when the coordinator's run
/// ends any way, so a step that finishes later commits to nothing.
struct ExpectedSteps<'a> {
    registry: Option<&'a StagingRegistry>,
    steps: Vec<TaskId>,
}

impl ExpectedSteps<'_> {
    fn expect(&mut self, step: TaskId) {
        if let Some(registry) = self.registry {
            registry.expect(step);
            self.steps.push(step);
        }
    }
}

impl Drop for ExpectedSteps<'_> {
    fn drop(&mut self) {
        if let Some(registry) = self.registry {
            for step in &self.steps {
                registry.forget(*step);
            }
        }
    }
}

impl CoordinatorAgent {
    pub fn new(
        task: Task,
        plan: &ExecutionPlan,
        agent_id: AgentId,
        runtime: RuntimeHandle,
    ) -> Result<Self, CoordinatorBuildError> {
        Self::with_runtime(task, plan, agent_id, Arc::new(runtime))
    }

    pub fn with_runtime(
        task: Task,
        plan: &ExecutionPlan,
        agent_id: AgentId,
        runtime: Arc<dyn ChildTaskRuntime>,
    ) -> Result<Self, CoordinatorBuildError> {
        let sub_tasks = decompose(&task, plan, agent_id)?;
        Ok(Self {
            task,
            agent_id,
            runtime,
            sub_tasks: sub_tasks.into(),
            steps: plan.steps.clone().into(),
            staging: None,
            areas: plan
                .decision
                .reasons
                .iter()
                .any(|reason| matches!(reason, PolicyReason::DomainLeads(_))),
            leads_area: plan.decision.reasons.contains(&PolicyReason::DomainLead),
            unknowns: Vec::new(),
        })
    }

    /// Hand each step `unknowns`, what the policy gateway said it would need
    /// to be sure of when it planned this task (I-078 decision 3).
    pub fn with_unknowns(mut self, unknowns: Vec<String>) -> Self {
        let mut steps = self.sub_tasks.to_vec();
        for step in &mut steps {
            hand_unknowns(&self.task, step, &unknowns);
        }
        self.sub_tasks = steps.into();
        self.unknowns = unknowns;
        self
    }

    /// Have each step stage its accepted change through `registry`, the
    /// one the workflow driver stages through, and propose the current
    /// steps' changes as this coordinator's own once all merged, so the
    /// split task lands in one commit or not at all (I-012 S3).
    pub fn with_staging(mut self, registry: Arc<StagingRegistry>) -> Self {
        self.staging = Some(registry);
        self
    }

    async fn cancel_children(&self, task_ids: &[TaskId]) {
        for task_id in task_ids {
            match self.runtime.cancel_task(*task_id).await {
                Ok(())
                | Err(RuntimeError::TaskAlreadyTerminal { .. })
                | Err(RuntimeError::TaskNotFound(_)) => {}
                Err(error) => {
                    warn!(
                        agent = %self.agent_id,
                        child_task = %task_id,
                        "failed to cancel coordinator child: {error}"
                    );
                }
            }
        }
    }

    /// The re-plan `failed` calls for: the first failure's checks must name
    /// other steps, and every other failure must be one of them. `None`
    /// fails the coordinator as before.
    ///
    /// WHY no re-plan for a cancellation: a human or the deadline stopped
    /// the work, and its checks say nothing about coupling.
    async fn re_plan(
        &self,
        steps: &[PlanStep],
        step_of: &HashMap<TaskId, usize>,
        failed: &[(TaskId, TaskState)],
    ) -> Option<(ReEvaluation, Vec<usize>)> {
        let (first, _) = failed.first()?;
        if failed
            .iter()
            .any(|(_, state)| !matches!(state, TaskState::Failed | TaskState::RetryExhausted))
        {
            return None;
        }
        let checks = match self.runtime.task_checks(*first).await {
            Ok(checks) => checks,
            Err(error) => {
                warn!(agent = %self.agent_id, child_task = %first, "could not read a failed child's checks: {error}");
                return None;
            }
        };
        let named = missed_coupling(&checks, steps, step_of[first]);
        let covered = failed
            .iter()
            .skip(1)
            .all(|(task_id, _)| named.contains(&step_of[task_id]));
        (!named.is_empty() && covered)
            .then(|| (ReEvaluation::join(steps, step_of[first], &named), named))
    }

    async fn execute_inner(
        &self,
        mailbox: &mut Mailbox,
    ) -> Result<AgentOutput, CoordinatorExecutionError> {
        let mut mailbox_rx = mailbox
            .receiver()
            .ok_or(CoordinatorExecutionError::MailboxUnavailable)?;
        // Every child submitted, superseded ones included, so a shutdown or
        // a query covers them all.
        let mut submitted = Vec::with_capacity(self.sub_tasks.len());
        let mut steps = self.steps.to_vec();
        // Each step's token share, by step index.
        let mut budgets: Vec<u64> = self
            .sub_tasks
            .iter()
            .map(|sub_task| sub_task.budget.max_tokens)
            .collect();
        let mut step_of = HashMap::new();
        let mut superseded = HashSet::new();
        let mut re_planned: Option<ReEvaluation> = None;
        // WHY before each submit: a step that finished before it was
        // expected would commit to the project on its own.
        let mut expected = ExpectedSteps {
            registry: self.staging.as_deref(),
            steps: Vec::new(),
        };

        for (step, sub_task) in self.sub_tasks.iter().enumerate() {
            info!(
                agent = %self.agent_id,
                sub_task = %sub_task.id,
                budget = sub_task.budget.max_tokens,
                waits_for = sub_task.dependencies.len(),
                "coordinator submitting child task"
            );
            expected.expect(sub_task.id);
            if let Some(registry) = self.staging.as_deref() {
                if waited_on(&steps, step) {
                    registry.defer(sub_task.id);
                }
                // WHY before submission: the child's plan is compiled when it
                // is dispatched, and must know it leads an area.
                if self.areas
                    && !steps[step]
                        .writes
                        .iter()
                        .all(|target| is_tester_target(target))
                {
                    registry.lead(sub_task.id);
                }
                if self.leads_area {
                    registry.inherit(sub_task.id, self.task.dependencies.clone());
                }
            }
            match self
                .runtime
                .submit_child_task(self.agent_id, sub_task.clone())
                .await
            {
                Ok(task_id) => {
                    submitted.push(task_id);
                    step_of.insert(task_id, step);
                }
                Err(error) => {
                    self.cancel_children(&submitted).await;
                    return Err(CoordinatorExecutionError::Submit(error));
                }
            }
        }

        let mut interval = tokio::time::interval(OUTCOME_RECONCILE_INTERVAL);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let merged = loop {
            tokio::select! {
                message = mailbox_rx.recv() => {
                    match message {
                        Some(MailboxMessage::Shutdown) | None => {
                            self.cancel_children(&submitted).await;
                            return Err(CoordinatorExecutionError::Cancelled);
                        }
                        Some(_) => {}
                    }
                }
                _ = interval.tick() => {
                    let states = match self.runtime.task_states(&submitted).await {
                        Ok(states) => states,
                        Err(error) => {
                            self.cancel_children(&submitted).await;
                            return Err(CoordinatorExecutionError::Query(error));
                        }
                    };
                    if states.len() != submitted.len()
                        || submitted.iter().any(|task_id| !states.contains_key(task_id))
                    {
                        self.cancel_children(&submitted).await;
                        return Err(CoordinatorExecutionError::IncompleteOutcomeSnapshot {
                            expected: submitted.len(),
                            actual: states.len(),
                        });
                    }
                    let live: Vec<TaskId> = submitted
                        .iter()
                        .filter(|task_id| !superseded.contains(*task_id))
                        .copied()
                        .collect();
                    let failed: Vec<_> = live
                        .iter()
                        .filter_map(|task_id| {
                            let state = states[task_id];
                            (state.is_terminal() && state != TaskState::Merged)
                                .then_some((*task_id, state))
                        })
                        .collect();
                    if !failed.is_empty() {
                        let replan = match re_planned {
                            None => self.re_plan(&steps, &step_of, &failed).await,
                            Some(_) => None,
                        };
                        if let Some((re_evaluation, named)) = replan {
                            // Supersede the failed step and the steps it
                            // named; stop the named ones still running.
                            let replaced: Vec<TaskId> = live
                                .iter()
                                .filter(|task_id| {
                                    let step = step_of[*task_id];
                                    named.contains(&step)
                                        || failed.iter().any(|(id, _)| id == *task_id)
                                })
                                .copied()
                                .collect();
                            let running: Vec<TaskId> = replaced
                                .iter()
                                .filter(|task_id| !states[*task_id].is_terminal())
                                .copied()
                                .collect();
                            self.cancel_children(&running).await;
                            // WHY the replaced shares: the joined step does
                            // their work, so it gets their tokens, never more
                            // than the whole task's.
                            let share = replaced
                                .iter()
                                .map(|task_id| budgets[step_of[task_id]])
                                .sum::<u64>()
                                .min(self.task.budget.max_tokens);
                            superseded.extend(replaced);
                            steps.push(re_evaluation.joined.clone());
                            budgets.push(share);
                            let mut joined =
                                child_for(&self.task, &re_evaluation.joined, self.agent_id, share);
                            hand_unknowns(&self.task, &mut joined, &self.unknowns);
                            // WHY the live steps: the joined step still waits
                            // for the earlier steps it did not absorb.
                            joined.dependencies = live
                                .iter()
                                .filter(|task_id| {
                                    re_evaluation.joined.after.contains(&step_of[*task_id])
                                        && !superseded.contains(*task_id)
                                })
                                .copied()
                                .collect();
                            info!(
                                agent = %self.agent_id,
                                task = %self.task.id,
                                sub_task = %joined.id,
                                re_evaluation = %re_evaluation,
                                "plan re-evaluated"
                            );
                            expected.expect(joined.id);
                            match self.runtime.submit_child_task(self.agent_id, joined).await {
                                Ok(task_id) => {
                                    submitted.push(task_id);
                                    step_of.insert(task_id, steps.len() - 1);
                                }
                                Err(error) => {
                                    self.cancel_children(&submitted).await;
                                    return Err(CoordinatorExecutionError::Submit(error));
                                }
                            }
                            re_planned = Some(re_evaluation);
                            continue;
                        }
                        let unfinished: Vec<_> = live
                            .iter()
                            .filter(|task_id| !states[*task_id].is_terminal())
                            .copied()
                            .collect();
                        self.cancel_children(&unfinished).await;
                        return Err(CoordinatorExecutionError::ChildFailures(failed));
                    }
                    if live
                        .iter()
                        .all(|task_id| states[task_id] == TaskState::Merged)
                    {
                        break live;
                    }
                }
            }
        };

        // WHY only the current steps: a superseded step's work is redone by
        // the joined step, so its staged change must not land too.
        let changes: Vec<_> = match &self.staging {
            Some(registry) => merged
                .iter()
                .filter_map(|step| registry.take(*step))
                .flatten()
                .collect(),
            None => Vec::new(),
        };
        let merged = merged.len();
        info!(
            agent = %self.agent_id,
            task = %self.task.id,
            completed = merged,
            staged_files = changes.len(),
            "coordinator reconciled all child outcomes"
        );
        let reasoning = match &re_planned {
            None => format!("Coordinated {merged} child tasks; all merged successfully"),
            Some(re_evaluation) => format!(
                "Coordinated {merged} child tasks; all merged successfully after one re-plan: \
                 {re_evaluation}"
            ),
        };
        Ok(AgentOutput {
            task_id: self.task.id,
            agent_id: self.agent_id,
            changes,
            reasoning,
            token_usage: 0,
            latency_ms: 0,
            model: String::new(),
            snapshot_id: koteli_shared::id::SnapshotId::new(),
            change_checks: None,
            reads: Vec::new(),
            bases: Default::default(),
            coordinated: true,
        })
    }
}

#[async_trait]
impl AgentBehavior for CoordinatorAgent {
    async fn execute(
        &self,
        mailbox: &mut Mailbox,
        _bus: &EventBus,
    ) -> Result<AgentOutput, SystemError> {
        self.execute_inner(mailbox)
            .await
            .map_err(|error| AgentError::SpawnFailed(error.to_string()).into())
    }
}

/// One child task per plan step, after checking that the steps partition
/// the task's writable targets.
fn decompose(
    task: &Task,
    plan: &ExecutionPlan,
    owner: AgentId,
) -> Result<Vec<Task>, CoordinatorBuildError> {
    validate_file_context_refs(task).map_err(|error| match error {
        FileContextError::UnsupportedKind { kind, id } => {
            CoordinatorBuildError::UnsupportedContextKind { kind, id }
        }
        FileContextError::InvalidPath { path, source } => {
            CoordinatorBuildError::InvalidContextPath { path, source }
        }
    })?;

    if plan.steps.len() < 2 {
        return Err(CoordinatorBuildError::TooFewSteps {
            count: plan.steps.len(),
        });
    }
    // INVARIANT: every writable target is in exactly one step, so the
    // children together may write what the task may and nothing more.
    let writable: BTreeSet<String> = task
        .writable_paths()
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect();
    let mut covered = BTreeSet::new();
    for target in plan.steps.iter().flat_map(|step| &step.writes) {
        if !writable.contains(target) {
            return Err(CoordinatorBuildError::StepTargetNotWritable {
                target: target.clone(),
            });
        }
        if !covered.insert(target.clone()) {
            return Err(CoordinatorBuildError::TargetNotCoveredOnce {
                target: target.clone(),
            });
        }
    }
    if let Some(target) = writable.difference(&covered).next() {
        return Err(CoordinatorBuildError::TargetNotCoveredOnce {
            target: target.clone(),
        });
    }
    let weights: Vec<usize> = plan.steps.iter().map(|step| step.writes.len()).collect();
    let shares = split_tokens(task.budget.max_tokens, &weights);
    let mut children: Vec<Task> = plan
        .steps
        .iter()
        .zip(shares)
        .map(|(step, share)| child_for(task, step, owner, share))
        .collect();
    order_children(&mut children, &plan.steps);
    Ok(children)
}

/// Make each child wait for the children of the steps its step waits for,
/// and tell each its place in the chain (I-051 S4b).
///
/// INVARIANT: a step waits only for earlier steps, so every dependency is
/// submitted before the child that names it.
fn order_children(children: &mut [Task], steps: &[PlanStep]) {
    let ids: Vec<TaskId> = children.iter().map(|child| child.id).collect();
    for (index, step) in steps.iter().enumerate() {
        children[index].dependencies = step.after.iter().map(|&earlier| ids[earlier]).collect();
        if step
            .writes
            .iter()
            .all(|target| koteli_core::task_policy::is_tester_target(target))
        {
            // WHY its role first and the task as done: told the task's words
            // first, a real model set out to make the change itself, spent its
            // budget on refused writes, and kept going after its tests passed
            // (seen live on Kilo's free models, 2026-11-25).
            let tests = step.writes.join(", ");
            children[index].description = format!(
                "You are this task's Tester. The earlier steps of this task already made this \
                 change, and the files you read hold it:\n\n{}\n\nWrite {tests} as new \
                 integration tests of that change and of the task's acceptance criteria, using \
                 the crate's public API (`use <crate>::…`). Do not change any other file: the \
                 change is done, and {tests} is the only file you may write. A test should fail \
                 on the code before the change and pass on it. Once {tests} is written and \
                 check_change passes, stop and report the tests you wrote.",
                children[index].description
            );
            // WHY numbered here: the name is how the runtime ties a passing
            // test to the criterion it proves (I-070), and the worker's
            // context lists the criteria unnumbered.
            let criteria = &children[index].brief.acceptance_criteria;
            if !criteria.is_empty() {
                let numbered: Vec<String> = criteria
                    .iter()
                    .enumerate()
                    .map(|(at, criterion)| format!("{}. {criterion}", at + 1))
                    .collect();
                let naming = format!(
                    "\n\nName each test of an acceptance criterion `{}<what it checks>`, with the \
                     criterion's number below; a test named so is how koteli knows it proves \
                     that criterion:\n{}",
                    // INVARIANT: the form `koteli_core::claims::test_prefix` reads.
                    "criterion_<n>_",
                    numbered.join("\n")
                );
                children[index].description.push_str(&naming);
            }
            continue;
        }
        // WHY every step: each child carries the whole task's words, and a
        // real model set out to change its siblings' files too, spending its
        // budget on refused writes (seen live on Kilo, 2026-11-25).
        let others: Vec<&str> = steps
            .iter()
            .enumerate()
            .filter(|(other, _)| *other != index)
            .flat_map(|(_, other)| other.writes.iter().map(String::as_str))
            .collect();
        if !others.is_empty() {
            children[index].description.push_str(&format!(
                "\n\nThis step changes only {}; other steps of this task change {}, so leave \
                 them as they are.",
                step.writes.join(", "),
                others.join(", ")
            ));
        }
        if !step.after.is_empty() {
            let earlier: Vec<&str> = step
                .after
                .iter()
                .flat_map(|&earlier| steps[earlier].writes.iter().map(String::as_str))
                .collect();
            children[index].description.push_str(&format!(
                "\n\nEarlier steps of this task already changed {}; the files you read hold \
                 their changes.",
                earlier.join(", ")
            ));
        }
        let later: Vec<&str> = steps
            .iter()
            .filter(|other| other.after.contains(&index))
            .flat_map(|other| other.writes.iter().map(String::as_str))
            .collect();
        if !later.is_empty() {
            children[index].description.push_str(&format!(
                "\n\nLater steps of this task change {} to use what you change: do not edit \
                 them. Your compile and test checks run as information only, so a failure in \
                 those files is expected; the whole task is checked together before it lands.",
                later.join(", ")
            ));
        }
    }
}

/// Whether some step waits for `steps[index]`: its hard checks are then
/// deferred to the coordinator's combined validation (I-051 S4b).
pub(crate) fn waited_on(steps: &[PlanStep], index: usize) -> bool {
    steps.iter().any(|step| step.after.contains(&index))
}

/// The child task that runs `step` of `task`'s plan with `max_tokens` of
/// its budget: its targets writable, the task's read-only context shared,
/// and everything else inherited.
/// The child task that changes `step`'s targets of `task` for `owner`.
pub(crate) fn child_for(task: &Task, step: &PlanStep, owner: AgentId, max_tokens: u64) -> Task {
    let mut context_refs: Vec<ContextRef> = step
        .writes
        .iter()
        .map(|target| ContextRef {
            kind: ContextKind::File,
            id: target.clone(),
            scope: Scope::ReadWrite,
        })
        .collect();
    context_refs.extend(
        task.context_refs
            .iter()
            .filter(|context| context.scope == Scope::ReadOnly)
            .cloned(),
    );
    Task {
        id: TaskId::new(),
        description: format!("{} — {}", task.description, step.writes.join(", ")),
        kind: task.kind.clone(),
        state: TaskState::Pending,
        priority: task.priority,
        dependencies: Vec::new(),
        owner: Some(owner),
        context_refs,
        budget: TaskBudget {
            max_tokens,
            ..task.budget.clone()
        },
        created_at: task.created_at,
        deadline: task.deadline,
        agent_profile: task.agent_profile.clone(),
        model: task.model.clone(),
        model_profile: task.model_profile.clone(),
        tool_permissions: task.tool_permissions,
        retry_feedback: task.retry_feedback.clone(),
        brief: koteli_shared::task::TaskBrief {
            // WHY rebuilt: a child is handed by this task, carrying on the
            // unknowns this task was handed (I-078 decision 3).
            handoff: Handoff::from_parent(task, None, &[], Vec::new()),
            ..task.brief.clone()
        },
        session: task.session.clone(),
        parent: None,
        resumes: None,
    }
}

/// Hand `child` what `parent`'s planning left unknown, after what `parent`
/// was itself handed (I-078 decision 3).
fn hand_unknowns(parent: &Task, child: &mut Task, unknowns: &[String]) {
    if !unknowns.is_empty() {
        child.brief.handoff = Handoff::from_parent(parent, None, unknowns, Vec::new());
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use chrono::Utc;
    use koteli_core::agent::AgentBehavior;
    use koteli_core::execution_plan::PlanStep;
    use koteli_core::task_policy::Coupling;
    use koteli_shared::message::Message;
    use koteli_shared::task::{TaskBudget, ToolPermissions};

    use super::*;

    struct FakeChildRuntime {
        submitted: Mutex<Vec<Task>>,
        cancelled: Mutex<Vec<TaskId>>,
        states: Vec<TaskState>,
        fail_submission_at: Option<usize>,
        query_error: bool,
        incomplete_query: bool,
        /// When set, each child's states by poll, keyed by its sorted
        /// writable targets; a child it does not name keeps running.
        scripted: HashMap<Vec<String>, Vec<TaskState>>,
        /// Each child's recorded checks, keyed like `scripted`.
        checks: HashMap<Vec<String>, Vec<ValidationResult>>,
        polls: Mutex<usize>,
        /// When set, an expected child stages one change per target whose
        /// content names the child's targets, as the workflow would.
        staging: Option<Arc<StagingRegistry>>,
    }

    impl FakeChildRuntime {
        fn new(terminal_state: TaskState) -> Self {
            Self {
                submitted: Mutex::new(Vec::new()),
                cancelled: Mutex::new(Vec::new()),
                states: vec![terminal_state],
                fail_submission_at: None,
                query_error: false,
                incomplete_query: false,
                scripted: HashMap::new(),
                checks: HashMap::new(),
                polls: Mutex::new(0),
                staging: None,
            }
        }

        /// Children whose states follow `script` by poll and whose checks
        /// are `checks`, both keyed by targets.
        fn scripted(
            script: &[(&[&str], &[TaskState])],
            checks: &[(&[&str], Vec<ValidationResult>)],
        ) -> Self {
            let key = |targets: &[&str]| targets.iter().map(|t| (*t).to_owned()).collect();
            Self {
                scripted: script
                    .iter()
                    .map(|(targets, states)| (key(targets), states.to_vec()))
                    .collect(),
                checks: checks
                    .iter()
                    .map(|(targets, checks)| (key(targets), checks.clone()))
                    .collect(),
                ..Self::new(TaskState::Running)
            }
        }

        fn targets_of(&self, task_id: TaskId) -> Vec<String> {
            let submitted = self.submitted.lock().unwrap();
            let task = submitted.iter().find(|task| task.id == task_id).unwrap();
            let mut targets: Vec<String> = task
                .context_refs
                .iter()
                .filter(|context| context.scope == Scope::ReadWrite)
                .map(|context| context.id.clone())
                .collect();
            targets.sort();
            targets
        }

        fn submitted_targets(&self) -> Vec<Vec<String>> {
            let ids: Vec<TaskId> = self
                .submitted
                .lock()
                .unwrap()
                .iter()
                .map(|t| t.id)
                .collect();
            ids.into_iter().map(|id| self.targets_of(id)).collect()
        }

        fn with_states(states: Vec<TaskState>) -> Self {
            Self {
                states,
                ..Self::new(TaskState::Running)
            }
        }

        fn failing_submission_at(index: usize) -> Self {
            Self {
                fail_submission_at: Some(index),
                ..Self::new(TaskState::Running)
            }
        }

        fn failing_queries() -> Self {
            Self {
                query_error: true,
                ..Self::new(TaskState::Running)
            }
        }

        fn with_incomplete_query() -> Self {
            Self {
                incomplete_query: true,
                ..Self::new(TaskState::Running)
            }
        }
    }

    #[async_trait]
    impl ChildTaskRuntime for FakeChildRuntime {
        async fn submit_child_task(
            &self,
            parent_agent: AgentId,
            task: Task,
        ) -> Result<TaskId, RuntimeError> {
            assert_eq!(task.owner, Some(parent_agent));
            let submitted_count = self.submitted.lock().unwrap().len();
            if self.fail_submission_at == Some(submitted_count) {
                return Err(RuntimeError::Invariant(
                    "scripted child submission failure".into(),
                ));
            }
            let task_id = task.id;
            if let Some(registry) = &self.staging {
                assert!(
                    registry.expects(task_id),
                    "a step is expected before it is submitted"
                );
                let mut targets: Vec<String> = task
                    .writable_paths()
                    .iter()
                    .map(|path| path.to_string_lossy().into_owned())
                    .collect();
                targets.sort();
                let content = format!("step {}", targets.join("+")).into_bytes();
                registry.stage(
                    task_id,
                    targets
                        .iter()
                        .map(|path| koteli_shared::event::FileChange {
                            path: path.clone(),
                            old_hash: None,
                            new_content: content.clone(),
                            change_type: koteli_shared::event::ChangeType::Create,
                        })
                        .collect(),
                );
            }
            self.submitted.lock().unwrap().push(task);
            Ok(task_id)
        }

        async fn task_states(
            &self,
            task_ids: &[TaskId],
        ) -> Result<HashMap<TaskId, TaskState>, RuntimeError> {
            if self.query_error {
                return Err(RuntimeError::Invariant(
                    "scripted child outcome query failure".into(),
                ));
            }
            if !self.scripted.is_empty() {
                let poll = {
                    let mut polls = self.polls.lock().unwrap();
                    *polls += 1;
                    *polls - 1
                };
                return Ok(task_ids
                    .iter()
                    .map(|task_id| {
                        let state = self
                            .scripted
                            .get(&self.targets_of(*task_id))
                            .map_or(TaskState::Running, |states| {
                                states[poll.min(states.len() - 1)]
                            });
                        (*task_id, state)
                    })
                    .collect());
            }
            let take = task_ids
                .len()
                .saturating_sub(usize::from(self.incomplete_query));
            Ok(task_ids
                .iter()
                .take(take)
                .enumerate()
                .map(|(index, task_id)| {
                    let state = self
                        .states
                        .get(index)
                        .or_else(|| self.states.last())
                        .copied()
                        .unwrap_or(TaskState::Running);
                    (*task_id, state)
                })
                .collect())
        }

        async fn task_checks(
            &self,
            task_id: TaskId,
        ) -> Result<Vec<ValidationResult>, RuntimeError> {
            Ok(self
                .checks
                .get(&self.targets_of(task_id))
                .cloned()
                .unwrap_or_default())
        }

        async fn cancel_task(&self, task_id: TaskId) -> Result<(), RuntimeError> {
            self.cancelled.lock().unwrap().push(task_id);
            Ok(())
        }
    }

    fn type_check_failed(message: &str) -> Vec<ValidationResult> {
        vec![
            ValidationResult::passed("UTF-8", true),
            ValidationResult::failed("TypeCheck", true, message),
        ]
    }

    fn targets(groups: &[&[&str]]) -> Vec<Vec<String>> {
        groups
            .iter()
            .map(|group| group.iter().map(|target| (*target).to_owned()).collect())
            .collect()
    }

    async fn run(
        runtime: Arc<FakeChildRuntime>,
        task: Task,
        plan: &ExecutionPlan,
    ) -> Result<AgentOutput, CoordinatorExecutionError> {
        let coordinator =
            CoordinatorAgent::with_runtime(task, plan, AgentId::new(), runtime).unwrap();
        let mut mailbox = Mailbox::new(AgentId::new());
        coordinator.execute_inner(&mut mailbox).await
    }

    /// Runs `plan` with staging on; the proposed changes by path and
    /// content, and the registry to inspect afterwards.
    async fn run_staged(
        mut runtime: FakeChildRuntime,
        task: Task,
        plan: &ExecutionPlan,
    ) -> (
        Result<Vec<(String, String)>, CoordinatorExecutionError>,
        Arc<FakeChildRuntime>,
        Arc<StagingRegistry>,
    ) {
        let registry = Arc::new(StagingRegistry::default());
        runtime.staging = Some(registry.clone());
        let runtime = Arc::new(runtime);
        let coordinator =
            CoordinatorAgent::with_runtime(task, plan, AgentId::new(), runtime.clone())
                .unwrap()
                .with_staging(registry.clone());
        let output = coordinator
            .execute_inner(&mut Mailbox::new(AgentId::new()))
            .await
            .map(|output| {
                let mut changes: Vec<_> = output
                    .changes
                    .into_iter()
                    .map(|change| (change.path, String::from_utf8(change.new_content).unwrap()))
                    .collect();
                changes.sort();
                changes
            });
        (output, runtime, registry)
    }

    #[test]
    fn each_step_is_handed_the_unknowns_after_what_its_coordinator_was_handed() {
        let task = multi_file_task();
        let coordinator = CoordinatorAgent::with_runtime(
            task.clone(),
            &per_file_plan(&task),
            AgentId::new(),
            Arc::new(FakeChildRuntime::new(TaskState::Merged)),
        )
        .unwrap();
        assert!(
            coordinator
                .sub_tasks
                .iter()
                .all(|step| step.brief.handoff.is_none()),
            "nothing to hand"
        );

        let coordinator = coordinator.with_unknowns(vec!["whether b.rs is public API".into()]);
        for step in coordinator.sub_tasks.iter() {
            let handoff = step.brief.handoff.as_ref().expect("handed");
            assert_eq!(handoff.from, task.id);
            assert_eq!(handoff.unknowns, ["whether b.rs is public API"]);
            assert_eq!(
                handoff.intent, None,
                "its description starts with the task's"
            );
            assert_eq!(
                step.brief.acceptance_criteria,
                task.brief.acceptance_criteria
            );
        }

        // A Domain Lead's step carries on what the lead was handed.
        let lead = coordinator.sub_tasks[0].clone();
        let step = child_for(
            &lead,
            &PlanStep {
                writes: vec!["src/a.rs".into()],
                after: Vec::new(),
            },
            AgentId::new(),
            1_000,
        );
        let handoff = step.brief.handoff.expect("carried on");
        assert_eq!(handoff.from, lead.id);
        assert_eq!(handoff.unknowns, ["whether b.rs is public API"]);
    }

    #[tokio::test]
    async fn a_coordinator_proposes_every_staged_step_as_its_own_change() {
        let task = multi_file_task();
        let (output, runtime, registry) = run_staged(
            FakeChildRuntime::new(TaskState::Merged),
            task.clone(),
            &per_file_plan(&task),
        )
        .await;

        assert_eq!(
            output.unwrap(),
            vec![
                ("src/a.rs".to_owned(), "step src/a.rs".to_owned()),
                ("src/b.rs".to_owned(), "step src/b.rs".to_owned()),
            ]
        );
        for step in runtime.submitted.lock().unwrap().iter() {
            assert!(!registry.expects(step.id));
        }
    }

    #[tokio::test]
    async fn a_failed_step_leaves_nothing_staged_or_expected() {
        let task = multi_file_task();
        let (output, runtime, registry) = run_staged(
            FakeChildRuntime::with_states(vec![TaskState::Merged, TaskState::RetryExhausted]),
            task.clone(),
            &per_file_plan(&task),
        )
        .await;

        assert!(matches!(
            output,
            Err(CoordinatorExecutionError::ChildFailures(_))
        ));
        for step in runtime.submitted.lock().unwrap().iter() {
            assert!(!registry.expects(step.id), "a later finish must not stage");
            assert!(
                registry.take(step.id).is_none(),
                "the merged step's change was dropped"
            );
        }
    }

    #[tokio::test]
    async fn a_superseded_steps_change_is_not_proposed_after_a_re_plan() {
        let failing = type_check_failed(" --> src/b.rs:3:5");
        let runtime = FakeChildRuntime::scripted(
            &[
                (&["src/a.rs"], &[TaskState::Failed]),
                (&["src/b.rs"], &[TaskState::Merged]),
                (&["src/a.rs", "src/b.rs"], &[TaskState::Merged]),
            ],
            &[(&["src/a.rs"], failing)],
        );
        let task = multi_file_task();

        let (output, _, _) = run_staged(runtime, task.clone(), &per_file_plan(&task)).await;

        assert_eq!(
            output.unwrap(),
            vec![
                ("src/a.rs".to_owned(), "step src/a.rs+src/b.rs".to_owned()),
                ("src/b.rs".to_owned(), "step src/a.rs+src/b.rs".to_owned()),
            ],
            "only the joined step's change, not the superseded src/b.rs step's"
        );
    }

    #[tokio::test]
    async fn without_staging_a_coordinator_proposes_no_change() {
        let task = multi_file_task();
        let output = run(
            Arc::new(FakeChildRuntime::new(TaskState::Merged)),
            task.clone(),
            &per_file_plan(&task),
        )
        .await
        .unwrap();

        assert!(output.changes.is_empty());
    }

    #[tokio::test]
    async fn a_failure_naming_a_sibling_joins_them_once_and_the_other_step_runs_on() {
        use TaskState::{Merged, Running};
        let runtime = Arc::new(FakeChildRuntime::scripted(
            &[
                (&["src/a.rs"], &[TaskState::Failed]),
                (&["src/b.rs"], &[Running]),
                (&["src/c.rs"], &[Running, Running, Merged]),
                (&["src/a.rs", "src/b.rs"], &[Merged]),
            ],
            &[(
                &["src/a.rs"],
                type_check_failed("error[E0425]: cannot find function `old`\n --> src/b.rs:3:5"),
            )],
        ));
        let task = three_file_task();
        let plan = plan_of(&task, &[&["src/a.rs"], &["src/b.rs"], &["src/c.rs"]]);

        let output = run(runtime.clone(), task, &plan).await.unwrap();

        assert_eq!(
            runtime.submitted_targets(),
            targets(&[
                &["src/a.rs"],
                &["src/b.rs"],
                &["src/c.rs"],
                &["src/a.rs", "src/b.rs"]
            ])
        );
        let submitted = runtime.submitted.lock().unwrap().clone();
        let joined = submitted.last().unwrap();
        assert!(
            joined
                .context_refs
                .iter()
                .any(|context| context.id == "Cargo.toml" && context.scope == Scope::ReadOnly),
            "the joined child shares the parent's read-only context"
        );
        assert_eq!(joined.agent_profile.as_deref(), Some("build"));
        assert_eq!(
            *runtime.cancelled.lock().unwrap(),
            [submitted[1].id],
            "only the named, unfinished sibling is stopped"
        );
        assert!(
            output.reasoning.ends_with(
                "after one re-plan: [src/a.rs] failed naming src/b.rs; joined [src/a.rs, src/b.rs]"
            ),
            "{}",
            output.reasoning
        );
    }

    #[tokio::test]
    async fn a_joined_step_that_fails_again_fails_the_coordinator() {
        let failing = type_check_failed(" --> src/b.rs:3:5");
        let runtime = Arc::new(FakeChildRuntime::scripted(
            &[
                (&["src/a.rs"], &[TaskState::Failed]),
                (&["src/b.rs"], &[TaskState::Merged]),
                (&["src/a.rs", "src/b.rs"], &[TaskState::Failed]),
            ],
            &[
                (&["src/a.rs"], failing.clone()),
                (&["src/a.rs", "src/b.rs"], failing),
            ],
        ));
        let task = multi_file_task();

        let error = run(runtime.clone(), task.clone(), &per_file_plan(&task))
            .await
            .unwrap_err();

        let submitted = runtime.submitted.lock().unwrap().clone();
        assert_eq!(submitted.len(), 3, "re-planned once, never twice");
        assert!(
            matches!(&error, CoordinatorExecutionError::ChildFailures(failed)
                if failed == &[(submitted[2].id, TaskState::Failed)]),
            "{error:?}"
        );
    }

    #[tokio::test]
    async fn a_failure_naming_no_sibling_fails_the_coordinator_as_before() {
        let runtime = Arc::new(FakeChildRuntime::scripted(
            &[
                (&["src/a.rs"], &[TaskState::RetryExhausted]),
                (&["src/b.rs"], &[TaskState::Running]),
            ],
            &[(&["src/a.rs"], type_check_failed(" --> src/a.rs:1:1"))],
        ));
        let task = multi_file_task();

        let error = run(runtime.clone(), task.clone(), &per_file_plan(&task))
            .await
            .unwrap_err();

        assert!(matches!(error, CoordinatorExecutionError::ChildFailures(_)));
        let submitted = runtime.submitted.lock().unwrap().clone();
        assert_eq!(submitted.len(), 2);
        assert_eq!(*runtime.cancelled.lock().unwrap(), [submitted[1].id]);
    }

    fn multi_file_task() -> Task {
        Task {
            id: TaskId::new(),
            description: "update both modules".into(),
            kind: "implement".into(),
            state: TaskState::Running,
            priority: 3,
            dependencies: Vec::new(),
            owner: None,
            context_refs: vec![
                ContextRef {
                    kind: ContextKind::File,
                    id: "src/a.rs".into(),
                    scope: Scope::ReadWrite,
                },
                ContextRef {
                    kind: ContextKind::File,
                    id: "src/b.rs".into(),
                    scope: Scope::ReadWrite,
                },
                ContextRef {
                    kind: ContextKind::File,
                    id: "Cargo.toml".into(),
                    scope: Scope::ReadOnly,
                },
            ],
            budget: TaskBudget::default(),
            created_at: Utc::now(),
            deadline: None,
            agent_profile: Some("build".into()),
            model: None,
            model_profile: None,
            tool_permissions: ToolPermissions {
                read: true,
                write: true,
                bash: false,
                web: true,
            },
            // WHY none: a task with retry feedback runs on one worker
            // (`PolicyReason::IntegrationRetry`), never on a coordinator.
            retry_feedback: Vec::new(),
            brief: koteli_shared::task::TaskBrief {
                acceptance_criteria: vec!["both files compile".into()],
                constraints: vec!["no new dependency".into()],
                risk: koteli_shared::task::RiskAssessment::from_factors(vec![
                    koteli_shared::task::RiskFactor::BuildOrRelease("Cargo.toml".into()),
                ]),
                handoff: None,
            },
            session: None,
            parent: None,
            resumes: None,
        }
    }

    /// The plan the policy compiles when nothing is known about coupling:
    /// one step per writable target.
    fn per_file_plan(task: &Task) -> ExecutionPlan {
        koteli_core::execution_plan::compile(task, &Coupling::unknown())
    }

    fn plan_of(task: &Task, steps: &[&[&str]]) -> ExecutionPlan {
        ExecutionPlan {
            steps: steps
                .iter()
                .map(|writes| PlanStep {
                    writes: writes.iter().map(|target| (*target).to_owned()).collect(),
                    after: Vec::new(),
                })
                .collect(),
            ..per_file_plan(task)
        }
    }

    fn three_file_task() -> Task {
        let mut task = multi_file_task();
        task.context_refs.push(ContextRef {
            kind: ContextKind::File,
            id: "src/c.rs".into(),
            scope: Scope::ReadWrite,
        });
        task
    }

    #[tokio::test]
    async fn each_plan_step_becomes_one_child_with_all_its_targets() {
        let runtime = Arc::new(FakeChildRuntime::new(TaskState::Merged));
        let task = three_file_task();
        let plan = plan_of(&task, &[&["src/a.rs", "src/c.rs"], &["src/b.rs"]]);
        let agent_id = AgentId::new();
        let agent = CoordinatorAgent::with_runtime(task, &plan, agent_id, runtime.clone()).unwrap();
        let mut mailbox = Mailbox::new(agent_id);

        agent.execute(&mut mailbox, &EventBus::new()).await.unwrap();

        let submitted = runtime.submitted.lock().unwrap();
        let writes: Vec<Vec<PathBuf>> = submitted.iter().map(Task::writable_paths).collect();
        assert_eq!(
            writes,
            vec![
                vec![PathBuf::from("src/a.rs"), PathBuf::from("src/c.rs")],
                vec![PathBuf::from("src/b.rs")],
            ]
        );
        assert!(submitted[0].description.contains("— src/a.rs, src/c.rs"));
        assert!(
            submitted[0].description.contains(
                "This step changes only src/a.rs, src/c.rs; other steps of this task change \
                 src/b.rs, so leave them as they are."
            ),
            "{}",
            submitted[0].description
        );
        assert!(
            submitted[0]
                .target_paths()
                .contains(&PathBuf::from("Cargo.toml"))
        );
    }

    #[tokio::test]
    async fn an_ordered_step_waits_for_its_earlier_steps_which_defer_their_checks() {
        let runtime = Arc::new(FakeChildRuntime::new(TaskState::Running));
        let task = multi_file_task();
        let mut plan = plan_of(&task, &[&["src/b.rs"], &["src/a.rs"]]);
        plan.steps[1].after = vec![0];
        let registry = Arc::new(StagingRegistry::default());
        let agent_id = AgentId::new();
        let agent = CoordinatorAgent::with_runtime(task, &plan, agent_id, runtime.clone())
            .unwrap()
            .with_staging(registry.clone());
        let mut mailbox = Mailbox::new(agent_id);

        let bus = EventBus::new();
        let deferred: Vec<bool> = {
            let execution = agent.execute(&mut mailbox, &bus);
            tokio::pin!(execution);
            // The children stay running, so the coordinator is still
            // waiting on them when the registry is read.
            let _ = tokio::time::timeout(Duration::from_millis(50), &mut execution).await;
            let submitted = runtime.submitted.lock().unwrap().clone();
            submitted
                .iter()
                .map(|child| registry.defers(child.id))
                .collect()
        };

        let submitted = runtime.submitted.lock().unwrap().clone();
        assert_eq!(submitted[0].dependencies, Vec::<TaskId>::new());
        assert_eq!(submitted[1].dependencies, vec![submitted[0].id]);
        assert!(
            submitted[0]
                .description
                .contains("Later steps of this task change src/a.rs to use what you change"),
            "{}",
            submitted[0].description
        );
        assert!(
            submitted[1]
                .description
                .contains("Earlier steps of this task already changed src/b.rs"),
            "{}",
            submitted[1].description
        );
        assert_eq!(
            deferred,
            vec![true, false],
            "only the waited-on step defers"
        );
    }

    #[test]
    fn the_tester_step_is_told_it_is_the_tester_and_what_it_writes() {
        let task = multi_file_task();
        let steps = vec![
            PlanStep {
                writes: vec!["src/a.rs".into()],
                after: Vec::new(),
            },
            PlanStep {
                writes: vec!["tests/koteli_01a2b3c4.rs".into()],
                after: vec![0],
            },
        ];
        let mut children: Vec<Task> = steps
            .iter()
            .map(|step| child_for(&task, step, AgentId::new(), 1_000))
            .collect();

        order_children(&mut children, &steps);

        assert!(
            children[1]
                .description
                .starts_with("You are this task's Tester. The earlier steps of this task already made this change"),
            "{}",
            children[1].description
        );
        assert!(!children[0].description.contains("Tester"));
        let tester = &children[1].description;
        assert!(
            tester.contains("Write tests/koteli_01a2b3c4.rs as new integration tests"),
            "{tester}"
        );
        assert!(
            tester
                .contains("Once tests/koteli_01a2b3c4.rs is written and check_change passes, stop"),
            "{tester}"
        );
        assert!(
            tester.contains(&task.description),
            "the change it tests: {tester}"
        );
        let mut without = task.clone();
        without.brief.acceptance_criteria.clear();
        let mut plain: Vec<Task> = steps
            .iter()
            .map(|step| child_for(&without, step, AgentId::new(), 1_000))
            .collect();
        order_children(&mut plain, &steps);
        assert!(
            !plain[1].description.contains("criterion_"),
            "no criteria, no naming: {}",
            plain[1].description
        );

        let mut with_criteria = task.clone();
        with_criteria.brief.acceptance_criteria =
            vec!["empty input is an error".into(), "output is sorted".into()];
        let mut children: Vec<Task> = steps
            .iter()
            .map(|step| child_for(&with_criteria, step, AgentId::new(), 1_000))
            .collect();
        order_children(&mut children, &steps);
        assert!(
            children[1].description.ends_with(
                "Name each test of an acceptance criterion `criterion_<n>_<what it checks>`, \
                 with the criterion's number below; a test named so is how koteli knows it \
                 proves that criterion:\n1. empty input is an error\n2. output is sorted"
            ),
            "{}",
            children[1].description
        );
        assert!(!children[0].description.contains("criterion_"));
    }

    type ExpectedError = fn(&CoordinatorBuildError) -> bool;

    #[test]
    fn a_plan_that_does_not_partition_the_targets_is_refused() {
        let task = three_file_task();
        let cases: [(&[&[&str]], ExpectedError); 4] = [
            (&[&["src/a.rs", "src/b.rs", "src/c.rs"]], |error| {
                matches!(error, CoordinatorBuildError::TooFewSteps { count: 1 })
            }),
            (
                &[&["src/a.rs", "src/b.rs"], &["src/c.rs", "src/x.rs"]],
                |error| matches!(error, CoordinatorBuildError::StepTargetNotWritable { target } if target == "src/x.rs"),
            ),
            (
                &[&["src/a.rs", "src/b.rs"], &["src/b.rs", "src/c.rs"]],
                |error| matches!(error, CoordinatorBuildError::TargetNotCoveredOnce { target } if target == "src/b.rs"),
            ),
            (
                &[&["src/a.rs"], &["src/b.rs"]],
                |error| matches!(error, CoordinatorBuildError::TargetNotCoveredOnce { target } if target == "src/c.rs"),
            ),
        ];
        for (steps, expected) in cases {
            let runtime = Arc::new(FakeChildRuntime::new(TaskState::Merged));
            let plan = plan_of(&task, steps);
            match CoordinatorAgent::with_runtime(task.clone(), &plan, AgentId::new(), runtime) {
                Ok(_) => panic!("plan {steps:?} unexpectedly built a coordinator"),
                Err(error) => assert!(expected(&error), "{steps:?}: {error}"),
            }
        }
    }

    #[tokio::test]
    async fn completion_uses_runtime_snapshot_without_observation_events() {
        let runtime = Arc::new(FakeChildRuntime::new(TaskState::Merged));
        let agent_id = AgentId::new();
        let agent = CoordinatorAgent::with_runtime(
            multi_file_task(),
            &per_file_plan(&multi_file_task()),
            agent_id,
            runtime.clone(),
        )
        .unwrap();
        let mut mailbox = Mailbox::new(agent_id);

        let output = agent.execute(&mut mailbox, &EventBus::new()).await.unwrap();

        assert!(output.reasoning.contains("all merged successfully"));
        assert_eq!(runtime.submitted.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn decomposition_preserves_shared_context_budget_profile_and_permissions() {
        let runtime = Arc::new(FakeChildRuntime::new(TaskState::Merged));
        let task = multi_file_task();
        let expected_budget = task.budget.clone();
        let expected_permissions = task.tool_permissions;
        let expected_brief = task.brief.clone();
        let agent_id = AgentId::new();
        let agent = CoordinatorAgent::with_runtime(
            task.clone(),
            &per_file_plan(&task),
            agent_id,
            runtime.clone(),
        )
        .unwrap();
        let mut mailbox = Mailbox::new(agent_id);

        agent.execute(&mut mailbox, &EventBus::new()).await.unwrap();

        let submitted = runtime.submitted.lock().unwrap();
        for child in submitted.iter() {
            assert_eq!(child.writable_paths().len(), 1);
            assert!(child.target_paths().contains(&PathBuf::from("Cargo.toml")));
            assert_eq!(
                child.budget.max_duration_secs,
                expected_budget.max_duration_secs
            );
            assert_eq!(child.budget.max_retries, expected_budget.max_retries);
            assert_eq!(child.agent_profile.as_deref(), Some("build"));
            assert_eq!(child.tool_permissions, expected_permissions);
            // A child keeps its parent's, more conservative, risk.
            assert_eq!(child.brief, expected_brief);
        }
        assert_eq!(
            submitted
                .iter()
                .map(|child| child.budget.max_tokens)
                .sum::<u64>(),
            expected_budget.max_tokens,
            "the children share the parent's tokens instead of each copying them"
        );
    }

    #[tokio::test]
    async fn steps_share_the_budget_by_targets_and_a_joined_step_takes_the_replaced_shares() {
        let mut task = three_file_task();
        task.context_refs.push(ContextRef {
            kind: ContextKind::File,
            id: "src/d.rs".into(),
            scope: Scope::ReadWrite,
        });
        task.budget.max_tokens = 200_000;
        let runtime = Arc::new(FakeChildRuntime::scripted(
            &[
                (&["src/a.rs"], &[TaskState::Failed]),
                (&["src/b.rs"], &[TaskState::Running]),
                (&["src/c.rs", "src/d.rs"], &[TaskState::Merged]),
                (&["src/a.rs", "src/b.rs"], &[TaskState::Merged]),
            ],
            &[(&["src/a.rs"], type_check_failed(" --> src/b.rs:3:5"))],
        ));
        let plan = plan_of(
            &task,
            &[&["src/a.rs"], &["src/b.rs"], &["src/c.rs", "src/d.rs"]],
        );

        run(runtime.clone(), task, &plan).await.unwrap();

        let budgets: Vec<u64> = runtime
            .submitted
            .lock()
            .unwrap()
            .iter()
            .map(|child| child.budget.max_tokens)
            .collect();
        assert_eq!(budgets, [50_000, 50_000, 100_000, 100_000]);
    }

    #[tokio::test]
    async fn child_failure_fails_coordinator() {
        let runtime = Arc::new(FakeChildRuntime::new(TaskState::RetryExhausted));
        let agent_id = AgentId::new();
        let agent = CoordinatorAgent::with_runtime(
            multi_file_task(),
            &per_file_plan(&multi_file_task()),
            agent_id,
            runtime,
        )
        .unwrap();
        let mut mailbox = Mailbox::new(agent_id);

        let error = agent
            .execute(&mut mailbox, &EventBus::new())
            .await
            .unwrap_err();

        assert!(error.to_string().contains("did not complete successfully"));
        assert!(error.to_string().contains("RetryExhausted"));
    }

    #[tokio::test]
    async fn child_failure_cancels_unfinished_siblings() {
        let runtime = Arc::new(FakeChildRuntime::with_states(vec![
            TaskState::Failed,
            TaskState::Running,
        ]));
        let agent_id = AgentId::new();
        let agent = CoordinatorAgent::with_runtime(
            multi_file_task(),
            &per_file_plan(&multi_file_task()),
            agent_id,
            runtime.clone(),
        )
        .unwrap();
        let mut mailbox = Mailbox::new(agent_id);

        let error = agent
            .execute(&mut mailbox, &EventBus::new())
            .await
            .unwrap_err();

        assert!(error.to_string().contains("Failed"));
        assert_eq!(runtime.cancelled.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn partial_submission_failure_cancels_submitted_children() {
        let runtime = Arc::new(FakeChildRuntime::failing_submission_at(1));
        let agent_id = AgentId::new();
        let agent = CoordinatorAgent::with_runtime(
            multi_file_task(),
            &per_file_plan(&multi_file_task()),
            agent_id,
            runtime.clone(),
        )
        .unwrap();
        let mut mailbox = Mailbox::new(agent_id);

        let error = agent
            .execute(&mut mailbox, &EventBus::new())
            .await
            .unwrap_err();

        assert!(error.to_string().contains("failed to submit child task"));
        assert_eq!(runtime.submitted.lock().unwrap().len(), 1);
        assert_eq!(runtime.cancelled.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn outcome_query_failure_cancels_submitted_children() {
        let runtime = Arc::new(FakeChildRuntime::failing_queries());
        let agent_id = AgentId::new();
        let agent = CoordinatorAgent::with_runtime(
            multi_file_task(),
            &per_file_plan(&multi_file_task()),
            agent_id,
            runtime.clone(),
        )
        .unwrap();
        let mut mailbox = Mailbox::new(agent_id);

        let error = agent
            .execute(&mut mailbox, &EventBus::new())
            .await
            .unwrap_err();

        assert!(
            error
                .to_string()
                .contains("failed to query child task outcomes")
        );
        assert_eq!(runtime.cancelled.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn incomplete_outcome_query_cannot_report_false_completion() {
        let runtime = Arc::new(FakeChildRuntime::with_incomplete_query());
        let agent_id = AgentId::new();
        let agent = CoordinatorAgent::with_runtime(
            multi_file_task(),
            &per_file_plan(&multi_file_task()),
            agent_id,
            runtime.clone(),
        )
        .unwrap();
        let mut mailbox = Mailbox::new(agent_id);

        let error = agent
            .execute(&mut mailbox, &EventBus::new())
            .await
            .unwrap_err();

        assert!(error.to_string().contains("expected 2"));
        assert_eq!(runtime.cancelled.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn parent_shutdown_cancels_submitted_children() {
        let runtime = Arc::new(FakeChildRuntime::new(TaskState::Running));
        let agent_id = AgentId::new();
        let agent = CoordinatorAgent::with_runtime(
            multi_file_task(),
            &per_file_plan(&multi_file_task()),
            agent_id,
            runtime.clone(),
        )
        .unwrap();
        let mut mailbox = Mailbox::new(agent_id);
        let sender = mailbox.sender();
        let execute = tokio::spawn(async move {
            agent
                .execute(&mut mailbox, &EventBus::new())
                .await
                .unwrap_err()
        });

        tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                if runtime.submitted.lock().unwrap().len() == 2 {
                    return;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        sender.send(Message::Shutdown).await.unwrap();

        let error = execute.await.unwrap();
        assert!(error.to_string().contains("cancelled"));
        assert_eq!(runtime.cancelled.lock().unwrap().len(), 2);
    }

    #[test]
    fn unsupported_task_shape_is_typed_at_construction() {
        let runtime = Arc::new(FakeChildRuntime::new(TaskState::Merged));
        let mut task = multi_file_task();
        task.context_refs[0].kind = ContextKind::Schema;

        let error = match CoordinatorAgent::with_runtime(
            task.clone(),
            &per_file_plan(&task),
            AgentId::new(),
            runtime,
        ) {
            Ok(_) => panic!("unsupported coordinator task unexpectedly constructed"),
            Err(error) => error,
        };

        assert!(matches!(
            error,
            CoordinatorBuildError::UnsupportedContextKind {
                kind: ContextKind::Schema,
                ..
            }
        ));
    }

    #[test]
    fn invalid_child_path_is_typed_at_construction() {
        let runtime = Arc::new(FakeChildRuntime::new(TaskState::Merged));
        let mut task = multi_file_task();
        task.context_refs[0].id = "../outside.rs".into();

        let error = match CoordinatorAgent::with_runtime(
            task.clone(),
            &per_file_plan(&task),
            AgentId::new(),
            runtime,
        ) {
            Ok(_) => panic!("invalid coordinator path unexpectedly constructed"),
            Err(error) => error,
        };

        assert!(matches!(
            error,
            CoordinatorBuildError::InvalidContextPath { .. }
        ));
    }
}
