//! Typed task use cases shared by daemon transports.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use koteli_core::execution::StoredPlan;
use koteli_core::re_evaluation::no_progress;
use koteli_core::repository::{Repository, content_hash, validate_workspace_path};
use koteli_core::runtime::{
    AttemptOutcome, AttemptTiming, FailureKind, RuntimeError, RuntimeHandle, TaskTiming,
};
use koteli_core::snapshot_pins::CommittedFile;
use koteli_core::task_risk;
use koteli_core::usage::PriceTable;
use koteli_core::validation::{ValidationResult, ValidationStatus};
use koteli_core::verification::{assess, stale};
use koteli_protocol::{
    TaskAttempt as WireAttempt, TaskChangeChecks as WireChangeChecks,
    TaskChatStaleRead as WireChatStaleRead, TaskCheckRun as WireCheckRun, TaskCost as WireCost,
    TaskFallbackCalls as WireFallbackCalls, TaskReadDependency as WireReadDependency,
    TaskStaleRead as WireStaleRead, TaskTiming as WireTiming, TaskUsage as WireUsage,
};
use koteli_protocol::{TaskCheck, TaskComplexity, TaskPlan, TaskRoute, TaskSummary};
use koteli_shared::error::RepoError;
use koteli_shared::id::TaskId;
use koteli_shared::task::{
    ContextKind, ContextRef, RiskAssessment, RiskLevel, Scope, Task, TaskBrief, TaskBudget,
    TaskState, ToolPermissions,
};
use tracing::info;

use super::DaemonApplicationError;
use crate::agent::{PlanLog, ResumePlan, Resumes};

/// A task an agent asks for: what delegation validates into a [`Task`].
/// Only agents create tasks (ADR-0012), so no transport accepts one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskRequest {
    pub description: String,
    pub targets: Vec<String>,
    pub kind: String,
    /// The agent profile the task's worker runs with.
    pub profile: Option<String>,
    /// The model (`provider/model`) the task's workers run on when no
    /// declared profile routes them; `None` runs the profile's model.
    pub model: Option<String>,
    /// The profile whose model the task's workers run on when no `model`
    /// is set and no declared profile routes them (I-083 R1).
    pub model_profile: Option<String>,
    pub retry_limit: Option<u8>,
    /// Statements that must hold when the task is done.
    pub acceptance_criteria: Vec<String>,
    /// Limits the work must respect.
    pub constraints: Vec<String>,
}

impl TaskRequest {
    pub fn new<D, T, K, I>(description: D, targets: I, kind: K) -> Self
    where
        D: Into<String>,
        T: Into<String>,
        K: Into<String>,
        I: IntoIterator<Item = T>,
    {
        Self {
            description: description.into(),
            targets: targets.into_iter().map(Into::into).collect(),
            kind: kind.into(),
            profile: None,
            model: None,
            model_profile: None,
            retry_limit: None,
            acceptance_criteria: Vec::new(),
            constraints: Vec::new(),
        }
    }
}

#[async_trait]
pub trait RuntimeTaskApi: Send + Sync {
    async fn submit_task(&self, task: Task) -> Result<TaskId, RuntimeError>;
    async fn cancel_task(&self, task_id: TaskId) -> Result<(), RuntimeError>;
    async fn tasks(&self) -> Result<Vec<Task>, RuntimeError>;

    /// Each task with the checks the runtime recorded for its last attempt
    /// and where its time went, from one snapshot; without a runtime that
    /// records them, none.
    /// Who each queued task waits on (I-057 S4); none without a runtime
    /// that schedules.
    async fn waits(&self) -> Result<Vec<koteli_core::scheduler::Wait>, RuntimeError> {
        Ok(Vec::new())
    }

    /// Every queued task's score, part by part (I-057 S3); none without a
    /// runtime that scores.
    async fn scores(
        &self,
    ) -> Result<std::collections::HashMap<TaskId, koteli_core::scheduler::ScoreParts>, RuntimeError>
    {
        Ok(Default::default())
    }

    async fn readings(&self) -> Result<Vec<TaskReading>, RuntimeError> {
        Ok(self
            .tasks()
            .await?
            .into_iter()
            .map(|task| TaskReading {
                task,
                checks: Vec::new(),
                timing: None,
                committed: Vec::new(),
            })
            .collect())
    }
}

/// The tasks of a daemon that built no task runtime (I-098 S5): none, so
/// none is found to cancel and none is submitted.
pub(crate) struct NoTaskRuntime;

#[async_trait]
impl RuntimeTaskApi for NoTaskRuntime {
    async fn submit_task(&self, _task: Task) -> Result<TaskId, RuntimeError> {
        Err(RuntimeError::Unavailable)
    }

    async fn cancel_task(&self, task_id: TaskId) -> Result<(), RuntimeError> {
        Err(RuntimeError::TaskNotFound(task_id))
    }

    async fn tasks(&self) -> Result<Vec<Task>, RuntimeError> {
        Ok(Vec::new())
    }
}

#[async_trait]
impl RuntimeTaskApi for RuntimeHandle {
    async fn submit_task(&self, task: Task) -> Result<TaskId, RuntimeError> {
        RuntimeHandle::submit_task(self, task).await
    }

    async fn cancel_task(&self, task_id: TaskId) -> Result<(), RuntimeError> {
        RuntimeHandle::cancel_task(self, task_id).await
    }

    async fn tasks(&self) -> Result<Vec<Task>, RuntimeError> {
        Ok(RuntimeHandle::snapshot(self)
            .await?
            .tasks()
            .values()
            .cloned()
            .collect())
    }

    async fn scores(
        &self,
    ) -> Result<std::collections::HashMap<TaskId, koteli_core::scheduler::ScoreParts>, RuntimeError>
    {
        Ok(RuntimeHandle::snapshot(self).await?.scores().clone())
    }

    async fn waits(&self) -> Result<Vec<koteli_core::scheduler::Wait>, RuntimeError> {
        Ok(RuntimeHandle::snapshot(self).await?.waits().to_vec())
    }

    async fn readings(&self) -> Result<Vec<TaskReading>, RuntimeError> {
        let snapshot = RuntimeHandle::snapshot(self).await?;
        Ok(snapshot
            .tasks()
            .values()
            .map(|task| TaskReading {
                task: task.clone(),
                checks: snapshot.checks(task.id).to_vec(),
                timing: snapshot.timing(task.id).cloned(),
                committed: snapshot.committed(task.id).to_vec(),
            })
            .collect())
    }
}

/// Why `reading`'s task ended before its retries ran out, when the system
/// stopped them because two attempts failed the same way (I-034 S2).
///
/// WHY derived when read: the attempts' checks and models are recorded, so
/// a stopped task needs no field of its own and a restart still says why.
fn stopped_early(reading: &TaskReading) -> Option<String> {
    if reading.task.state != TaskState::RetryExhausted {
        return None;
    }
    let (earlier, last) = no_progress(&reading.timing.as_ref()?.attempts)?;
    Some(format!(
        "retries stopped early: attempts {earlier} and {last} failed the same checks the same way"
    ))
}

/// One task as the runtime recorded it.
pub struct TaskReading {
    pub task: Task,
    /// The checks of its last validated attempt.
    pub checks: Vec<ValidationResult>,
    /// Where its time went; `None` before its first dispatch.
    pub timing: Option<TaskTiming>,
    /// The files its commit changed, with the hash each held after it.
    pub committed: Vec<CommittedFile>,
}

#[derive(Clone)]
pub struct TaskService {
    runtime: Arc<dyn RuntimeTaskApi>,
    /// The plans the behavior factory compiled for each task.
    plans: PlanLog,
    /// Interrupted workers' checkpoints a retry may resume.
    resumes: Resumes,
    /// What models cost, for costing each task's usage when it is read.
    prices: Arc<PriceTable>,
    /// The project, read to tell whether a merged task's committed files
    /// changed since (`STALE`); without it no task goes stale.
    repository: Option<Arc<dyn Repository>>,
}

/// A retry's new task, and what it does with an interrupted attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Retried {
    pub task_id: TaskId,
    /// For the user: resuming, or why it starts over.
    pub resume: Option<String>,
}

