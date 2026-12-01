//! `spawn_subtask`: an implementer hands some of its files to a child task.
//!
//! Roadmap 4.1 inside the authority protocol (ADR-0013, AO4): the factory
//! offers this tool only to an agent the system granted `spawn:implementer`.
//! The tool checks what the agent asks for; the runtime checks it again
//! against the agent's authority and the depth bound, so the agent never
//! decides alone what a child may do.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use koteli_core::execution_plan::{PlanStep, STEP_TOKEN_FLOOR};
use koteli_core::handoff::HandoffLedger;
use koteli_core::repository::WorkspaceRepository;
use koteli_core::staging::{STAGED_CHECK, StagingRegistry};
use koteli_core::tool::{Tool, ToolDef, ToolResult};
use koteli_core::tool_loop::TokenMeter;
use koteli_core::validation::ValidationStatus;
use koteli_shared::event::FileChange;
use koteli_shared::id::{AgentId, TaskId};
use koteli_shared::task::{Task, TaskState};
use serde_json::{Value, json};
use tracing::info;

use crate::coordinator::{ChildTaskRuntime, child_for};

const OUTCOME_POLL_INTERVAL: Duration = Duration::from_millis(50);

/// What the system recorded a task's attempts spending.
pub trait ChildSpend: Send + Sync {
    /// The tokens every attempt of `task` used, with what the system spent
    /// on it; `None` when nothing was recorded.
    fn used(&self, task: TaskId) -> Option<u64>;
}

/// Sub-task changes staged into the agent's work, waiting for its change
/// list to take them (I-012).
///
/// WHY a queue: the worker's change list, which its commit and checkpoint
/// carry, records only its own tool calls; the worker drains this after
/// each `spawn_subtask` call so a staged change lands with its commit.
#[derive(Debug, Default)]
pub struct StagedWrites {
    changes: Mutex<Vec<FileChange>>,
}

impl StagedWrites {
    pub(crate) fn push(&self, changes: Vec<FileChange>) {
        self.changes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend(changes);
    }

    /// Everything staged since the last drain.
    pub fn drain(&self) -> Vec<FileChange> {
        std::mem::take(&mut *self.changes.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// Where a sub-task's accepted change goes instead of the project.
struct Staging {
    registry: Arc<StagingRegistry>,
    /// The agent's private overlay, so it reads the staged files.
    overlay: Arc<WorkspaceRepository>,
    writes: Arc<StagedWrites>,
}

/// Stops expecting a child's staged change when the call ends any way,
/// including the agent's attempt being cancelled mid-wait.
struct Expected<'a> {
    registry: &'a StagingRegistry,
    child: TaskId,
}

impl Drop for Expected<'_> {
    fn drop(&mut self) {
        self.registry.forget(self.child);
    }
}

/// Hands named files of the agent's own write scope to a child task and
/// waits for its outcome.
pub struct SpawnSubtask {
    task: Task,
    agent: AgentId,
    runtime: Arc<dyn ChildTaskRuntime>,
    ledger: Arc<HandoffLedger>,
    /// What the agent spent and already gave to sub-tasks; its tool loop
    /// counts the same meter.
    meter: Arc<TokenMeter>,
    /// What each sub-task used, read once it ends.
    spend: Arc<dyn ChildSpend>,
    /// With it, a sub-task's change lands with this agent's commit instead
    /// of on its own.
    staging: Option<Staging>,
    /// The agent's assumptions, handed to each sub-task (I-078).
    assumptions: Option<Arc<crate::AssumptionTools>>,
}

impl SpawnSubtask {
    /// The tool of `agent`, running `task`; `ledger` is the one its
    /// repository checks writes against, `meter` the one its tool loop
    /// records its spend in, and `spend` where its sub-tasks' spend is
    /// recorded.
    pub fn new(
        task: Task,
        agent: AgentId,
        runtime: Arc<dyn ChildTaskRuntime>,
        ledger: Arc<HandoffLedger>,
        meter: Arc<TokenMeter>,
        spend: Arc<dyn ChildSpend>,
    ) -> Self {
        Self {
            task,
            agent,
            runtime,
            ledger,
            meter,
            spend,
            staging: None,
            assumptions: None,
        }
    }

    /// Hand each sub-task the open assumptions the agent states with
    /// `tools` (I-078 decision 4).
    pub fn with_assumptions(mut self, tools: Arc<crate::AssumptionTools>) -> Self {
        self.assumptions = Some(tools);
        self
    }

    /// Stage each sub-task's accepted change in `overlay`, the agent's
    /// private overlay, and in `writes` for its change list, instead of
    /// letting it commit to the project (I-012); `registry` is the one the
    /// workflow stages through.
    pub fn with_staging(
        mut self,
        registry: Arc<StagingRegistry>,
        overlay: Arc<WorkspaceRepository>,
        writes: Arc<StagedWrites>,
    ) -> Self {
        self.staging = Some(Staging {
            registry,
            overlay,
            writes,
        });
        self
    }

    /// Takes `child`'s staged change into the agent's work.
    fn take_staged(&self, staging: &Staging, child: TaskId) -> Result<usize, String> {
        let changes = staging
            .registry
            .take(child)
            .ok_or_else(|| format!("sub-task {child} merged but staged no change"))?;
        staging
            .overlay
            .stage(&changes)
            .map_err(|error| format!("could not stage sub-task {child}'s change: {error}"))?;
        let files = changes.len();
        staging.writes.push(changes);
        Ok(files)
    }

    /// Gives back what the ended `child` left of its `share`, and says how
    /// much it used.
    ///
    /// WHY nothing back when unknown or over: a share is the most a child
    /// may cost its parent, so the parent gets back only tokens the system
    /// saw the child leave.
    fn settle(&self, child: TaskId, share: u64) -> Option<String> {
        let used = self.spend.used(child)?;
        let left = share.saturating_sub(used);
        self.give_back(left);
        info!(
            agent = %self.agent,
            sub_task = %child,
            used,
            returned = left,
            "a sub-task gave back what it left of its budget"
        );
        Some(match left {
            0 => format!("it used {used} of its {share} tokens"),
            left => format!("it used {used} of its {share} tokens; {left} are yours again"),
        })
    }

    /// Takes the next sub-task's tokens out of what the agent has neither
    /// spent nor given to earlier sub-tasks: half of it, or why too little
    /// is left.
    ///
    /// WHY half of what is left: the agent's own work and all its
    /// sub-tasks together never get more than the task's budget (AO3b),
    /// however many it starts; its loop stops before spending what it
    /// gave away.
    fn carve(&self) -> Result<u64, String> {
        let total = self.task.budget.max_tokens;
        let floor = STEP_TOKEN_FLOOR.min(total / 2);
        self.meter
            .reserve(total, |left| {
                let share = left / 2;
                (share > 0 && share >= floor).then_some(share)
            })
            .map_err(|left| {
                format!(
                    "only {left} of this task's {total} tokens are left after your own work \
                     ({} so far) and earlier sub-tasks; finish the remaining files yourself",
                    self.meter.spent()
                )
            })
    }

    fn give_back(&self, tokens: u64) {
        self.meter.release(tokens);
    }