/// What the daemon did at start with one task a stopped daemon left running
/// (ADR-0017 Decision 1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartResume {
    /// `retry` resumes `original` from its checkpoint.
    Resumed {
        original: TaskId,
        retry: TaskId,
        /// The conversation that delegated it, which hears how it ends.
        session: Option<String>,
        /// What the retry resumes, e.g. `resuming from turn 7 with 3 restored files`.
        note: String,
    },
    /// `original` stays interrupted, for `reason`; `task retry` still works.
    Skipped { original: TaskId, reason: String },
}

impl TaskService {
    pub fn new(runtime: RuntimeHandle) -> Self {
        Self::with_runtime(Arc::new(runtime))
    }

    pub fn with_runtime(runtime: Arc<dyn RuntimeTaskApi>) -> Self {
        Self {
            runtime,
            plans: PlanLog::default(),
            resumes: Resumes::default(),
            prices: Arc::new(PriceTable::default()),
            repository: None,
        }
    }

    /// Read `repository` to tell when a merged task's committed files
    /// changed since its commit.
    pub fn with_repository(mut self, repository: Arc<dyn Repository>) -> Self {
        self.repository = Some(repository);
        self
    }

    /// `summary` as `STALE` when `reading`'s task merged and a file it
    /// committed changed or is gone since; unchanged otherwise.
    ///
    /// WHY on read, never stored: a file can change at any time and by
    /// anything (a later task, a chat turn, an outside edit), so only the
    /// project as it is now can say (I-033 design, decision 4).
    async fn overlay_stale(&self, reading: &TaskReading, summary: &mut TaskSummary) {
        let Some(repository) = &self.repository else {
            return;
        };
        if reading.task.state != TaskState::Merged || reading.committed.is_empty() {
            return;
        }
        let mut current = HashMap::new();
        for file in &reading.committed {
            let now = match repository.read_file(Path::new(&file.path)).await {
                Ok(content) => Some(content_hash(&content)),
                Err(RepoError::FileNotFound(_)) => None,
                Err(error) => {
                    // WHY keep the earned state: a file that cannot be read
                    // is not evidence that it changed.
                    summary.verification_detail = Some(format!(
                        "could not tell whether {} changed since the commit: {error}",
                        file.path
                    ));
                    return;
                }
            };
            current.insert(file.path.clone(), now);
        }
        let changed = stale(&reading.committed, &current);
        if changed.is_empty() {
            return;
        }
        summary.verification_detail = Some(format!(
            "was {}; changed since: {}",
            summary.verification.as_deref().unwrap_or("-"),
            changed.join(", ")
        ));
        summary.verification = Some("STALE".into());
    }

    /// Cost each task's usage at `prices`.
    ///
    /// WHY when read, never stored: a corrected price re-costs every task
    /// the daemon still knows.
    pub fn with_prices(mut self, prices: Arc<PriceTable>) -> Self {
        self.prices = prices;
        self
    }

    /// Resume interrupted workers from `resumes` when their tasks are
    /// retried.
    pub fn with_resumes(mut self, resumes: Resumes) -> Self {
        self.resumes = resumes;
        self
    }

    /// Show each task's plan from `plans`, which the behavior factory
    /// writes and a restart fills from the task records.
    pub fn with_plans(mut self, plans: PlanLog) -> Self {
        self.plans = plans;
        self
    }

    /// The task's summary with the plan the system compiled for it and
    /// where its time went.
    /// `readings` holds every task, for the cost of those under this one.
    fn summary(&self, reading: &TaskReading, readings: &[TaskReading]) -> TaskSummary {
        TaskSummary {
            plan: self.plans.shown(reading.task.id).map(task_plan),
            timing: reading.timing.as_ref().map(|timing| WireTiming {
                tree_cost: tree_cost(reading.task.id, readings, &self.prices),
                ..task_timing(timing, &self.prices)
            }),
            verification_detail: stopped_early(reading),
            ..task_summary(&reading.task, &reading.checks)
        }
    }

    /// Who each queued task waits on now, and why (I-057 S4).
    pub async fn waits(&self) -> Result<koteli_protocol::TaskWaitsResult, DaemonApplicationError> {
        let waits = self
            .runtime
            .waits()
            .await
            .map_err(|error| map_runtime_error("list waits", error))?;
        Ok(koteli_protocol::TaskWaitsResult {
            waits: waits
                .into_iter()
                .map(|wait| koteli_protocol::TaskWait {
                    task_id: wait.task.to_string(),
                    waits_on: wait.waits_on.to_string(),
                    kind: wait.kind.as_str().into(),
                })
                .collect(),
        })
    }

    pub async fn list_tasks(&self) -> Result<Vec<TaskSummary>, DaemonApplicationError> {
        let readings = self
            .runtime
            .readings()
            .await
            .map_err(|error| map_runtime_error("list tasks", error))?;
        let scores = self.runtime.scores().await.unwrap_or_default();
        let mut summaries = Vec::with_capacity(readings.len());
        for reading in &readings {
            let mut summary = self.summary(reading, &readings);
            summary.score = scores.get(&reading.task.id).map(wire_score);
            self.overlay_stale(reading, &mut summary).await;
            summaries.push(summary);
        }
        summaries.sort_by(|left, right| {
            left.created_at
                .cmp(&right.created_at)
                .then_with(|| left.id.cmp(&right.id))
        });
        Ok(summaries)
    }

    /// What a causal query needs of every task the runtime knows, finished
    /// ones included (I-079).
    pub(crate) async fn facts(
        &self,
    ) -> Result<
        std::collections::HashMap<TaskId, koteli_core::causal_query::TaskFacts>,
        DaemonApplicationError,
    > {
        let readings = self
            .runtime
            .readings()
            .await
            .map_err(|error| map_runtime_error("read tasks", error))?;
        Ok(readings
            .into_iter()
            .map(|reading| {
                let task = reading.task;
                let attempts = reading
                    .timing
                    .map(|timing| timing.attempts)
                    .unwrap_or_default();
                // WHY numbered as the runtime numbers them: the edge names
                // `steer:<task>/<attempt>/<k>`, both 1-based (I-079 S3).
                let steers = attempts
                    .iter()
                    .enumerate()
                    .flat_map(|(at, attempt)| {
                        attempt.steers.iter().enumerate().map(move |(k, steer)| {
                            (
                                format!("steer:{}/{}/{}", task.id, at + 1, k + 1),
                                steer.label(at + 1),
                            )
                        })
                    })
                    .collect();
                let facts = koteli_core::causal_query::TaskFacts {
                    label: task
                        .description
                        .lines()
                        .next()
                        .unwrap_or_default()
                        .to_owned(),
                    state: format!("{:?}", task.state),
                    parent: task.parent,
                    assumptions: attempts
                        .into_iter()
                        .flat_map(|attempt| attempt.assumptions)
                        .collect(),
                    steers,
                };
                (task.id, facts)
            })
            .collect())
    }

    pub async fn get_task(&self, task_id: TaskId) -> Result<TaskSummary, DaemonApplicationError> {
        let readings = self
            .runtime
            .readings()
            .await
            .map_err(|error| map_runtime_error("get task", error))?;
        let reading = readings
            .iter()
            .find(|reading| reading.task.id == task_id)
            .ok_or_else(|| DaemonApplicationError::NotFound(format!("task {task_id} not found")))?;
        let mut summary = self.summary(reading, &readings);
        summary.score = self
            .runtime
            .scores()
            .await
            .unwrap_or_default()
            .get(&task_id)
            .map(wire_score);
        self.overlay_stale(reading, &mut summary).await;
        Ok(summary)
    }

    pub async fn task_contract(&self, task_id: TaskId) -> Result<Task, DaemonApplicationError> {
        self.runtime
            .tasks()
            .await
            .map_err(|error| map_runtime_error("get task workspace contract", error))?
            .into_iter()
            .find(|task| task.id == task_id)
            .ok_or_else(|| DaemonApplicationError::NotFound(format!("task {task_id} not found")))
    }

    pub async fn cancel_task(&self, task_id: TaskId) -> Result<(), DaemonApplicationError> {
        info!("daemon application cancelling task: {task_id}");
        self.runtime
            .cancel_task(task_id)
            .await
            .map_err(|error| map_runtime_error("cancel task", error))
    }

    pub async fn retry_task(&self, task_id: TaskId) -> Result<TaskId, DaemonApplicationError> {
        self.retry_task_with(task_id, false)
            .await
            .map(|retried| retried.task_id)
    }

    /// Run `task_id` again as a new task. An interrupted worker resumes from
    /// its checkpoint when the files it edited are unchanged, unless `fresh`.
    pub async fn retry_task_with(
        &self,
        task_id: TaskId,
        fresh: bool,
    ) -> Result<Retried, DaemonApplicationError> {
        let original = self
            .runtime
            .tasks()
            .await
            .map_err(|error| map_runtime_error("retry task", error))?
            .into_iter()
            .find(|task| task.id == task_id)
            .ok_or_else(|| DaemonApplicationError::NotFound(format!("task {task_id} not found")))?;
        // WHY only an ended task: a running worker keeps saving its
        // checkpoint, and a retry beside it must not take it away.
        let ended = original.state.is_terminal();
        let retry = clone_for_retry(original);
        let retry_id = retry.id;
        let plan = if ended {
            self.resumes.prepare(task_id, retry_id, fresh).await
        } else {
            ResumePlan::None
        };
        self.submit_retry(task_id, retry, plan).await
    }

    /// Resume each task in `candidates` (the tasks whose agents a stopped
    /// daemon left running) from its checkpoint, when it can resume.
    ///
    /// INVARIANT: called once, at start, after the runtime restored the
    /// candidates as interrupted. A task resumes only when its checkpoint
    /// does (its edited files are unchanged); everything else stays
    /// interrupted for `task retry`, which then behaves as it always did.
    pub async fn resume_at_start(&self, candidates: &[TaskId]) -> Vec<StartResume> {
        let tasks = match self.runtime.tasks().await {
            Ok(tasks) => tasks,
            Err(error) => {
                return candidates
                    .iter()
                    .map(|&original| StartResume::Skipped {
                        original,
                        reason: format!("the task list could not be read: {error}"),
                    })
                    .collect();
            }
        };
        let mut outcomes = Vec::with_capacity(candidates.len());
        for &original in candidates {
            let skipped = |reason: &str| StartResume::Skipped {
                original,
                reason: reason.to_owned(),
            };
            let Some(task) = tasks.iter().find(|task| task.id == original) else {
                outcomes.push(skipped("it has no task record"));
                continue;
            };
            // WHY each refusal: an unfinished task is still running here; a
            // task that was itself resumed at start stopped a daemon twice,
            // so resuming it again could loop; a split task's step stages
            // into its coordinator's one commit, which no longer runs.
            let refusal = if !task.state.is_terminal() {
                Some("it is not interrupted")
            } else if task.resumes.is_some() {
                Some("it was itself resumed at start and was interrupted again")
            } else if task.parent.is_some() {
                Some("it is one step of a split task")
            } else {
                None
            };
            if let Some(reason) = refusal {
                outcomes.push(skipped(reason));
                continue;
            }
            let mut retry = clone_for_retry(task.clone());
            retry.resumes = Some(original);
            let session = retry.session.clone();
            let plan = self.resumes.prepare(original, retry.id, false).await;
            let outcome = match plan {
                ResumePlan::Resume { .. } => match self.submit_retry(original, retry, plan).await {
                    Ok(retried) => StartResume::Resumed {
                        original,
                        retry: retried.task_id,
                        session,
                        note: retried.resume.unwrap_or_default(),
                    },
                    Err(error) => skipped(&format!("its resume was refused: {error}")),
                },
                ResumePlan::None => skipped("it left no checkpoint"),
                ResumePlan::StartOver { reason } => skipped(&reason),
            };
            outcomes.push(outcome);
        }
        outcomes
    }

    async fn submit_retry(
        &self,
        task_id: TaskId,
        retry: Task,
        plan: ResumePlan,
    ) -> Result<Retried, DaemonApplicationError> {
        let retry_id = retry.id;
        info!(
            resume = ?plan,
            "daemon application retrying task {task_id} as {retry_id}"
        );
        match self.runtime.submit_task(retry).await {
            Ok(new_task_id) => {
                if matches!(plan, ResumePlan::Resume { .. }) {
                    self.resumes.submitted(task_id).await;
                }
                Ok(Retried {
                    task_id: new_task_id,
                    resume: plan.note(),
                })
            }
            Err(error) => {
                self.resumes.abandoned(retry_id);
                Err(map_runtime_error("retry task", error))
            }
        }
    }
}

pub fn build_task(params: TaskRequest) -> Result<Task, DaemonApplicationError> {
    let description = params.description.trim().to_owned();
    if description.is_empty() {
        return Err(DaemonApplicationError::InvalidInput(
            "description must be a non-empty string".into(),
        ));
    }
    if description.len() > 64 * 1024 {
        return Err(DaemonApplicationError::InvalidInput(
            "description exceeds 65536 bytes".into(),
        ));
    }

    let kind = params.kind.trim().to_lowercase();
    if kind.is_empty() {
        return Err(DaemonApplicationError::InvalidInput(
            "kind must be a non-empty string".into(),
        ));
    }
    if kind.len() > 64 {
        return Err(DaemonApplicationError::InvalidInput(
            "kind exceeds 64 bytes".into(),
        ));
    }

    if params.targets.len() > 1024 {
        return Err(DaemonApplicationError::InvalidInput(
            "targets exceeds 1024 entries".into(),
        ));
    }
    let targets = params
        .targets
        .into_iter()
        .enumerate()
        .map(|(index, target)| validate_target(index, target))
        .collect::<Result<Vec<_>, _>>()?;
    if targets.is_empty() {
        return Err(DaemonApplicationError::InvalidInput(
            "at least one target required".into(),
        ));
    }

    let mut budget = TaskBudget::default();
    if let Some(retry_limit) = params.retry_limit {
        budget.max_retries = retry_limit;
    }
    let agent_profile = params
        .profile
        .map(|profile| profile.trim().to_owned())
        .filter(|profile| !profile.is_empty());

    let mut task = Task {
        id: TaskId::new(),
        description,
        kind,
        state: TaskState::Pending,
        priority: 100,
        dependencies: Vec::new(),
        owner: None,
        context_refs: targets
            .into_iter()
            .map(|id| ContextRef {
                kind: ContextKind::File,
                id,
                scope: Scope::ReadWrite,
            })
            .collect(),
        budget,
        created_at: chrono::Utc::now(),
        deadline: None,
        agent_profile,
        model: params
            .model
            .map(|model| model.trim().to_owned())
            .filter(|model| !model.is_empty()),
        model_profile: params
            .model_profile
            .map(|profile| profile.trim().to_owned())
            .filter(|profile| !profile.is_empty()),
        tool_permissions: ToolPermissions::default(),
        retry_feedback: Vec::new(),
        session: None,
        parent: None,
        resumes: None,
        brief: TaskBrief {
            acceptance_criteria: params.acceptance_criteria,
            constraints: params.constraints,
            risk: RiskAssessment::default(),
            handoff: None,
        },
    };
    // WHY: assessed once, from the validated targets, so every consumer of
    // the task — the delegation gate now, the policy engine later — reads
    // one answer instead of re-deriving it.
    task.brief.risk = task_risk::assess(&task);
    Ok(task)
}

/// Parse a task id received from any transport.
pub fn parse_task_id(raw: &str) -> Result<TaskId, DaemonApplicationError> {
    raw.parse::<TaskId>()
        .map_err(|error| DaemonApplicationError::InvalidInput(format!("invalid task id: {error}")))
}

fn validate_target(index: usize, target: String) -> Result<String, DaemonApplicationError> {
    let target = target.trim();
    if target.is_empty() {
        return Err(DaemonApplicationError::InvalidInput(format!(
            "target at index {index} must be a non-empty string"
        )));
    }
    if target.len() > 4096 {
        return Err(DaemonApplicationError::InvalidInput(format!(
            "target at index {index} exceeds 4096 bytes"
        )));
    }
    // WHY the root first (I-086 S1): core's rule is for a file a commit
    // writes, and the root is no file; as a target it is the whole project,
    // which the worker's scope, `target_includes_path`, and the risk model
    // read as `.`. Since 810f8609 took core's rule, every `.` was refused.
    if Path::new(target)
        .components()
        .all(|component| component == std::path::Component::CurDir)
    {
        return Ok(".".to_owned());
    }
    // WHY core's rule: a hand-written check here matched `.koteli/store`
    // case-sensitively and accepted targets the commit later refused.
    if let Err(error) = validate_workspace_path(Path::new(target)) {
        return Err(DaemonApplicationError::InvalidInput(format!(
            "target at index {index} must stay within the repository: {error}"
        )));
    }
    Ok(target.to_owned())
}