    /// The files the call names, or why they cannot be handed off.
    fn targets(&self, args: &Value) -> Result<Vec<String>, String> {
        let targets: Vec<String> = args
            .get("targets")
            .and_then(Value::as_array)
            .map(|targets| {
                targets
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        if targets.is_empty() {
            return Err("'targets' must name at least one file".into());
        }
        for target in &targets {
            // WHY files only: a directory child would hold the same spawn
            // grant as its parent, so the chain would only grow, never split.
            if target == "." || target.ends_with(['/', '\\']) {
                return Err(format!(
                    "{target} is a directory; name the files to hand off"
                ));
            }
            if !self.task.can_write_path(std::path::Path::new(target)) {
                return Err(format!("{target} is outside the files this task may write"));
            }
        }
        Ok(targets)
    }

    async fn outcome(&self, child: TaskId) -> Result<TaskState, String> {
        let mut interval = tokio::time::interval(OUTCOME_POLL_INTERVAL);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            interval.tick().await;
            let states = self
                .runtime
                .task_states(&[child])
                .await
                .map_err(|error| format!("could not read the sub-task's state: {error}"))?;
            match states.get(&child) {
                Some(state) if state.is_terminal() => return Ok(*state),
                Some(_) => {}
                None => return Err(format!("the runtime no longer knows sub-task {child}")),
            }
        }
    }
}

#[async_trait]
impl Tool for SpawnSubtask {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "spawn_subtask".into(),
            description: "Hand some files of your task to a sub-agent and wait for its result. \
                The sub-agent changes only those files; afterwards you can read them but not write them. \
                Use it for a part of the change that stands on its own. \
                Files you already changed cannot be handed off."
                .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "description": { "type": "string", "description": "What the sub-agent must do" },
                    "targets": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Relative paths of the files the sub-agent changes"
                    }
                },
                "required": ["description", "targets"]
            }),
            is_destructive: true,
        }
    }

    async fn call(&self, args: Value) -> ToolResult {
        let Some(description) = args
            .get("description")
            .and_then(Value::as_str)
            .filter(|description| !description.trim().is_empty())
        else {
            return ToolResult::Error("missing 'description' argument".into());
        };
        let targets = match self.targets(&args) {
            Ok(targets) => targets,
            Err(reason) => return ToolResult::Error(format!("spawn_subtask refused: {reason}")),
        };
        let tokens = match self.carve() {
            Ok(tokens) => tokens,
            Err(reason) => return ToolResult::Error(format!("spawn_subtask refused: {reason}")),
        };
        if let Err(error) = self.ledger.hand_off(&targets) {
            self.give_back(tokens);
            return ToolResult::Error(format!("spawn_subtask refused: {error}"));
        }

        let mut child = child_for(
            &self.task,
            &PlanStep {
                writes: targets.clone(),
                after: Vec::new(),
            },
            self.agent,
            tokens,
        );
        child.description = format!("{description} — {}", targets.join(", "));
        // WHY the parent's own words: the child's description is the agent's,
        // so without them the child never sees what the whole task is for.
        let intent = self.task.description.lines().next().map(str::to_owned);
        let handed = self
            .assumptions
            .as_ref()
            .map(|tools| tools.handed_down())
            .unwrap_or_default();
        child.brief.handoff =
            koteli_shared::task::Handoff::from_parent(&self.task, intent, &[], handed);
        info!(
            agent = %self.agent,
            sub_task = %child.id,
            targets = %targets.join(", "),
            budget = tokens,
            "spawning a sub-task"
        );
        let _expected = self.staging.as_ref().map(|staging| {
            staging.registry.expect(child.id);
            Expected {
                registry: &staging.registry,
                child: child.id,
            }
        });
        let child_id = match self.runtime.submit_child_task(self.agent, child).await {
            Ok(child_id) => child_id,
            Err(error) => {
                self.ledger.release(&targets);
                self.give_back(tokens);
                return ToolResult::Error(format!("spawn_subtask refused: {error}"));
            }
        };

        let state = match self.outcome(child_id).await {
            Ok(state) => state,
            Err(reason) => return ToolResult::Error(format!("spawn_subtask failed: {reason}")),
        };
        let spent = self.settle(child_id, tokens);
        let checks = match self.runtime.task_checks(child_id).await {
            Ok(checks) => checks,
            Err(error) => {
                return ToolResult::Error(format!(
                    "spawn_subtask failed: could not read the sub-task's checks: {error}"
                ));
            }
        };
        let mut report = format!(
            "sub-task {child_id} ended {state:?} for {}",
            targets.join(", ")
        );
        let staged = checks.iter().any(|check| check.check_name == STAGED_CHECK);
        match (state, &self.staging) {
            (TaskState::Merged, Some(staging)) if staged => {
                if let Err(reason) = self.take_staged(staging, child_id) {
                    return ToolResult::Error(format!("spawn_subtask failed: {reason}"));
                }
                report.push_str(
                    "; its changes are staged in your work and readable now; \
                     they land with your commit, and not if your change fails",
                );
            }
            (TaskState::Merged, _) => {
                report.push_str("; its changes are committed and readable now")
            }
            _ => report.push_str("; it committed nothing, and the files stay handed off"),
        }
        if let Some(spent) = spent {
            report.push_str(&format!("; {spent}"));
        }
        for check in checks {
            let status = match check.status {
                ValidationStatus::Passed => "passed",
                ValidationStatus::Failed => "failed",
                ValidationStatus::Skipped => "skipped",
            };
            report.push_str(&format!("\n- {} {status}", check.check_name));
            if let Some(message) = check
                .message
                .filter(|_| check.status != ValidationStatus::Passed)
            {
                report.push_str(&format!(": {message}"));
            }
        }
        ToolResult::Text(report)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use chrono::Utc;
    use koteli_core::repository::Repository;
    use koteli_core::runtime::RuntimeError;
    use koteli_core::validation::ValidationResult;
    use koteli_shared::task::{ContextKind, ContextRef, Scope, TaskBudget, ToolPermissions};

    use super::*;

    /// Records each child and ends it in `state`, or refuses every child
    /// when `refuses` is set.
    struct EndsChildren {
        state: TaskState,
        refuses: bool,
        submitted: Mutex<Vec<Task>>,
    }

    impl EndsChildren {
        fn in_state(state: TaskState) -> Arc<Self> {
            Arc::new(Self {
                state,
                refuses: false,
                submitted: Mutex::new(Vec::new()),
            })
        }
    }

    #[async_trait]
    impl ChildTaskRuntime for EndsChildren {
        async fn submit_child_task(
            &self,
            _parent_agent: AgentId,
            task: Task,
        ) -> Result<TaskId, RuntimeError> {
            if self.refuses {
                return Err(RuntimeError::Unavailable);
            }
            let id = task.id;
            self.submitted.lock().unwrap().push(task);
            Ok(id)
        }
        async fn task_states(
            &self,
            task_ids: &[TaskId],
        ) -> Result<HashMap<TaskId, TaskState>, RuntimeError> {
            Ok(task_ids.iter().map(|id| (*id, self.state)).collect())
        }
        async fn task_checks(&self, _: TaskId) -> Result<Vec<ValidationResult>, RuntimeError> {
            Ok(vec![ValidationResult::passed("cargo check", true)])
        }
        async fn cancel_task(&self, _: TaskId) -> Result<(), RuntimeError> {
            Ok(())
        }
    }

    /// Ends every child `Merged`, staging a change to each of its targets
    /// as the workflow does for an expected child, unless `stages` is off.
    struct StagesChildren {
        registry: Arc<StagingRegistry>,
        stages: bool,
    }

    #[async_trait]
    impl ChildTaskRuntime for StagesChildren {
        async fn submit_child_task(
            &self,
            _parent_agent: AgentId,
            task: Task,
        ) -> Result<TaskId, RuntimeError> {
            assert!(
                self.registry.expects(task.id),
                "a child is expected before it is submitted"
            );
            if self.stages {
                let changes = task
                    .writable_paths()
                    .iter()
                    .map(|path| FileChange {
                        path: path.to_string_lossy().into_owned(),
                        old_hash: None,
                        new_content: b"from the sub-task\n".to_vec(),
                        change_type: koteli_shared::event::ChangeType::Create,
                    })
                    .collect();
                self.registry.stage(task.id, changes);
            }
            Ok(task.id)
        }
        async fn task_states(
            &self,
            task_ids: &[TaskId],
        ) -> Result<HashMap<TaskId, TaskState>, RuntimeError> {
            Ok(task_ids.iter().map(|id| (*id, TaskState::Merged)).collect())
        }
        async fn task_checks(&self, _: TaskId) -> Result<Vec<ValidationResult>, RuntimeError> {
            Ok(vec![
                ValidationResult::passed("cargo check", true),
                ValidationResult::passed(STAGED_CHECK, false),
            ])
        }
        async fn cancel_task(&self, _: TaskId) -> Result<(), RuntimeError> {
            Ok(())
        }
    }

    fn staging_tool(
        runtime: Arc<dyn ChildTaskRuntime>,
        registry: Arc<StagingRegistry>,
    ) -> (SpawnSubtask, Arc<WorkspaceRepository>, Arc<StagedWrites>) {
        let overlay = Arc::new(WorkspaceRepository::new(Arc::new(
            crate::test_support::TestRepository::new(),
        )));
        let writes = Arc::new(StagedWrites::default());
        let tool = SpawnSubtask::new(
            parent(),
            AgentId::new(),
            runtime,
            Arc::new(HandoffLedger::default()),
            Arc::new(TokenMeter::default()),
            Arc::new(RecordsSpend(None)),
        )
        .with_staging(registry, overlay.clone(), writes.clone());
        (tool, overlay, writes)
    }

    #[tokio::test]
    async fn a_staged_sub_task_change_enters_the_parents_work_not_the_project() {
        let registry = Arc::new(StagingRegistry::default());
        let runtime = Arc::new(StagesChildren {
            registry: registry.clone(),
            stages: true,
        });
        let (tool, overlay, writes) = staging_tool(runtime, registry.clone());

        let report = text(
            tool.call(json!({ "description": "x", "targets": ["src/a.rs"] }))
                .await,
        );

        assert!(report.contains("staged in your work"), "{report}");
        assert!(report.contains("land with your commit"), "{report}");
        assert_eq!(
            overlay
                .read_file(std::path::Path::new("src/a.rs"))
                .await
                .unwrap(),
            b"from the sub-task\n"
        );
        let staged = writes.drain();
        assert_eq!(staged.len(), 1);
        assert_eq!(staged[0].path, "src/a.rs");
        assert_eq!(overlay.pending_changes().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_merged_sub_task_that_staged_nothing_fails_the_call() {
        let registry = Arc::new(StagingRegistry::default());
        let runtime = Arc::new(StagesChildren {
            registry: registry.clone(),
            stages: false,
        });
        let (tool, overlay, writes) = staging_tool(runtime, registry);

        let failed = error(
            tool.call(json!({ "description": "x", "targets": ["src/a.rs"] }))
                .await,
        );

        assert!(failed.contains("staged no change"), "{failed}");
        assert!(writes.drain().is_empty());
        assert!(overlay.pending_changes().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_failed_sub_task_is_no_longer_expected_to_stage() {
        let registry = Arc::new(StagingRegistry::default());
        let runtime = EndsChildren::in_state(TaskState::Failed);
        let (tool, _, writes) = staging_tool(runtime.clone(), registry.clone());

        let report = text(
            tool.call(json!({ "description": "x", "targets": ["src/a.rs"] }))
                .await,
        );

        assert!(report.contains("committed nothing"), "{report}");
        let child = runtime.submitted.lock().unwrap()[0].id;
        assert!(!registry.expects(child));
        assert!(writes.drain().is_empty());
    }

    fn parent() -> Task {
        Task {
            id: TaskId::new(),
            description: "rework src".into(),
            kind: "implement".into(),
            state: TaskState::Running,
            priority: 0,
            dependencies: Vec::new(),
            owner: None,
            context_refs: vec![ContextRef {
                kind: ContextKind::File,
                id: "src/".into(),
                scope: Scope::ReadWrite,
            }],
            budget: TaskBudget {
                max_tokens: 100_000,
                ..TaskBudget::default()
            },
            created_at: Utc::now(),
            deadline: None,
            agent_profile: None,
            model: None,
            model_profile: None,
            tool_permissions: ToolPermissions {
                write: true,
                ..ToolPermissions::default()
            },
            retry_feedback: Vec::new(),
            brief: Default::default(),
            session: None,
            parent: None,
            resumes: None,
        }
    }

    /// Answers every child with the same recorded spend, or with none.
    struct RecordsSpend(Option<u64>);

    impl ChildSpend for RecordsSpend {
        fn used(&self, _: TaskId) -> Option<u64> {
            self.0
        }
    }

    fn tool(runtime: Arc<EndsChildren>) -> (SpawnSubtask, Arc<HandoffLedger>, AgentId) {
        metered(runtime, Arc::new(TokenMeter::default()))
    }

    fn metered(
        runtime: Arc<EndsChildren>,
        meter: Arc<TokenMeter>,
    ) -> (SpawnSubtask, Arc<HandoffLedger>, AgentId) {
        spending(runtime, meter, None)
    }

    fn spending(
        runtime: Arc<EndsChildren>,
        meter: Arc<TokenMeter>,
        used: Option<u64>,
    ) -> (SpawnSubtask, Arc<HandoffLedger>, AgentId) {
        let ledger = Arc::new(HandoffLedger::default());
        let agent = AgentId::new();
        (
            SpawnSubtask::new(
                parent(),
                agent,
                runtime,
                ledger.clone(),
                meter,
                Arc::new(RecordsSpend(used)),
            ),
            ledger,
            agent,
        )
    }

    struct NoWorld;

    #[async_trait]
    impl koteli_core::assumption::EntityLookup for NoWorld {
        async fn entities_now(
            &self,
        ) -> Result<(u64, koteli_core::world::EntityTable), koteli_core::world::WorldError>
        {
            Ok((0, Default::default()))
        }
    }

    #[tokio::test]
    async fn a_sub_task_is_handed_its_parents_words_and_open_assumptions() {
        let runtime = EndsChildren::in_state(TaskState::Merged);
        let (tool, _, _) = tool(runtime.clone());
        let parent = parent();
        let tally = koteli_core::assumption::AssumptionTally::new(parent.id, 0);
        tally
            .state("rust:src/a.rs::run#function".into(), "returns 0", 3, 2)
            .unwrap();
        tally
            .state("file:src/c.rs".into(), "nothing reads it", 3, 1)
            .unwrap();
        tally.withdraw("file:src/c.rs").unwrap();
        let tools = crate::AssumptionTools::new(Arc::new(NoWorld));
        tools.bind(tally);
        let tool = tool.with_assumptions(tools);

        text(
            tool.call(json!({ "description": "make run return 1", "targets": ["src/a.rs"] }))
                .await,
        );

        let child = runtime.submitted.lock().unwrap()[0].clone();
        assert_eq!(child.description, "make run return 1 — src/a.rs");
        let handoff = child.brief.handoff.expect("handed");
        assert_ne!(handoff.from, child.id, "from the tool's own task");
        assert_eq!(handoff.intent.as_deref(), Some("rework src"));
        let handed: Vec<&str> = handoff
            .assumptions
            .iter()
            .map(|assumption| assumption.entity.as_str())
            .collect();
        assert_eq!(handed, ["rust:src/a.rs::run#function"], "open ones only");
        assert_eq!(handoff.assumptions[0].id, format!("{}-a1", parent.id));
    }

    #[tokio::test]
    async fn an_ended_sub_task_gives_back_what_it_left_of_its_share() {
        let runtime = EndsChildren::in_state(TaskState::Merged);
        let meter = Arc::new(TokenMeter::default());
        let (tool, _, _) = spending(runtime.clone(), meter.clone(), Some(10_000));

        let report = text(
            tool.call(json!({ "description": "x", "targets": ["src/a.rs"] }))
                .await,
        );
        text(
            tool.call(json!({ "description": "x", "targets": ["src/b.rs"] }))
                .await,
        );

        assert!(
            report.contains("it used 10000 of its 50000 tokens; 40000 are yours again"),
            "{report}"
        );
        let budgets: Vec<u64> = runtime
            .submitted
            .lock()
            .unwrap()
            .iter()
            .map(|child| child.budget.max_tokens)
            .collect();
        // WHY 45 000: half of 100 000 less the 10 000 the first child used.
        assert_eq!(budgets, vec![50_000, 45_000]);
        assert_eq!(meter.reserved(), 20_000, "each child holds what it used");
    }

    #[tokio::test]
    async fn a_sub_task_with_no_recorded_or_too_much_spend_gives_nothing_back() {
        for used in [None, Some(70_000)] {
            let runtime = EndsChildren::in_state(TaskState::Merged);
            let meter = Arc::new(TokenMeter::default());
            let (tool, _, _) = spending(runtime, meter.clone(), used);

            let report = text(
                tool.call(json!({ "description": "x", "targets": ["src/a.rs"] }))
                    .await,
            );

            assert_eq!(meter.reserved(), 50_000, "{used:?}");
            assert!(!report.contains("yours again"), "{report}");
            if used.is_some() {
                assert!(
                    report.contains("it used 70000 of its 50000 tokens"),
                    "{report}"
                );
            }
        }
    }

    #[tokio::test]
    async fn a_sub_task_gets_half_of_what_the_parent_neither_spent_nor_gave_away() {
        let runtime = EndsChildren::in_state(TaskState::Merged);
        let meter = Arc::new(TokenMeter::default());
        let (tool, _, _) = metered(runtime.clone(), meter.clone());
        meter.record_spent(60_000);

        text(
            tool.call(json!({ "description": "x", "targets": ["src/a.rs"] }))
                .await,
        );
        meter.record_spent(70_000);
        let refused = error(
            tool.call(json!({ "description": "x", "targets": ["src/b.rs"] }))
                .await,
        );

        let budgets: Vec<u64> = runtime
            .submitted
            .lock()
            .unwrap()
            .iter()
            .map(|child| child.budget.max_tokens)
            .collect();
        assert_eq!(budgets, vec![20_000], "half of the 40 000 left");
        assert_eq!(
            meter.reserved(),
            20_000,
            "the parent's loop may not spend it"
        );
        // WHY refused: 100 000 - 70 000 spent - 20 000 given leaves 10 000.
        assert!(
            refused.contains("only 10000 of this task's 100000 tokens")
                && refused.contains("(70000 so far)"),
            "{refused}"
        );
        assert_eq!(meter.reserved(), 20_000, "a refused spawn reserves nothing");
    }

    fn text(result: ToolResult) -> String {
        match result {
            ToolResult::Text(text) => text,
            ToolResult::Error(error) => panic!("expected text, got error: {error}"),
        }
    }

    fn error(result: ToolResult) -> String {
        match result {
            ToolResult::Error(error) => error,
            ToolResult::Text(text) => panic!("expected an error, got: {text}"),
        }
    }

    #[tokio::test]
    async fn a_file_inside_the_scope_runs_as_a_child_and_reports_its_outcome() {
        let runtime = EndsChildren::in_state(TaskState::Merged);
        let (tool, ledger, agent) = tool(runtime.clone());

        let report = text(
            tool.call(json!({ "description": "split the parser", "targets": ["src/parser.rs"] }))
                .await,
        );

        assert!(
            report.contains("ended Merged for src/parser.rs"),
            "{report}"
        );
        assert!(report.contains("- cargo check passed"), "{report}");
        let submitted = runtime.submitted.lock().unwrap();
        let child = &submitted[0];
        assert_eq!(child.owner, Some(agent));
        assert_eq!(
            child.writable_paths(),
            vec![std::path::PathBuf::from("src/parser.rs")]
        );
        assert_eq!(child.description, "split the parser — src/parser.rs");
        assert_eq!(child.budget.max_tokens, 50_000);
        assert_eq!(child.tool_permissions, parent().tool_permissions);
        assert_eq!(ledger.handed_off(), vec!["src/parser.rs"]);
    }

    #[tokio::test]
    async fn each_sub_task_takes_half_of_what_earlier_ones_left_until_too_little_is_left() {
        let runtime = EndsChildren::in_state(TaskState::Merged);
        let (tool, ledger, _) = tool(runtime.clone());

        for file in ["src/a.rs", "src/b.rs"] {
            text(
                tool.call(json!({ "description": "x", "targets": [file] }))
                    .await,
            );
        }
        let refused = error(
            tool.call(json!({ "description": "x", "targets": ["src/c.rs"] }))
                .await,
        );

        let budgets: Vec<u64> = runtime
            .submitted
            .lock()
            .unwrap()
            .iter()
            .map(|child| child.budget.max_tokens)
            .collect();
        // WHY refused: a third would get 12 500, below the 16 000 floor.
        assert_eq!(budgets, vec![50_000, 25_000]);
        assert!(
            refused.contains("only 25000 of this task's 100000 tokens"),
            "{refused}"
        );
        assert!(!ledger.handed_off().contains(&"src/c.rs".to_string()));
    }

    #[tokio::test]
    async fn targets_outside_the_scope_or_not_files_are_refused() {
        let runtime = EndsChildren::in_state(TaskState::Merged);
        let (tool, ledger, _) = tool(runtime.clone());

        for (targets, reason) in [
            (json!([]), "at least one file"),
            (json!(["docs/a.md"]), "outside the files"),
            (json!(["src/sub/"]), "is a directory"),
        ] {
            let refused = error(
                tool.call(json!({ "description": "x", "targets": targets }))
                    .await,
            );
            assert!(refused.contains(reason), "{refused}");
        }
        assert!(runtime.submitted.lock().unwrap().is_empty());
        assert!(ledger.handed_off().is_empty());
    }

    #[tokio::test]
    async fn a_file_handed_off_once_is_not_handed_off_again() {
        let runtime = EndsChildren::in_state(TaskState::Failed);
        let (tool, _, _) = tool(runtime.clone());
        let call = json!({ "description": "x", "targets": ["src/a.rs"] });

        let first = text(tool.call(call.clone()).await);
        assert!(first.contains("committed nothing"), "{first}");
        let second = error(tool.call(call).await);

        assert!(second.contains("already handed to a sub-task"), "{second}");
        assert_eq!(runtime.submitted.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_child_the_runtime_refuses_gives_its_files_back() {
        let runtime = Arc::new(EndsChildren {
            state: TaskState::Merged,
            refuses: true,
            submitted: Mutex::new(Vec::new()),
        });
        let (tool, ledger, _) = tool(runtime);

        let refused = error(
            tool.call(json!({ "description": "x", "targets": ["src/a.rs"] }))
                .await,
        );

        assert!(refused.contains("refused"), "{refused}");
        assert!(ledger.handed_off().is_empty());
        assert_eq!(tool.meter.reserved(), 0);
    }
}