/// `task` for clients, with the system's evidence about it: its risk above
/// low, and the verification state and checks of its last attempt.
///
/// WHY here too: the delegation report reaches only the delegating chat
/// (ADR-0013, AO5); a human reading the task later needs the same evidence.
/// `parts` as clients read them: the total and each non-zero part.
fn wire_score(parts: &koteli_core::scheduler::ScoreParts) -> koteli_protocol::TaskScore {
    koteli_protocol::TaskScore {
        total: parts.total(),
        parts: parts
            .named()
            .into_iter()
            .filter(|(_, value)| *value > 0)
            .map(|(name, value)| koteli_protocol::TaskScorePart {
                name: name.into(),
                value,
            })
            .collect(),
    }
}

fn task_summary(task: &Task, checks: &[ValidationResult]) -> TaskSummary {
    let risk = &task.brief.risk;
    TaskSummary {
        score: None,
        id: task.id.to_string(),
        description: task.description.clone(),
        kind: task.kind.clone(),
        state: format!("{:?}", task.state),
        created_at: task.created_at.to_rfc3339(),
        session: task.session.clone(),
        parent_id: task.parent.map(|parent| parent.to_string()),
        risk: (risk.level > RiskLevel::Low).then(|| risk.level.as_str().to_owned()),
        verification: (!checks.is_empty()).then(|| assess(checks).state.to_string()),
        verification_detail: None,
        checks: checks
            .iter()
            .map(|check| TaskCheck {
                name: check.check_name.clone(),
                status: status_name(check.status).into(),
                message: check.message.clone(),
            })
            .collect(),
        plan: None,
        timing: None,
        handoff: task
            .brief
            .handoff
            .as_ref()
            .map(|handoff| koteli_protocol::TaskHandoff {
                from: handoff.from.to_string(),
                intent: handoff.intent.clone(),
                unknowns: handoff.unknowns.clone(),
                assumptions: handoff
                    .assumptions
                    .iter()
                    .map(|assumption| assumption.id.clone())
                    .collect(),
            }),
    }
}

fn status_name(status: ValidationStatus) -> &'static str {
    match status {
        ValidationStatus::Passed => "passed",
        ValidationStatus::Failed => "failed",
        ValidationStatus::Skipped => "skipped",
    }
}

/// Where a task's time went, and what it cost at `prices` when it has any,
/// for clients.
fn task_timing(timing: &TaskTiming, prices: &PriceTable) -> WireTiming {
    let attempts: Vec<WireAttempt> = timing
        .attempts
        .iter()
        .map(|attempt| task_attempt(attempt, prices))
        .collect();
    let costs: Vec<WireCost> = attempts.iter().filter_map(|attempt| attempt.cost).collect();
    let cost = (!costs.is_empty()).then(|| {
        costs
            .iter()
            .fold(WireCost::default(), |total, cost| WireCost {
                micro_usd: total.micro_usd.saturating_add(cost.micro_usd),
                unpriced_tokens: total.unpriced_tokens.saturating_add(cost.unpriced_tokens),
            })
    });
    WireTiming {
        queued_ms: timing.queued.map(millis),
        attempts,
        prices_as_of: cost.and(prices.as_of.clone()),
        cost,
        tree_cost: None,
    }
}

/// What `task_id` and every task under it in `readings` cost at `prices`,
/// counting attempts whose agent ended; `None` when it has no sub-task or
/// none of them is priced.
fn tree_cost(task_id: TaskId, readings: &[TaskReading], prices: &PriceTable) -> Option<WireCost> {
    let mut tree = vec![task_id];
    let mut next = 0;
    while let Some(&id) = tree.get(next) {
        next += 1;
        tree.extend(
            readings
                .iter()
                .filter(|reading| reading.task.parent == Some(id))
                .map(|reading| reading.task.id)
                // WHY: a parent cycle in a broken record must not loop.
                .filter(|child| !tree.contains(child))
                .collect::<Vec<_>>(),
        );
    }
    if tree.len() == 1 {
        return None;
    }
    readings
        .iter()
        .filter(|reading| tree.contains(&reading.task.id))
        .filter_map(|reading| reading.timing.as_ref())
        .filter_map(|timing| task_timing(timing, prices).cost)
        .reduce(|total, cost| WireCost {
            micro_usd: total.micro_usd.saturating_add(cost.micro_usd),
            unpriced_tokens: total.unpriced_tokens.saturating_add(cost.unpriced_tokens),
        })
}

fn task_attempt(attempt: &AttemptTiming, prices: &PriceTable) -> WireAttempt {
    let (outcome, failure) = match attempt.outcome {
        AttemptOutcome::Running => ("running", None),
        AttemptOutcome::Committed => ("committed", None),
        AttemptOutcome::Retried => ("retried", None),
        AttemptOutcome::Cancelled => ("cancelled", None),
        AttemptOutcome::Failed(kind) => (
            "failed",
            Some(match kind {
                FailureKind::Checks => "checks",
                FailureKind::Deadline => "deadline",
                FailureKind::Budget => "budget",
                FailureKind::Agent => "agent",
                FailureKind::Commit => "commit",
                FailureKind::Interrupted => "interrupted",
                FailureKind::Provider => "provider",
                FailureKind::Internal => "internal",
            }),
        ),
    };
    WireAttempt {
        outcome: outcome.into(),
        world_version: attempt.world_version,
        failure: failure.map(str::to_owned),
        agent_ms: attempt.agent.map(millis),
        human_wait_ms: millis(attempt.human_wait),
        workflow_ms: attempt.workflow.map(millis),
        checks: attempt
            .checks
            .iter()
            .map(|check| WireCheckRun {
                name: check.check_name.clone(),
                status: status_name(check.status).into(),
                duration_ms: check.run.as_ref().map(|run| run.duration_ms),
                timed_out: check.timed_out(),
            })
            .collect(),
        change_checks: attempt.change_checks.map(|used| WireChangeChecks {
            calls: used.calls,
            passed: used.passed,
            failed: used.failed,
        }),
        usage: attempt.usage.as_ref().map(|usage| WireUsage {
            model: usage.model.clone(),
            model_calls: usage.model_calls,
            estimated_calls: usage.estimated_calls,
            tool_calls: usage.tool_calls,
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            cached_input_tokens: usage.cached_input_tokens,
            cache_write_tokens: usage.cache_write_tokens,
            reasoning_tokens: usage.reasoning_tokens,
            first_call_input_tokens: usage.first_call_input_tokens,
            gateway_tokens: usage.gateway_tokens,
            review_tokens: usage.review_tokens,
            fallback_calls: usage
                .fallback_calls
                .iter()
                .map(|fallback| WireFallbackCalls {
                    model: fallback.spent.model.clone(),
                    calls: fallback.calls,
                    input_tokens: fallback.spent.input_tokens,
                    output_tokens: fallback.spent.output_tokens,
                    cached_input_tokens: fallback.spent.cached_input_tokens,
                    cache_write_tokens: fallback.spent.cache_write_tokens,
                    reasoning_tokens: fallback.spent.reasoning_tokens,
                })
                .collect(),
        }),
        cost: attempt
            .usage
            .as_ref()
            .filter(|_| !prices.is_empty())
            .map(|usage| {
                let cost = prices.cost(usage);
                WireCost {
                    micro_usd: cost.micro_usd,
                    unpriced_tokens: cost.unpriced_tokens,
                }
            }),
        stale: attempt
            .stale
            .iter()
            .map(|stale| WireStaleRead {
                by_task: stale.by_task.to_string(),
                paths: stale.paths.clone(),
                affected: wire_dependencies(&stale.affected),
            })
            .collect(),
        chat_stale: attempt
            .chat_stale
            .iter()
            .map(|stale| WireChatStaleRead {
                by_session: stale.by_session.clone(),
                paths: stale.paths.clone(),
                affected: wire_dependencies(&stale.affected),
            })
            .collect(),
        questions: attempt
            .questions
            .iter()
            .map(|asked| koteli_protocol::TaskQuestion {
                question: asked.question.clone(),
                reply: asked.reply.clone(),
                answer: asked.answer.clone(),
                waited_ms: millis(asked.waited),
            })
            .collect(),
        assumptions: attempt.assumptions.iter().map(wire_assumption).collect(),
        steers: attempt
            .steers
            .iter()
            .map(|steer| koteli_protocol::TaskSteer {
                action: steer.action.clone(),
                text: steer.text.clone(),
                at: steer.at.to_rfc3339(),
            })
            .collect(),
    }
}

fn wire_assumption(
    assumption: &koteli_core::assumption::Assumption,
) -> koteli_protocol::TaskAssumption {
    use koteli_core::assumption::AssumptionState;
    koteli_protocol::TaskAssumption {
        id: assumption.id.clone(),
        entity: assumption.entity.clone(),
        statement: assumption.statement.clone(),
        world_version: assumption.world_version,
        state: assumption.state.label().to_owned(),
        invalidated_at: match assumption.state {
            AssumptionState::Invalidated { invalidated_at, .. } => Some(invalidated_at),
            AssumptionState::Open | AssumptionState::Withdrawn => None,
        },
        invalidated_by: match &assumption.state {
            AssumptionState::Invalidated { by, .. } => by.clone(),
            AssumptionState::Open | AssumptionState::Withdrawn => None,
        },
        from_task: assumption.from_task.map(|from| from.to_string()),
        from_step: assumption.from_step.map(|step| step.to_string()),
    }
}

fn wire_dependencies(edges: &[koteli_shared::event::ReadDependency]) -> Vec<WireReadDependency> {
    edges
        .iter()
        .map(|edge| WireReadDependency {
            path: edge.path.clone(),
            depends_on: edge.depends_on.clone(),
            line: edge.line,
            via: edge.via.clone(),
        })
        .collect()
}

/// Whole milliseconds, saturating only past half a billion years.
fn millis(duration: std::time::Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

/// The system's decision for clients, without the gateway's rationale:
/// that is model output, which only the delegation report quotes.
fn task_plan(plan: StoredPlan) -> TaskPlan {
    TaskPlan {
        mode: plan.mode,
        runs_as: plan.runs_as,
        steps: plan.steps,
        after: plan.after,
        reasons: plan.reasons,
        unresolved: plan.unresolved,
        complexity: plan.complexity.map(|complexity| TaskComplexity {
            score: complexity.score,
            tier: complexity.tier,
            factors: complexity.factors,
        }),
        routed: plan.routed.map(|route| TaskRoute {
            profile: route.profile,
            from: route.from,
            reason: route.reason,
        }),
    }
}

pub(crate) fn clone_for_retry(original: Task) -> Task {
    Task {
        id: TaskId::new(),
        description: original.description,
        kind: original.kind,
        state: TaskState::Pending,
        priority: original.priority,
        dependencies: Vec::new(),
        owner: None,
        context_refs: original.context_refs,
        budget: original.budget,
        created_at: chrono::Utc::now(),
        deadline: None,
        agent_profile: original.agent_profile,
        model: original.model,
        model_profile: original.model_profile,
        tool_permissions: original.tool_permissions,
        retry_feedback: Vec::new(),
        brief: original.brief,
        session: original.session,
        parent: None,
        resumes: None,
    }
}

pub(crate) fn map_runtime_error(operation: &str, error: RuntimeError) -> DaemonApplicationError {
    match error {
        RuntimeError::TaskNotFound(task_id) => {
            DaemonApplicationError::NotFound(format!("task {task_id} not found"))
        }
        RuntimeError::InvalidSubmissionState { .. }
        | RuntimeError::Scheduler(_)
        | RuntimeError::TaskAlreadyTerminal { .. }
        | RuntimeError::CommitInProgress(_)
        | RuntimeError::InvalidChildOwner { .. }
        | RuntimeError::ChildTaskHasDependencies(_)
        | RuntimeError::ChildOutsideAuthority { .. } => {
            DaemonApplicationError::InvalidInput(error.to_string())
        }
        RuntimeError::Unavailable
        | RuntimeError::ResponseDropped
        | RuntimeError::AgentNotFound(_)
        | RuntimeError::AgentMailboxFull(_)
        | RuntimeError::AgentMailboxClosed(_)
        | RuntimeError::Invariant(_) => {
            DaemonApplicationError::Internal(format!("failed to {operation}: {error}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;

    #[test]
    fn a_score_reaches_clients_as_its_total_and_non_zero_parts() {
        let parts = koteli_core::scheduler::ScoreParts {
            priority: 155_000,
            waited: 12,
            risk: 150,
            ..Default::default()
        };
        let wire = wire_score(&parts);
        assert_eq!(wire.total, 155_162);
        assert_eq!(
            wire.parts
                .iter()
                .map(|part| part.name.as_str())
                .collect::<Vec<_>>(),
            ["priority", "waited", "risk"]
        );
    }

    use tokio::sync::RwLock;

    use super::*;

    #[derive(Default)]
    struct FakeRuntime {
        tasks: RwLock<HashMap<TaskId, Task>>,
        submitted: Mutex<Vec<Task>>,
        cancelled: Mutex<Vec<TaskId>>,
    }

    #[async_trait]
    impl RuntimeTaskApi for FakeRuntime {
        async fn submit_task(&self, task: Task) -> Result<TaskId, RuntimeError> {
            let task_id = task.id;
            self.submitted.lock().unwrap().push(task.clone());
            self.tasks.write().await.insert(task_id, task);
            Ok(task_id)
        }

        async fn cancel_task(&self, task_id: TaskId) -> Result<(), RuntimeError> {
            if !self.tasks.read().await.contains_key(&task_id) {
                return Err(RuntimeError::TaskNotFound(task_id));
            }
            self.cancelled.lock().unwrap().push(task_id);
            Ok(())
        }

        async fn tasks(&self) -> Result<Vec<Task>, RuntimeError> {
            Ok(self.tasks.read().await.values().cloned().collect())
        }
    }

    /// Reads back fixed tasks, each with its checks and committed files.
    struct ReadingRuntime(Vec<(Task, Vec<ValidationResult>, Vec<CommittedFile>)>);

    #[async_trait]
    impl RuntimeTaskApi for ReadingRuntime {
        async fn submit_task(&self, _: Task) -> Result<TaskId, RuntimeError> {
            unreachable!("read only")
        }

        async fn cancel_task(&self, _: TaskId) -> Result<(), RuntimeError> {
            unreachable!("read only")
        }

        async fn tasks(&self) -> Result<Vec<Task>, RuntimeError> {
            Ok(self.0.iter().map(|(task, _, _)| task.clone()).collect())
        }

        async fn readings(&self) -> Result<Vec<TaskReading>, RuntimeError> {
            Ok(self
                .0
                .iter()
                .map(|(task, checks, committed)| TaskReading {
                    task: task.clone(),
                    checks: checks.clone(),
                    timing: None,
                    committed: committed.clone(),
                })
                .collect())
        }
    }

    /// A task in `state` that committed `src/a.rs` as `committed`, read
    /// against a project where `src/a.rs` holds `now` (absent when `None`).
    async fn stale_summary(
        state: TaskState,
        now: Option<&[u8]>,
    ) -> (TaskSummary, Vec<TaskSummary>) {
        let mut task = build_task(TaskRequest::new("work", ["src/a.rs"], "implement")).unwrap();
        task.state = state;
        let task_id = task.id;
        let committed = vec![CommittedFile {
            path: "src/a.rs".into(),
            hash: Some(content_hash(b"committed")),
        }];
        let checks = vec![ValidationResult::passed("Tests", false)];
        let repository = Arc::new(koteli_infrastructure::repository::InMemoryRepository::new());
        if let Some(now) = now {
            repository
                .write_file(Path::new("src/a.rs"), now)
                .await
                .unwrap();
        }
        let service =
            TaskService::with_runtime(Arc::new(ReadingRuntime(vec![(task, checks, committed)])))
                .with_repository(repository);
        (
            service.get_task(task_id).await.unwrap(),
            service.list_tasks().await.unwrap(),
        )
    }

    #[test]
    fn a_task_whose_retries_stopped_early_says_why() {
        let attempt = |outcome, message: &str| AttemptTiming {
            agent: None,
            human_wait: std::time::Duration::ZERO,
            workflow: None,
            checks: vec![ValidationResult::failed("TypeCheck", true, message)],
            outcome,
            change_checks: None,
            usage: None,
            stale: Vec::new(),
            questions: Vec::new(),
            chat_stale: Vec::new(),
            world_version: None,
            assumptions: Vec::new(),
            steers: Vec::new(),
        };
        let reading = |state, last: &str| {
            let mut task = build_task(TaskRequest::new("work", ["src/a.rs"], "implement")).unwrap();
            task.state = state;
            TaskReading {
                task,
                checks: Vec::new(),
                timing: Some(TaskTiming {
                    queued: None,
                    attempts: vec![
                        attempt(AttemptOutcome::Retried, "error[E0308]"),
                        attempt(AttemptOutcome::Failed(FailureKind::Checks), last),
                    ],
                }),
                committed: Vec::new(),
            }
        };
        assert_eq!(
            stopped_early(&reading(TaskState::RetryExhausted, "error[E0308]")).as_deref(),
            Some("retries stopped early: attempts 1 and 2 failed the same checks the same way")
        );
        assert_eq!(
            stopped_early(&reading(TaskState::RetryExhausted, "error[E0425]")),
            None,
            "retries that ran out with a changing failure are not called stopped"
        );
        assert_eq!(
            stopped_early(&reading(TaskState::Failed, "error[E0308]")),
            None
        );
    }

    #[tokio::test]
    async fn a_merged_task_whose_committed_file_changed_is_stale() {
        let (summary, listed) = stale_summary(TaskState::Merged, Some(b"edited later")).await;
        assert_eq!(summary.verification.as_deref(), Some("STALE"));
        assert_eq!(
            summary.verification_detail.as_deref(),
            Some("was VERIFIED; changed since: src/a.rs")
        );
        assert_eq!(
            listed[0].verification.as_deref(),
            Some("STALE"),
            "task list too"
        );

        let (gone, _) = stale_summary(TaskState::Merged, None).await;
        assert_eq!(
            gone.verification.as_deref(),
            Some("STALE"),
            "a deleted file counts"
        );
    }

    #[tokio::test]
    async fn an_unchanged_or_unmerged_task_keeps_its_earned_state() {
        let (unchanged, _) = stale_summary(TaskState::Merged, Some(b"committed")).await;
        assert_eq!(unchanged.verification.as_deref(), Some("VERIFIED"));
        assert_eq!(unchanged.verification_detail, None);

        let (failed, _) = stale_summary(TaskState::Failed, Some(b"edited later")).await;
        assert_eq!(
            failed.verification.as_deref(),
            Some("VERIFIED"),
            "only a merge goes stale"
        );
        assert_eq!(failed.verification_detail, None);
    }

    #[test]
    fn a_request_builds_the_expected_task() {
        let mut params = TaskRequest::new(" Fix bug ", ["src/lib.rs"], "FIX");
        params.profile = Some("build".into());
        params.retry_limit = Some(5);

        let task = build_task(params).unwrap();

        assert_eq!(task.description, "Fix bug");
        assert_eq!(task.kind, "fix");
        assert_eq!(task.agent_profile.as_deref(), Some("build"));
        assert_eq!(task.budget.max_retries, 5);
        assert_eq!(task.context_refs[0].id, "src/lib.rs");
        assert_eq!(task.brief, TaskBrief::default());
    }

    #[test]
    fn a_request_carries_its_brief_and_is_assessed() {
        let mut params = TaskRequest::new("rotate keys", ["src/auth/keys.rs"], "fix");
        params.acceptance_criteria = vec!["old keys are rejected".into()];
        params.constraints = vec!["keep the token format".into()];

        let task = build_task(params).unwrap();

        assert_eq!(task.brief.acceptance_criteria, ["old keys are rejected"]);
        assert_eq!(task.brief.constraints, ["keep the token format"]);
        assert_eq!(task.brief.risk.level, koteli_shared::task::RiskLevel::High);
        assert_eq!(
            task.brief.risk.factors,
            [koteli_shared::task::RiskFactor::SecuritySensitive(
                "src/auth/keys.rs".into()
            )]
        );
    }

    #[test]
    fn typed_submission_rejects_empty_and_escaping_targets() {
        for target in [
            "",
            "../outside.rs",
            "/etc/passwd",
            ".koteli/store/blob",
            ".KOTELI/Store/blob",
            "./.koteli/store/blob",
            ".koteli/store",
            "..",
            "./..",
            "/",
        ] {
            let error = build_task(TaskRequest::new("work", [target], "fix")).unwrap_err();
            assert!(
                matches!(error, DaemonApplicationError::InvalidInput(_)),
                "{target}"
            );
        }
    }

    #[test]
    fn typed_submission_accepts_ordinary_repository_targets() {
        for target in ["src/lib.rs", "./src/lib.rs", ".koteli/koteli.toml", "docs/"] {
            assert!(
                build_task(TaskRequest::new("work", [target], "fix")).is_ok(),
                "{target} must be accepted"
            );
        }
    }

    /// I-086 S1: the project root is a target, kept as `.`, the one
    /// spelling the worker's scope, the write check, and the risk model
    /// read as the whole project. Refused since 810f8609 (2026-10-13), which
    /// took core's file-path rule for targets.
    #[test]
    fn typed_submission_accepts_the_project_root_as_dot() {
        for target in [".", "./", ".//", " . "] {
            let task = build_task(TaskRequest::new("work", [target], "fix"))
                .unwrap_or_else(|error| panic!("{target:?} must be accepted: {error}"));
            assert_eq!(
                task.writable_paths(),
                [std::path::PathBuf::from(".")],
                "{target:?}"
            );
            assert!(task.can_write_path(std::path::Path::new("src/main.rs")));
        }
    }

    /// A service whose resumes hold a clean checkpoint of `original`
    /// (`setup`), with `original` restored in `state` and changed by `edit`.
    async fn start_resume(
        state: TaskState,
        edit: impl FnOnce(&mut Task),
        checkpoint: bool,
    ) -> (Vec<StartResume>, Arc<FakeRuntime>, TaskId) {
        let (resumes, store, _, original) = crate::agent::resume_fakes::setup().await;
        if !checkpoint {
            store.0.lock().unwrap().clear();
        }
        let runtime = Arc::new(FakeRuntime::default());
        let mut task = build_task(TaskRequest::new("work", ["src/lib.rs"], "implement")).unwrap();
        task.id = original;
        task.state = state;
        task.session = Some("conversation-1".into());
        edit(&mut task);
        runtime.tasks.write().await.insert(original, task);
        let service = TaskService::with_runtime(runtime.clone()).with_resumes(resumes);
        (
            service.resume_at_start(&[original]).await,
            runtime,
            original,
        )
    }

    #[tokio::test]
    async fn an_interrupted_task_with_a_clean_checkpoint_resumes_at_start() {
        let (outcomes, runtime, original) = start_resume(TaskState::Failed, |_| {}, true).await;

        let submitted = runtime.submitted.lock().unwrap();
        assert_eq!(submitted.len(), 1);
        assert_eq!(submitted[0].resumes, Some(original));
        assert_eq!(submitted[0].session.as_deref(), Some("conversation-1"));
        assert_eq!(
            outcomes,
            vec![StartResume::Resumed {
                original,
                retry: submitted[0].id,
                session: Some("conversation-1".into()),
                note: "resuming from turn 4 with 2 restored files".into(),
            }]
        );
    }

    #[tokio::test]
    async fn a_task_that_cannot_resume_stays_interrupted_with_its_reason() {
        type Case = (&'static str, TaskState, fn(&mut Task), bool);
        let cases: [Case; 4] = [
            ("it left no checkpoint", TaskState::Failed, |_| {}, false),
            ("it is not interrupted", TaskState::Running, |_| {}, true),
            (
                "it was itself resumed at start and was interrupted again",
                TaskState::Failed,
                |task| task.resumes = Some(TaskId::new()),
                true,
            ),
            (
                "it is one step of a split task",
                TaskState::Failed,
                |task| task.parent = Some(TaskId::new()),
                true,
            ),
        ];
        for (reason, state, edit, checkpoint) in cases {
            let (outcomes, runtime, original) = start_resume(state, edit, checkpoint).await;

            assert!(runtime.submitted.lock().unwrap().is_empty(), "{reason}");
            assert_eq!(
                outcomes,
                vec![StartResume::Skipped {
                    original,
                    reason: reason.into(),
                }]
            );
        }
    }

    #[tokio::test]
    async fn a_task_whose_edited_file_changed_or_is_unknown_stays_interrupted() {
        let (resumes, _, repository, original) = crate::agent::resume_fakes::setup().await;
        repository
            .write_file(Path::new("src/lib.rs"), b"edited while stopped")
            .await
            .unwrap();
        let runtime = Arc::new(FakeRuntime::default());
        let mut task = build_task(TaskRequest::new("work", ["src/lib.rs"], "implement")).unwrap();
        task.id = original;
        task.state = TaskState::Failed;
        runtime.tasks.write().await.insert(original, task);
        let service = TaskService::with_runtime(runtime.clone()).with_resumes(resumes);
        let unknown = TaskId::new();

        let outcomes = service.resume_at_start(&[original, unknown]).await;

        assert!(runtime.submitted.lock().unwrap().is_empty());
        assert_eq!(
            outcomes,
            vec![
                StartResume::Skipped {
                    original,
                    reason: "src/lib.rs changed since the interruption".into(),
                },
                StartResume::Skipped {
                    original: unknown,
                    reason: "it has no task record".into(),
                },
            ]
        );
    }

    #[tokio::test]
    async fn retry_preserves_execution_contract_with_fresh_identity() {
        let runtime = Arc::new(FakeRuntime::default());
        let service = TaskService::with_runtime(runtime.clone());
        let mut params = TaskRequest::new("work", ["src/lib.rs"], "implement");
        params.acceptance_criteria = vec!["tests pass".into()];
        let original_id = runtime
            .submit_task(build_task(params).unwrap())
            .await
            .unwrap();

        let retry_id = service.retry_task(original_id).await.unwrap();
        let submitted = runtime.submitted.lock().unwrap();

        assert_ne!(retry_id, original_id);
        assert_eq!(submitted.len(), 2);
        assert_eq!(submitted[1].description, submitted[0].description);
        assert_eq!(submitted[1].brief, submitted[0].brief);
        assert!(submitted[1].dependencies.is_empty());
        assert!(submitted[1].owner.is_none());
    }

    #[tokio::test]
    async fn a_retry_stays_in_its_tasks_session() {
        let runtime = Arc::new(FakeRuntime::default());
        let service = TaskService::with_runtime(runtime.clone());
        let mut original =
            build_task(TaskRequest::new("work", ["src/lib.rs"], "implement")).unwrap();
        original.session = Some("conversation-1".into());
        let original_id = original.id;
        runtime.tasks.write().await.insert(original_id, original);

        service.retry_task(original_id).await.unwrap();

        let submitted = runtime.submitted.lock().unwrap();
        assert_eq!(submitted[0].session.as_deref(), Some("conversation-1"));
        let summary = task_summary(&submitted[0], &[]);
        assert_eq!(summary.session.as_deref(), Some("conversation-1"));
        assert_eq!(summary.parent_id, None);
    }

    #[tokio::test]
    async fn a_task_shows_the_plan_the_system_compiled_for_it() {
        let runtime = Arc::new(FakeRuntime::default());
        let plans = PlanLog::default();
        let service = TaskService::with_runtime(runtime.clone()).with_plans(plans.clone());
        let planned = build_task(TaskRequest::new("work", ["src/a.rs"], "implement")).unwrap();
        let unplanned = build_task(TaskRequest::new("work", ["src/b.rs"], "implement")).unwrap();
        for task in [&planned, &unplanned] {
            runtime.tasks.write().await.insert(task.id, task.clone());
        }
        plans.record(
            planned.id,
            crate::agent::PlanRecord {
                mode: "single".into(),
                runs_as: "worker".into(),
                steps: vec![vec!["src/a.rs".into()]],
                reasons: vec!["one writable target".into()],
                unresolved: Vec::new(),
                gateway: "not asked".into(),
                gateway_tokens: 0,
                references: Vec::new(),
                complexity: Some(koteli_core::task_complexity::score(
                    &planned,
                    &Default::default(),
                )),
                routed: None,
                after: Vec::new(),
            },
        );

        let plan = service.get_task(planned.id).await.unwrap().plan;
        assert_eq!(plan.as_ref().and_then(|plan| plan.routed.as_ref()), None);
        plans.route(
            planned.id,
            Some(koteli_core::execution::StoredRoute {
                profile: "fast".into(),
                from: "powerful".into(),
                reason: "$0.25 left".into(),
            }),
        );
        let plan = service.get_task(planned.id).await.unwrap().plan;
        assert_eq!(
            plan.as_ref()
                .and_then(|plan| plan.routed.as_ref())
                .map(TaskRoute::line)
                .as_deref(),
            Some("fast, routed from powerful: $0.25 left")
        );
        assert_eq!(
            plan.as_ref().map(|plan| plan.line()).as_deref(),
            Some("single (worker), 1 step: [src/a.rs]; because: one writable target")
        );
        assert_eq!(
            plan.and_then(|plan| plan.complexity)
                .map(|complexity| complexity.line())
                .as_deref(),
            Some("0.07 fast: files 1 (+0.02), new work 1 (+0.05)")
        );
        assert_eq!(service.get_task(unplanned.id).await.unwrap().plan, None);
        let listed = service.list_tasks().await.unwrap();
        assert_eq!(listed.iter().filter(|task| task.plan.is_some()).count(), 1);
    }

    #[test]
    fn a_summary_carries_the_risk_verification_and_checks() {
        let mut request = TaskRequest::new("expire sessions", ["src/auth/session.rs"], "implement");
        request.acceptance_criteria = vec!["a session older than an hour is rejected".into()];
        let task = build_task(request).unwrap();
        let checks = [
            ValidationResult::passed("Syntax", true),
            ValidationResult::skipped("TypeCheck", true, "no materialized project checkout"),
        ];

        let summary = task_summary(&task, &checks);

        assert_eq!(summary.risk.as_deref(), Some("high"));
        assert_eq!(summary.verification.as_deref(), Some("PARTIAL"));
        assert_eq!(
            summary.checks,
            vec![
                TaskCheck {
                    name: "Syntax".into(),
                    status: "passed".into(),
                    message: None,
                },
                TaskCheck {
                    name: "TypeCheck".into(),
                    status: "skipped".into(),
                    message: Some("no materialized project checkout".into()),
                },
            ]
        );

        let quiet = task_summary(
            &build_task(TaskRequest::new("work", ["src/lib.rs"], "implement")).unwrap(),
            &[],
        );
        assert_eq!((quiet.risk, quiet.verification), (None, None));
        assert!(quiet.checks.is_empty());
        assert_eq!(quiet.timing, None);
    }

    #[test]
    fn a_task_is_costed_at_the_configured_prices_when_read() {
        use std::time::Duration;

        let attempt = |model: &str| AttemptTiming {
            agent: Some(Duration::from_secs(1)),
            human_wait: Duration::ZERO,
            workflow: None,
            checks: Vec::new(),
            outcome: AttemptOutcome::Retried,
            change_checks: None,
            usage: Some(koteli_core::usage::AttemptUsage {
                model: Some(model.into()),
                model_calls: 1,
                input_tokens: 1_000_000,
                output_tokens: 10_000,
                review_tokens: 500,
                ..Default::default()
            }),
            stale: Vec::new(),
            questions: Vec::new(),
            chat_stale: Vec::new(),
            world_version: None,
            assumptions: Vec::new(),
            steers: Vec::new(),
        };
        let timing = TaskTiming {
            queued: None,
            attempts: vec![attempt("deepseek-chat"), attempt("unpriced-model")],
        };
        let prices = PriceTable {
            as_of: Some("2026-11-03".into()),
            models: [(
                "deepseek-chat".to_owned(),
                koteli_core::usage::ModelPrice {
                    input: 0.27,
                    output: 1.1,
                    cached_input: None,
                    cache_write: None,
                },
            )]
            .into(),
        };

        let wire = task_timing(&timing, &prices);

        let priced = WireCost {
            micro_usd: 270_000 + 11_000,
            unpriced_tokens: 500,
        };
        assert_eq!(wire.attempts[0].cost, Some(priced));
        assert_eq!(
            wire.attempts[1].cost,
            Some(WireCost {
                micro_usd: 0,
                unpriced_tokens: 1_010_500,
            })
        );
        assert_eq!(wire.cost.map(|cost| cost.micro_usd), Some(281_000));
        assert_eq!(wire.prices_as_of.as_deref(), Some("2026-11-03"));

        let unpriced = task_timing(&timing, &PriceTable::default());
        assert_eq!((unpriced.cost, unpriced.prices_as_of), (None, None));
        assert!(
            unpriced
                .attempts
                .iter()
                .all(|attempt| attempt.cost.is_none())
        );
    }

    #[test]
    fn a_tasks_tree_cost_adds_every_task_under_it_to_its_own() {
        use std::time::Duration;

        // Each attempt makes one call of `tokens` input tokens at $1 a
        // million: `tokens` millionths of a dollar.
        let spent = |tokens: u64| TaskTiming {
            queued: None,
            attempts: vec![AttemptTiming {
                agent: Some(Duration::from_secs(1)),
                human_wait: Duration::ZERO,
                workflow: None,
                checks: Vec::new(),
                outcome: AttemptOutcome::Committed,
                change_checks: None,
                usage: Some(koteli_core::usage::AttemptUsage {
                    model: Some("priced".into()),
                    model_calls: 1,
                    input_tokens: tokens,
                    ..Default::default()
                }),
                stale: Vec::new(),
                questions: Vec::new(),
                chat_stale: Vec::new(),
                world_version: None,
                assumptions: Vec::new(),
                steers: Vec::new(),
            }],
        };
        let reading = |parent: Option<TaskId>, timing: Option<TaskTiming>| TaskReading {
            task: Task {
                parent,
                ..build_task(TaskRequest::new("work", ["src/lib.rs"], "implement")).unwrap()
            },
            checks: Vec::new(),
            timing,
            committed: Vec::new(),
        };
        let root = reading(None, Some(spent(100)));
        let child = reading(Some(root.task.id), Some(spent(20)));
        let grandchild = reading(Some(child.task.id), Some(spent(3)));
        let queued_child = reading(Some(root.task.id), None);
        let unrelated = reading(None, Some(spent(5_000)));
        let readings = [root, child, grandchild, queued_child, unrelated];
        let prices = PriceTable {
            as_of: None,
            models: [(
                "priced".to_owned(),
                koteli_core::usage::ModelPrice {
                    input: 1.0,
                    output: 1.0,
                    cached_input: None,
                    cache_write: None,
                },
            )]
            .into(),
        };
        let micro_usd = |index: usize| {
            tree_cost(readings[index].task.id, &readings, &prices).map(|cost| cost.micro_usd)
        };

        assert_eq!(micro_usd(0), Some(123));
        assert_eq!(micro_usd(1), Some(23));
        assert_eq!(micro_usd(2), None, "no sub-task");
        assert_eq!(micro_usd(4), None, "no sub-task");
        assert_eq!(
            tree_cost(readings[0].task.id, &readings, &PriceTable::default()),
            None,
            "unpriced"
        );
    }

    #[test]
    fn timing_reaches_clients_in_milliseconds_with_named_outcomes() {
        use koteli_core::validation::CheckRun;
        use std::time::Duration;

        let stale_by = TaskId::new();
        let timing = TaskTiming {
            queued: Some(Duration::from_millis(350)),
            attempts: vec![
                AttemptTiming {
                    agent: Some(Duration::from_millis(41_230)),
                    human_wait: Duration::ZERO,
                    workflow: Some(Duration::from_millis(203_400)),
                    checks: vec![
                        ValidationResult::passed("UTF-8", true),
                        ValidationResult::failed("Tests", false, "process timed out").with_run(
                            CheckRun {
                                duration_ms: 120_000,
                                timed_out: true,
                                model_tokens: None,
                                model_call: None,
                            },
                        ),
                    ],
                    outcome: AttemptOutcome::Retried,
                    change_checks: None,
                    usage: None,
                    stale: vec![koteli_shared::event::StaleRead {
                        by_task: stale_by,
                        paths: vec!["src/a.rs".into()],
                        affected: vec![koteli_shared::event::ReadDependency {
                            path: "src/b.rs".into(),
                            depends_on: "src/a.rs".into(),
                            line: 2,
                            via: Some("src/m.rs".into()),
                        }],
                    }],
                    questions: Vec::new(),
                    chat_stale: vec![koteli_shared::event::ChatStaleRead {
                        by_session: "chat-1".into(),
                        paths: vec!["src/c.rs".into()],
                        affected: Vec::new(),
                    }],
                    world_version: Some(4),
                    assumptions: Vec::new(),
                    steers: Vec::new(),
                },
                AttemptTiming {
                    agent: Some(Duration::from_secs(2)),
                    human_wait: Duration::from_secs(1),
                    workflow: None,
                    checks: Vec::new(),
                    outcome: AttemptOutcome::Failed(FailureKind::Deadline),
                    change_checks: Some(koteli_core::agent::ChangeCheckUse {
                        calls: 2,
                        passed: 1,
                        failed: 1,
                    }),
                    usage: Some(koteli_core::usage::AttemptUsage {
                        model: Some("deepseek-chat".into()),
                        model_calls: 3,
                        input_tokens: 5_000,
                        cached_input_tokens: 3_000,
                        first_call_input_tokens: Some(1_800),
                        gateway_tokens: 200,
                        fallback_calls: vec![koteli_core::usage::FallbackCalls {
                            calls: 2,
                            spent: koteli_core::usage::ModelCall {
                                model: "backup".into(),
                                input_tokens: 1_200,
                                reasoning_tokens: 30,
                                ..Default::default()
                            },
                        }],
                        ..Default::default()
                    }),
                    stale: Vec::new(),
                    questions: Vec::new(),
                    chat_stale: Vec::new(),
                    world_version: None,
                    assumptions: Vec::new(),
                    steers: Vec::new(),
                },
            ],
        };

        let wire = task_timing(&timing, &PriceTable::default());

        assert_eq!(wire.queued_ms, Some(350));
        let retried = &wire.attempts[0];
        assert_eq!(
            (retried.outcome.as_str(), retried.failure.as_deref()),
            ("retried", None)
        );
        assert_eq!(
            (retried.agent_ms, retried.workflow_ms),
            (Some(41_230), Some(203_400))
        );
        assert_eq!(retried.checks[0].duration_ms, None);
        assert_eq!(retried.checks[1].duration_ms, Some(120_000));
        assert!(retried.checks[1].timed_out);
        assert_eq!(retried.checks[1].status, "failed");
        assert_eq!(
            retried.stale,
            vec![WireStaleRead {
                by_task: stale_by.to_string(),
                paths: vec!["src/a.rs".into()],
                affected: vec![WireReadDependency {
                    path: "src/b.rs".into(),
                    depends_on: "src/a.rs".into(),
                    line: 2,
                    via: Some("src/m.rs".into()),
                }],
            }]
        );
        assert_eq!(
            retried.chat_stale,
            vec![WireChatStaleRead {
                by_session: "chat-1".into(),
                paths: vec!["src/c.rs".into()],
                affected: Vec::new(),
            }]
        );
        let failed = &wire.attempts[1];
        assert_eq!(failed.outcome, "failed");
        assert_eq!(failed.failure.as_deref(), Some("deadline"));
        assert_eq!(failed.human_wait_ms, 1_000);
        assert_eq!(retried.change_checks, None);
        assert_eq!(
            failed.change_checks,
            Some(WireChangeChecks {
                calls: 2,
                passed: 1,
                failed: 1
            })
        );
        assert_eq!(retried.usage, None);
        let usage = failed.usage.as_ref().expect("the failed attempt's usage");
        assert_eq!(usage.model.as_deref(), Some("deepseek-chat"));
        assert_eq!(
            (
                usage.model_calls,
                usage.input_tokens,
                usage.cached_input_tokens
            ),
            (3, 5_000, 3_000)
        );
        assert_eq!(usage.first_call_input_tokens, Some(1_800));
        assert_eq!(usage.gateway_tokens, 200);
        assert_eq!(
            usage.fallback_calls,
            vec![WireFallbackCalls {
                model: "backup".into(),
                calls: 2,
                input_tokens: 1_200,
                reasoning_tokens: 30,
                ..WireFallbackCalls::default()
            }]
        );
    }
}
