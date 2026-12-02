use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use koteli_core::completion_gate::{
    CompletionGate, GATE_CHECK, GateDecision, RefuseAll, TaskScores, needs_approval,
};
use koteli_core::message::WaitClock;
use koteli_core::rejected_change::{RejectedChanges, WrittenFile};
use koteli_core::repository::{FileRead, Repository, content_hash, enforce_task_scope};
use koteli_core::staging::{STAGED_CHECK, StagingRegistry};
use koteli_core::task_risk::assess_changes;
use koteli_core::validation::{
    CheckRun, ValidationPipeline, ValidationResult, ValidationStatus, WorkspaceView,
};
use koteli_core::verification::assess;
use koteli_core::workflow::FILES_WRITTEN_CHECK;
pub use koteli_core::workflow::{Proposed, WorkflowDriver, WorkflowResult};
use koteli_shared::error::{RepoError, SystemError};
use koteli_shared::event::{ChangeProposal, ChangeType, FileChange};
use koteli_shared::id::{AgentId, ProposalId, SnapshotId};
use koteli_shared::task::Task;
use tokio::sync::{Mutex, RwLock};

use crate::repository::CapabilityEnforcer;

/// Transactional validation-and-commit workflow adapter.
pub struct TransactionalWorkflowDriver {
    repo: Arc<dyn Repository>,
    validation: Arc<dyn ValidationPipeline>,
    capabilities: Vec<koteli_shared::capability::Capability>,
    /// `true` once [`WorkflowDriver::quiesce`] closed the gate. Each commit
    /// holds a read guard for its whole duration; quiesce takes the write lock.
    commit_gate: Arc<RwLock<bool>>,
    /// Held from the last check of a change's reads until its commit ends.
    ///
    /// WHY: another commit through this driver landing in between could
    /// change a file the change was checked to have read unchanged.
    commit_lock: Arc<Mutex<()>>,
    /// Asked before a high-risk or high-scoring change below `VERIFIED`
    /// commits.
    completion: Arc<dyn CompletionGate>,
    /// Where each task's complexity score is found; none means only risk
    /// asks the gate.
    scores: Option<Arc<dyn TaskScores>>,
    /// Told what each change validation rejected wrote, so the retry is
    /// scored by it; none tells no one.
    rejections: Option<Arc<dyn RejectedChanges>>,
    /// Sub-tasks whose accepted change goes to their parent, not the
    /// project (I-012).
    staging: Option<Arc<StagingRegistry>>,
    /// Refuses merging a moved file whose touched definitions also changed
    /// (I-055 S4); none merges as I-036 does.
    entity_conflicts: Option<Arc<dyn koteli_core::world::EntityConflicts>>,
    /// The world's version, named by a rebase (I-056 S3).
    world_clock: Option<Arc<dyn koteli_core::world::WorldClock>>,
    /// The entities an attempt's assumptions are checked against before it
    /// commits (I-077 S3); none commits without checking them.
    entities: Option<Arc<dyn koteli_core::assumption::EntityLookup>>,
    /// The project's consistency level and each profile's own (I-056 S4).
    consistency: koteli_core::workflow::ConsistencyLevel,
    profile_consistency: std::collections::HashMap<String, koteli_core::workflow::ConsistencyLevel>,
}

impl TransactionalWorkflowDriver {
    pub fn new(repo: Arc<dyn Repository>, validation: Arc<dyn ValidationPipeline>) -> Self {
        Self {
            repo,
            validation,
            capabilities: vec![],
            commit_gate: Arc::new(RwLock::new(false)),
            commit_lock: Arc::new(Mutex::new(())),
            completion: Arc::new(RefuseAll),
            scores: None,
            rejections: None,
            staging: None,
            entity_conflicts: None,
            world_clock: None,
            entities: None,
            consistency: Default::default(),
            profile_consistency: Default::default(),
        }
    }

    pub fn with_capabilities(
        repo: Arc<dyn Repository>,
        validation: Arc<dyn ValidationPipeline>,
        capabilities: Vec<koteli_shared::capability::Capability>,
    ) -> Self {
        Self {
            repo,
            validation,
            capabilities,
            commit_gate: Arc::new(RwLock::new(false)),
            commit_lock: Arc::new(Mutex::new(())),
            completion: Arc::new(RefuseAll),
            scores: None,
            rejections: None,
            staging: None,
            entity_conflicts: None,
            world_clock: None,
            entities: None,
            consistency: Default::default(),
            profile_consistency: Default::default(),
        }
    }

    /// Ask `gate` before a change that needs approval commits.
    ///
    /// WHY a default that refuses: with no one to ask, a high-risk change
    /// the system could not verify must not merge on an agent's word.
    pub fn with_gate(mut self, gate: Arc<dyn CompletionGate>) -> Self {
        self.completion = gate;
        self
    }

    /// Look each task's complexity score up in `scores`, so a change
    /// scoring at least `HUMAN_REVIEW_SCORE` below `VERIFIED` asks the gate
    /// too.
    pub fn with_scores(mut self, scores: Arc<dyn TaskScores>) -> Self {
        self.scores = Some(scores);
        self
    }

    /// Tell `rejections` what each change validation rejected wrote.
    pub fn with_rejections(mut self, rejections: Arc<dyn RejectedChanges>) -> Self {
        self.rejections = Some(rejections);
        self
    }

    /// Hand `changes`, with each file's content before them, to the
    /// rejection listener.
    ///
    /// WHY only for a rejected validation: a change refused for stale reads
    /// or by the human is not one the retry's model got wrong.
    async fn report_rejection(&self, task: &Task, changes: &[FileChange]) {
        let Some(rejections) = &self.rejections else {
            return;
        };
        let mut files = Vec::with_capacity(changes.len());
        for change in changes {
            let before = match change.change_type {
                ChangeType::Create => None,
                _ => self
                    .repo
                    .read_file(std::path::Path::new(&change.path))
                    .await
                    .ok(),
            };
            let after =
                (change.change_type != ChangeType::Delete).then(|| change.new_content.clone());
            files.push(WrittenFile {
                path: change.path.clone(),
                before,
                after,
            });
        }
        rejections.rejected(task.id, &files);
    }

    /// Stage, rather than commit, the accepted change of each task
    /// `registry` expects (I-012).
    pub fn with_staging(mut self, registry: Arc<StagingRegistry>) -> Self {
        self.staging = Some(registry);
        self
    }

    /// Treat moved files at `level`, or at a profile's own level for the
    /// tasks it runs (I-056 S4).
    pub fn with_consistency(
        mut self,
        level: koteli_core::workflow::ConsistencyLevel,
        profiles: std::collections::HashMap<String, koteli_core::workflow::ConsistencyLevel>,
    ) -> Self {
        self.consistency = level;
        self.profile_consistency = profiles;
        self
    }

    /// The level `task` commits at: its profile's, else the project's.
    fn level_of(&self, task: &Task) -> koteli_core::workflow::ConsistencyLevel {
        task.agent_profile
            .as_ref()
            .and_then(|profile| self.profile_consistency.get(profile))
            .copied()
            .unwrap_or(self.consistency)
    }

    /// Name the world versions a rebase crossed, from `clock`.
    pub fn with_world_clock(mut self, clock: Arc<dyn koteli_core::world::WorldClock>) -> Self {
        self.world_clock = Some(clock);
        self
    }

    /// Refuse a change while an assumption of its attempt is out of date in
    /// `entities` (the `assumptions` check, I-077 S3).
    pub fn with_entity_lookup(
        mut self,
        entities: Arc<dyn koteli_core::assumption::EntityLookup>,
    ) -> Self {
        self.entities = Some(entities);
        self
    }

    /// Why each of `assumptions` keeps the change from committing now
    /// ([`koteli_core::assumption::unresolved`]).
    ///
    /// WHY a world that cannot be read passes: the check is soft, and a
    /// change must not wait on the world's own store.
    async fn unresolved_assumptions(
        &self,
        assumptions: &[koteli_core::assumption::Assumption],
    ) -> Vec<String> {
        unresolved_in(self.entities.as_deref(), assumptions).await
    }

    /// Refuse a moved file's merge when `conflicts` finds a definition the
    /// change touched that also changed since its task read the file.
    pub fn with_entity_conflicts(
        mut self,
        conflicts: Arc<dyn koteli_core::world::EntityConflicts>,
    ) -> Self {
        self.entity_conflicts = Some(conflicts);
        self
    }

    fn repo_for_agent(&self, agent_id: AgentId) -> Arc<dyn Repository> {
        if self.capabilities.is_empty() {
            self.repo.clone()
        } else {
            Arc::new(CapabilityEnforcer::new(
                self.repo.clone(),
                agent_id,
                self.capabilities.clone(),
            ))
        }
    }
}

/// `task` with its risk re-assessed from the paths `changes` write, when
/// they add a factor; validation (and so the review) and the completion
/// gate then judge the change by what it wrote, not only by its targets.
/// A rejected change hands the raised risk back (`raised_risk`) for the
/// runtime to keep for the next attempt; a committed one leaves the stored
/// task's declared brief.
fn with_changed_risk(task: &Task, changes: &[FileChange]) -> Option<Task> {
    let risk = assess_changes(task, changes.iter().map(|change| change.path.as_str()));
    if risk == task.brief.risk {
        return None;
    }
    if risk.level > task.brief.risk.level {
        tracing::info!(
            task = %task.id,
            from = task.brief.risk.level.as_str(),
            to = risk.level.as_str(),
            "changed files raised the task's risk"
        );
    }
    let mut reassessed = task.clone();
    reassessed.brief.risk = risk;
    Some(reassessed)
}

#[async_trait]
impl WorkflowDriver for TransactionalWorkflowDriver {
    async fn complete_task(
        &self,
        task: &Task,
        agent_id: AgentId,
        based_on_snapshot: SnapshotId,
        proposed: Proposed,
        reasoning: String,
        waits: &WaitClock,
    ) -> Result<WorkflowResult, SystemError> {
        let Proposed {
            changes,
            reads,
            bases,
            coordinated,
            world_version,
            assumptions,
        } = proposed;
        // WHY first, before any read or build: a worker that wrote nothing
        // described its change instead of making it (I-025), and a fresh
        // attempt told so is the only remedy.
        if changes.is_empty() && !coordinated {
            return Ok(WorkflowResult::ValidationFailed {
                results: vec![no_file_written_result(task)],
                is_fatal: false,
                raised_risk: None,
            });
        }
        let mut workspace = WorkspaceView::try_new(changes).map_err(SystemError::Repository)?;
        enforce_task_scope(task, workspace.changes(), agent_id).map_err(SystemError::Repository)?;
        let reassessed = with_changed_risk(task, workspace.changes());
        let raised_risk = reassessed.as_ref().map(|task| task.brief.risk.clone());
        let task = reassessed.as_ref().unwrap_or(task);
        // WHY before validation too: a change made from a file that moved on
        // is retried either way, so it need not hold the build slot first.
        // WHY a staged base: a step that waits for earlier steps of its
        // split task read their staged changes, so its reads are checked and
        // its change validated against them, not the bare project (I-051 S4b).
        let staged = self
            .staging
            .as_ref()
            .map(|registry| registry.staged_for(task.id, &task.dependencies))
            .unwrap_or_default();
        let base: Arc<dyn Repository> = if staged.is_empty() {
            self.repo.clone()
        } else {
            Arc::new(koteli_core::repository::StagedBase::new(
                self.repo.clone(),
                &staged,
            ))
        };
        let stale = Stale::find(base.as_ref(), &reads, workspace.changes())
            .await
            .map_err(SystemError::Repository)?;
        // WHY before validation and the rebase: a change resting on a
        // definition that changed is made again from it either way, so it
        // need not hold the build slot (design decision 6).
        let unresolved = self.unresolved_assumptions(&assumptions).await;
        if !unresolved.is_empty() {
            tracing::info!(task = %task.id, ?unresolved, "commit refused: an assumption is out of date");
            let mut results = Vec::new();
            if !stale.reads.is_empty() {
                results.push(stale_reads_result(&stale.reads));
            }
            results.push(assumptions_result(&unresolved));
            return Ok(WorkflowResult::ValidationFailed {
                results,
                is_fatal: false,
                raised_risk,
            });
        }
        let mut rebased = None;
        let mut merged_changes = Vec::new();
        if !stale.is_empty() {
            // WHY only when every read still holds: a read that moved on
            // means the change may rest on what is gone, which no text
            // merge can tell; the retry continues from its checkpoint.
            use koteli_core::workflow::ConsistencyLevel;
            let level = self.level_of(task);
            // WHY `strong` never merges: it promises a change lands only on
            // the very files its task read (I-056 S4).
            let merged = if stale.reads.is_empty() && level != ConsistencyLevel::Strong {
                let note = match level {
                    ConsistencyLevel::Causal => String::new(),
                    other => format!(" at consistency {}", other.as_str()),
                };
                rebase(
                    base.as_ref(),
                    workspace.changes(),
                    &bases,
                    &stale.writes,
                    // WHY `eventual` skips it: it merges as text alone.
                    self.entity_conflicts
                        .as_deref()
                        .filter(|_| level == ConsistencyLevel::Causal),
                    &format!(
                        "{}{note}",
                        crossed_versions(world_version, self.world_clock.as_deref())
                    ),
                )
                .await
                .map_err(SystemError::Repository)?
            } else {
                Rebased::Unmergeable
            };
            let (changes, check) = match merged {
                Rebased::Merged(changes, check) => (changes, check),
                Rebased::Unmergeable => {
                    let mut results = stale.results();
                    if level == ConsistencyLevel::Strong {
                        for result in results
                            .iter_mut()
                            .filter(|result| result.check_name == WRITES_CHECK)
                        {
                            let message = result.message.take().unwrap_or_default();
                            result.message = Some(format!(
                                "{message} At consistency strong a moved file is never merged."
                            ));
                        }
                    }
                    return Ok(WorkflowResult::ValidationFailed {
                        results,
                        is_fatal: false,
                        raised_risk,
                    });
                }
                Rebased::Conflicting(conflicts) => {
                    tracing::info!(task = %task.id, ?conflicts, "commit refused: a touched definition changed meanwhile");
                    let mut results = stale.results();
                    results.push(ValidationResult::failed(
                        koteli_core::workflow::ENTITIES_CHECK,
                        false,
                        format!(
                            "a definition this change touched changed meanwhile, so the \
                             attempt runs again on the current file: {}",
                            conflicts.join("; ")
                        ),
                    ));
                    return Ok(WorkflowResult::ValidationFailed {
                        results,
                        is_fatal: false,
                        raised_risk,
                    });
                }
            };
            tracing::info!(task = %task.id, files = ?stale.writes, "change merged onto newer versions of its files");
            merged_changes = changes
                .iter()
                .filter(|change| stale.writes.contains(&change.path))
                .cloned()
                .collect();
            workspace = WorkspaceView::try_new(changes).map_err(SystemError::Repository)?;
            rebased = Some(check);
        }
        // WHY the earlier steps' files too: the change compiles against
        // them; only its own files are staged or committed below.
        let validated = if staged.is_empty() {
            None
        } else {
            let mut combined = staged.clone();
            combined.extend(workspace.changes().iter().cloned());
            Some(WorkspaceView::try_new(combined).map_err(SystemError::Repository)?)
        };
        let validated_view = validated.as_ref().unwrap_or(&workspace);
        // WHY a widened copy: validation's scope check would call the earlier
        // steps' files this step's writes; its own writes were held to its
        // scope above (`enforce_task_scope`), and only they are staged.
        let widened = (!staged.is_empty()).then(|| {
            let mut widened = task.clone();
            for change in &staged {
                widened.context_refs.push(koteli_shared::task::ContextRef {
                    kind: koteli_shared::task::ContextKind::File,
                    id: change.path.clone(),
                    scope: koteli_shared::task::Scope::ReadWrite,
                });
            }
            widened
        });
        let validated_task = widened.as_ref().unwrap_or(task);
        let mut report = self
            .validation
            .validate(validated_view, validated_task, waits)
            .await?;
        if !report.hashes_match(validated_view) {
            return Err(SystemError::Internal(
                "validated workspace hashes do not match the proposed commit bytes".into(),
            ));
        }
        // WHY first: the merge happened before every check that follows,
        // and they ran on the merged bytes.
        if let Some(check) = rebased {
            report.results.insert(0, check);
        }
        if self
            .staging
            .as_ref()
            .is_some_and(|registry| registry.defers(task.id))
        {
            defer_hard_failures(&mut report.results);
        }
        if !report.accepted() {
            self.report_rejection(task, workspace.changes()).await;
            let is_fatal = fails_fatally(&report.results, task.parent.is_some());
            return Ok(WorkflowResult::ValidationFailed {
                results: report.results,
                is_fatal,
                raised_risk,
            });
        }
        let mut checks = report.results;
        let verification = assess(&checks);
        let complexity = self
            .scores
            .as_ref()
            .and_then(|scores| scores.complexity(task.id));
        if let Some(need) = needs_approval(task, &verification, complexity.as_ref()) {
            let asked = std::time::Instant::now();
            let decision = {
                let _waiting = waits.waiting();
                self.completion
                    .decide(task, &verification, &checks, &need)
                    .await
            };
            // WHY measured: the human's answer is part of the workflow's
            // time, and S1's baseline must show it apart from validation.
            let decided_in = asked.elapsed();
            let state = verification.state;
            let (status, message) = match decision {
                GateDecision::Approved { by } => {
                    tracing::info!(task = %task.id, %state, %by, "unverified merge approved");
                    // WHY name the score: a high score, not the risk, may be
                    // what asked, and the report must say why.
                    let scored = need
                        .complexity
                        .as_ref()
                        .map(|complexity| format!(" for a change scoring {}", complexity.score()))
                        .unwrap_or_default();
                    (
                        ValidationStatus::Passed,
                        format!("approved by {by} at {state}{scored}"),
                    )
                }
                GateDecision::Refused { reason } => {
                    tracing::warn!(task = %task.id, %state, %reason, "unverified merge refused");
                    (
                        ValidationStatus::Failed,
                        format!("{} at {state} not approved: {reason}", need.subject()),
                    )
                }
            };
            let refused = status == ValidationStatus::Failed;
            checks.push(ValidationResult {
                check_name: GATE_CHECK.into(),
                status,
                is_hard: true,
                message: Some(message),
                run: Some(CheckRun::new(decided_in, false)),
            });
            // WHY fatal: a retry would reach the same gate with the same
            // checks, and the human already answered.
            if refused {
                return Ok(WorkflowResult::ValidationFailed {
                    results: checks,
                    is_fatal: true,
                    raised_risk,
                });
            }
        }

        let changes = workspace.changes().to_vec();
        // WHY after every check, the review, and the gate: a staged change
        // is one its parent may land without checking it again on its own;
        // the parent's checks then cover it with the parent's files.
        if let Some(staging) = &self.staging
            && staging.stage(task.id, changes.clone())
        {
            tracing::info!(task = %task.id, files = changes.len(), "change staged for the parent task");
            checks.push(ValidationResult {
                check_name: STAGED_CHECK.into(),
                status: ValidationStatus::Passed,
                is_hard: false,
                message: Some(
                    "staged in the parent task's work; it lands with the parent's commit".into(),
                ),
                run: None,
            });
            return Ok(WorkflowResult::Staged { checks });
        }
        let proposal_id = ProposalId::new();
        let proposal = ChangeProposal {
            id: proposal_id,
            task_id: task.id,
            agent_id,
            based_on_snapshot,
            changes: changes.clone(),
            reasoning,
        };
        let gate = self.commit_gate.clone().read_owned().await;
        if *gate {
            return Err(SystemError::Internal(
                "workflow driver is shutting down; commit not started".into(),
            ));
        }
        let repo = self.repo_for_agent(agent_id);
        let base = self.repo.clone();
        let commit_lock = self.commit_lock.clone();
        let entities = self.entities.clone();
        // WHY: a repository commit moves originals to backups before installing
        // the new bytes. Aborting the caller between those steps would leave
        // files missing and an interrupted transaction that blocks the next
        // start, so the commit runs detached and holds the gate guard until it
        // finishes; `quiesce` waits for that guard.
        let commit = tokio::spawn(async move {
            let _gate = gate;
            let _serial = commit_lock.lock().await;
            // WHY reads only: the repository rechecks every written file's
            // version under its own mutation lock, and its conflict is
            // mapped to the same check below.
            let reads = stale_reads(base.as_ref(), &reads)
                .await
                .map_err(SystemError::Repository)?;
            if !reads.is_empty() {
                return Ok(Err(Stale {
                    reads,
                    writes: Vec::new(),
                    assumptions: Vec::new(),
                }));
            }
            // WHY again under the lock: a commit that landed while this
            // change was validated may have changed what it assumed.
            let assumed = unresolved_in(entities.as_deref(), &assumptions).await;
            if !assumed.is_empty() {
                return Ok(Err(Stale {
                    reads: Vec::new(),
                    writes: Vec::new(),
                    assumptions: assumed,
                }));
            }
            // WHY a conflict is a check here, not an error: an edit outside
            // the daemon can land between the check above and the write, and
            // a fresh attempt on the new version is the remedy (I-036).
            let committed = match repo.propose_change(proposal).await {
                Ok(()) => repo.commit(proposal_id).await,
                Err(error) => Err(error),
            };
            match committed {
                Ok(commit_id) => Ok(Ok(commit_id)),
                Err(RepoError::MergeConflict { path, details }) => {
                    tracing::info!(path = %path.display(), %details, "commit refused: a written file moved on");
                    Ok(Err(Stale {
                        reads: Vec::new(),
                        writes: vec![path.to_string_lossy().replace('\\', "/")],
                        assumptions: Vec::new(),
                    }))
                }
                Err(error) => Err(SystemError::Repository(error)),
            }
        });
        let commit_id = match commit
            .await
            .map_err(|error| SystemError::Internal(format!("commit task failed: {error}")))??
        {
            Ok(commit_id) => commit_id,
            Err(stale) => {
                checks.extend(stale.results());
                return Ok(WorkflowResult::ValidationFailed {
                    results: checks,
                    is_fatal: false,
                    raised_risk,
                });
            }
        };

        Ok(WorkflowResult::Committed {
            commit: commit_id,
            checks,
            rebased: merged_changes,
        })
    }

    async fn quiesce(&self) {
        // INVARIANT: bounded so a wedged filesystem cannot hang daemon
        // shutdown forever; a commit still running after this is reported.
        match tokio::time::timeout(COMMIT_DRAIN_TIMEOUT, self.commit_gate.write()).await {
            Ok(mut closed) => *closed = true,
            Err(_) => tracing::warn!(
                "in-flight commit did not finish within {COMMIT_DRAIN_TIMEOUT:?} of shutdown"
            ),
        }
    }
}

/// Whether `results` failed so that a retry cannot help: any failed hard
/// check, but a compile error of a task that is no step of a split one
/// (`step` false).
///
/// WHY not a compile error (I-083 S6, the user's choice of 2026-12-02): a
/// model fixes the error it is shown far more often than not, and live a new
/// crate that failed to compile on its first attempt ended the task with no
/// second try. WHY still for a step: a step's compile error can come from a
/// sibling it cannot see, which its parent's re-plan settles; retrying the
/// step alone only spent an attempt. TypeCheck stays hard for verification:
/// a change that does not compile still never lands.
fn fails_fatally(results: &[ValidationResult], step: bool) -> bool {
    results.iter().any(|result| {
        result.is_failed() && result.is_hard && (step || result.check_name != "TypeCheck")
    })
}

/// Turn each failed hard check into information: the step is waited on by
/// later steps of its split task that change the files using what it
/// changed, and the split task's combined change is validated before it
/// lands (I-051 S4b).
fn defer_hard_failures(results: &mut [ValidationResult]) {
    for result in results.iter_mut() {
        if result.is_failed() && result.is_hard {
            result.status = koteli_core::validation::ValidationStatus::Skipped;
            result.message = Some(format!(
                "deferred to the split task's combined check: {}",
                result.message.as_deref().unwrap_or("failed")
            ));
        }
    }
}

pub use koteli_core::workflow::{ASSUMPTIONS_CHECK, READS_CHECK, REBASED_CHECK, WRITES_CHECK};

/// At most this many stale paths are named in the check's message.
const STALE_PATHS_SHOWN: usize = 10;

/// What moved on in the project since an attempt made its change: files it
/// read and left unchanged, and files it wrote, by path.
struct Stale {
    reads: Vec<String>,
    writes: Vec<String>,
    /// Why each out-of-date assumption refuses the commit (I-077 S3).
    assumptions: Vec<String>,
}

impl Stale {
    async fn find(
        repo: &dyn Repository,
        reads: &[FileRead],
        changes: &[FileChange],
    ) -> Result<Self, RepoError> {
        Ok(Self {
            reads: stale_reads(repo, reads).await?,
            writes: stale_writes(repo, changes).await?,
            assumptions: Vec::new(),
        })
    }

    fn is_empty(&self) -> bool {
        self.reads.is_empty() && self.writes.is_empty()
    }

    fn results(&self) -> Vec<ValidationResult> {
        let mut results = Vec::new();
        if !self.reads.is_empty() {
            results.push(stale_reads_result(&self.reads));
        }
        if !self.writes.is_empty() {
            results.push(stale_writes_result(&self.writes));
        }
        if !self.assumptions.is_empty() {
            results.push(assumptions_result(&self.assumptions));
        }
        results
    }
}

/// The versions a rebase crossed, for its check: ` (read at world vM,
/// merged onto vK)`; only the current one when the attempt's is unknown;
/// nothing without a world (I-056 S3).
fn crossed_versions(
    read: Option<u64>,
    clock: Option<&dyn koteli_core::world::WorldClock>,
) -> String {
    match (read, clock.map(|clock| clock.version())) {
        (Some(read), Some(now)) => format!(" (read at world v{read}, merged onto v{now})"),
        (None, Some(now)) => format!(" (merged onto world v{now})"),
        _ => String::new(),
    }
}

/// What [`rebase`] made of a change whose written files moved on.
enum Rebased {
    /// The change merged onto the current files, with the passed check.
    Merged(Vec<FileChange>, ValidationResult),
    /// A file cannot be merged as text.
    Unmergeable,
    /// A definition the change touched also changed (I-055 S4), described.
    Conflicting(Vec<String>),
}

/// `changes` with each `stale` file merged onto what `repo` holds now, and
/// the passed [`REBASED_CHECK`] naming them; unmergeable when any of them
/// cannot be merged: not a modification, no base kept (or not the one its
/// `old_hash` names), gone now, not UTF-8, or edited by both on one region
/// ([`koteli_core::merge::merge3`]); conflicting when `entities` finds a
/// definition both sides changed, even in different lines.
///
/// WHY each merged change is based on the current version: the commit then
/// refuses it if the file moves again before it lands (I-036 R2).
async fn rebase(
    repo: &dyn Repository,
    changes: &[FileChange],
    bases: &std::collections::BTreeMap<String, Vec<u8>>,
    stale: &[String],
    entities: Option<&dyn koteli_core::world::EntityConflicts>,
    versions: &str,
) -> Result<Rebased, RepoError> {
    let mut merged = changes.to_vec();
    let mut conflicts = Vec::new();
    for change in merged
        .iter_mut()
        .filter(|change| stale.contains(&change.path))
    {
        let Some(base) = bases.get(&change.path) else {
            return Ok(Rebased::Unmergeable);
        };
        if change.change_type != ChangeType::Modify
            || change.old_hash.as_deref() != Some(content_hash(base).as_str())
        {
            return Ok(Rebased::Unmergeable);
        }
        let theirs = match repo.read_file(std::path::Path::new(&change.path)).await {
            Ok(theirs) => theirs,
            Err(RepoError::FileNotFound(_)) => return Ok(Rebased::Unmergeable),
            Err(error) => return Err(error),
        };
        let (Ok(base), Ok(ours), Ok(current)) = (
            std::str::from_utf8(base),
            std::str::from_utf8(&change.new_content),
            std::str::from_utf8(&theirs),
        ) else {
            return Ok(Rebased::Unmergeable);
        };
        // WHY before the text merge: two edits to one definition in
        // different lines merge as text but may not as meaning; the retry
        // makes its change on the definition as it is now.
        if let Some(entities) = entities {
            conflicts.extend(
                entities
                    .conflicts(
                        &change.path,
                        base.as_bytes(),
                        ours.as_bytes(),
                        current.as_bytes(),
                    )
                    .await,
            );
            if !conflicts.is_empty() {
                continue;
            }
        }
        let Some(text) = koteli_core::merge::merge3(base, ours, current) else {
            return Ok(Rebased::Unmergeable);
        };
        change.old_hash = Some(content_hash(&theirs));
        change.new_content = text.into_bytes();
    }
    if !conflicts.is_empty() {
        return Ok(Rebased::Conflicting(conflicts));
    }
    let check = ValidationResult {
        check_name: REBASED_CHECK.into(),
        status: ValidationStatus::Passed,
        is_hard: false,
        message: Some(format!(
            "merged onto the newer versions made meanwhile by someone else: {}{versions}; every \
             check that follows ran on the merged files",
            named_paths(stale)
        )),
        run: None,
    };
    Ok(Rebased::Merged(merged, check))
}

/// The paths of `changes` whose file in `repo` no longer holds the version
/// the change was made from: a modified or deleted file changed or gone, or
/// a created file that now exists. The repository refuses each of these at
/// commit; checked here, they are a retryable check instead.
async fn stale_writes(
    repo: &dyn Repository,
    changes: &[FileChange],
) -> Result<Vec<String>, RepoError> {
    let mut stale = Vec::new();
    for change in changes {
        let path = std::path::Path::new(&change.path);
        let moved_on = match change.change_type {
            ChangeType::Create => repo.exists(path).await?,
            ChangeType::Modify | ChangeType::Delete => match repo.read_file(path).await {
                Ok(content) => change
                    .old_hash
                    .as_ref()
                    .is_some_and(|hash| *hash != content_hash(&content)),
                Err(RepoError::FileNotFound(_)) => true,
                Err(error) => return Err(error),
            },
            // WHY: the repository refuses a rename outright; that is not a
            // conflict with anyone.
            ChangeType::Rename => false,
        };
        if moved_on {
            stale.push(change.path.clone());
        }
    }
    Ok(stale)
}

/// The failed check for `stale` written paths: hard, not fatal, so the
/// runtime retries and the next attempt makes its change on the version
/// the project holds now.
fn stale_writes_result(stale: &[String]) -> ValidationResult {
    ValidationResult {
        check_name: WRITES_CHECK.into(),
        status: ValidationStatus::Failed,
        is_hard: true,
        message: Some(format!(
            "files this attempt changed were changed by someone else before its change \
             could commit: {}. The change was made from their older versions; read them \
             again and make the change on what they hold now.",
            named_paths(stale)
        )),
        run: None,
    }
}

/// `paths` joined, at most [`STALE_PATHS_SHOWN`] of them, then a count.
fn named_paths(paths: &[String]) -> String {
    let mut named = paths
        .iter()
        .take(STALE_PATHS_SHOWN)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    if paths.len() > STALE_PATHS_SHOWN {
        named.push_str(&format!(" and {} more", paths.len() - STALE_PATHS_SHOWN));
    }
    named
}

/// The paths of `reads` whose file in `repo` no longer holds the version
/// read: changed, or gone.
async fn stale_reads(repo: &dyn Repository, reads: &[FileRead]) -> Result<Vec<String>, RepoError> {
    let mut stale = Vec::new();
    for read in reads {
        match repo.read_file(std::path::Path::new(&read.path)).await {
            Ok(content) if content_hash(&content) == read.hash => {}
            Ok(_) | Err(RepoError::FileNotFound(_)) => stale.push(read.path.clone()),
            Err(error) => return Err(error),
        }
    }
    Ok(stale)
}

/// The failed check for an attempt that wrote no file to `task`'s targets:
/// soft, so the runtime retries it with this as feedback.
fn no_file_written_result(task: &Task) -> ValidationResult {
    let targets = task
        .writable_paths()
        .iter()
        .map(|path| path.to_string_lossy().replace('\\', "/"))
        .collect::<Vec<_>>()
        .join(", ");
    ValidationResult {
        check_name: FILES_WRITTEN_CHECK.into(),
        status: ValidationStatus::Failed,
        is_hard: false,
        message: Some(format!(
            "no file was written: the attempt answered without changing its targets \
             ({targets}); write the change to them with the file tools"
        )),
        run: None,
    }
}

/// The failed check for `stale` paths: a hard failure the runtime retries,
/// since a fresh attempt reads the files again.
fn stale_reads_result(stale: &[String]) -> ValidationResult {
    let named = named_paths(stale);
    ValidationResult {
        check_name: READS_CHECK.into(),
        status: ValidationStatus::Failed,
        is_hard: true,
        message: Some(format!(
            "files this attempt read changed before its change could commit: {named}. \
             The change was made from their older versions; read them again."
        )),
        run: None,
    }
}

/// Why each of `assumptions` keeps a change from committing, against
/// `entities` now; nothing without a world or when it cannot be read.
async fn unresolved_in(
    entities: Option<&dyn koteli_core::assumption::EntityLookup>,
    assumptions: &[koteli_core::assumption::Assumption],
) -> Vec<String> {
    let Some(entities) = entities.filter(|_| !assumptions.is_empty()) else {
        return Vec::new();
    };
    match entities.entities_now().await {
        Ok((now, table)) => koteli_core::assumption::unresolved(assumptions, &table, now),
        Err(error) => {
            tracing::warn!(%error, "assumptions not checked: the world could not be read");
            Vec::new()
        }
    }
}

/// The failed check for `unresolved` assumptions: soft and not fatal, so
/// the retry continues from its checkpoint and restates or withdraws them.
fn assumptions_result(unresolved: &[String]) -> ValidationResult {
    ValidationResult {
        check_name: ASSUMPTIONS_CHECK.into(),
        status: ValidationStatus::Failed,
        is_hard: false,
        message: Some(format!(
            "what this attempt assumed changed before its change could commit: {}. Read each \
             again, then `assume` it again if it still holds, or `withdraw` it.",
            unresolved.join("; ")
        )),
        run: None,
    }
}

/// Upper bound on how long shutdown waits for in-flight commits to land.
const COMMIT_DRAIN_TIMEOUT: Duration = Duration::from_secs(30);

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use koteli_core::message::WaitClock;
    use std::time::Duration;

    use async_trait::async_trait;
    use chrono::Utc;
    use koteli_core::repository::{Repository, content_hash};
    use koteli_core::validation::ValidationPipeline;
    use koteli_core::validation::{
        ValidationReport, ValidationResult, ValidationStatus, WorkspaceView,
    };
    use koteli_shared::error::SystemError;

    use koteli_shared::error::RepoError;
    use koteli_shared::event::{ChangeProposal, ChangeType, FileChange, RepoSnapshot};
    use koteli_shared::id::{AgentId, CommitId, ProposalId, SnapshotId, TaskId};
    use koteli_shared::task::{
        ContextKind, ContextRef, Scope, Task, TaskBudget, TaskState, ToolPermissions,
    };

    use crate::repository::{FilesystemRepository, InMemoryRepository};
    use crate::validation::{
        BaselineValidationPipeline, CommandValidationPipeline, ValidationConfig,
    };

    use koteli_core::completion_gate::{
        ApprovalNeed, CompletionGate, GATE_CHECK, GateDecision, NO_APPROVER, TaskScores,
    };
    use koteli_core::rejected_change::{RejectedChanges, WrittenFile};
    use koteli_core::task_complexity::{Complexity, ModelTier};
    use koteli_core::verification::{Verification, VerificationState};
    use koteli_shared::task::{RiskAssessment, RiskFactor};

    use super::{TransactionalWorkflowDriver, WorkflowDriver, WorkflowResult};

    struct HashMismatchValidation;

    #[async_trait]
    impl ValidationPipeline for HashMismatchValidation {
        async fn validate(
            &self,
            _workspace: &WorkspaceView,
            _task: &Task,
            _waits: &WaitClock,
        ) -> Result<ValidationReport, SystemError> {
            Ok(ValidationReport {
                results: vec![ValidationResult::passed("test", true)],
                validated_hashes: BTreeMap::new(),
            })
        }
    }

    /// Delegates to an in-memory repository but parks `commit` until the test
    /// releases it, so a test can act while a commit is in flight.
    struct GatedCommitRepository {
        inner: InMemoryRepository,
        entered: tokio::sync::Notify,
        release: tokio::sync::Notify,
    }

    impl GatedCommitRepository {
        fn new() -> Self {
            Self {
                inner: InMemoryRepository::new(),
                entered: tokio::sync::Notify::new(),
                release: tokio::sync::Notify::new(),
            }
        }
    }

    #[async_trait]
    impl Repository for GatedCommitRepository {
        async fn read_file(&self, path: &Path) -> Result<Vec<u8>, RepoError> {
            self.inner.read_file(path).await
        }
        async fn write_file(&self, path: &Path, content: &[u8]) -> Result<(), RepoError> {
            self.inner.write_file(path, content).await
        }
        async fn snapshot(&self, scope: &[PathBuf]) -> Result<RepoSnapshot, RepoError> {
            self.inner.snapshot(scope).await
        }
        async fn propose_change(&self, proposal: ChangeProposal) -> Result<(), RepoError> {
            self.inner.propose_change(proposal).await
        }
        async fn commit(&self, proposal_id: ProposalId) -> Result<CommitId, RepoError> {
            self.entered.notify_one();
            self.release.notified().await;
            self.inner.commit(proposal_id).await
        }
        async fn rollback(&self, snapshot: RepoSnapshot) -> Result<(), RepoError> {
            self.inner.rollback(snapshot).await
        }
        async fn exists(&self, path: &Path) -> Result<bool, RepoError> {
            self.inner.exists(path).await
        }
        async fn glob(&self, pattern: &str) -> Result<Vec<PathBuf>, RepoError> {
            self.inner.glob(pattern).await
        }
        async fn diff(
            &self,
            from: &SnapshotId,
            to: &SnapshotId,
        ) -> Result<Vec<FileChange>, RepoError> {
            self.inner.diff(from, to).await
        }
    }

    fn modify_lib(before: &[u8], after: &[u8]) -> Vec<FileChange> {
        vec![FileChange {
            path: "src/lib.rs".into(),
            old_hash: Some(content_hash(before)),
            new_content: after.to_vec(),
            change_type: ChangeType::Modify,
        }]
    }

    fn task() -> Task {
        Task {
            id: TaskId::new(),
            description: "workflow".into(),
            kind: "implement".into(),
            state: TaskState::Running,
            priority: 0,
            dependencies: vec![],
            owner: None,
            context_refs: vec![ContextRef {
                kind: ContextKind::File,
                id: "src/lib.rs".into(),
                scope: Scope::ReadWrite,
            }],
            budget: TaskBudget::default(),
            created_at: Utc::now(),
            deadline: None,
            agent_profile: None,
            model: None,
            model_profile: None,
            tool_permissions: ToolPermissions::default(),
            retry_feedback: Vec::new(),
            brief: Default::default(),
            session: None,
            parent: None,
            resumes: None,
        }
    }

    fn rust_repository() -> (tempfile::TempDir, Arc<FilesystemRepository>) {
        let project = tempfile::tempdir().unwrap();
        std::fs::create_dir(project.path().join("src")).unwrap();
        std::fs::write(
            project.path().join("Cargo.toml"),
            "[package]\nname = \"workflow-fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        )
        .unwrap();
        std::fs::write(
            project.path().join("src/lib.rs"),
            "pub fn value() -> u8 { 1 }\n",
        )
        .unwrap();
        let repository =
            Arc::new(FilesystemRepository::try_create(project.path().to_path_buf(), None).unwrap());
        (project, repository)
    }

    fn command_validation(project: PathBuf) -> Arc<dyn ValidationPipeline> {
        Arc::new(CommandValidationPipeline::new(
            project,
            ValidationConfig {
                run_ast: false,
                run_typecheck: true,
                run_lint: false,
                run_source_policy: false,
                run_tests: false,
                run_semantic: false,
                timeout: Duration::from_secs(30),
                cold_timeout: Duration::from_secs(900),
            },
        ))
    }

    #[tokio::test]
    async fn workflow_commits_scoped_changes() {
        let repo = Arc::new(InMemoryRepository::new());
        repo.write_file(Path::new("src/lib.rs"), b"before")
            .await
            .unwrap();
        let validation: Arc<dyn ValidationPipeline> = Arc::new(BaselineValidationPipeline);
        let driver = TransactionalWorkflowDriver::new(repo.clone(), validation);
        let result = driver
            .complete_task(
                &task(),
                AgentId::new(),
                SnapshotId::new(),
                vec![FileChange {
                    path: "src/lib.rs".into(),
                    old_hash: Some(content_hash(b"before")),
                    new_content: b"content".to_vec(),
                    change_type: ChangeType::Modify,
                }]
                .into(),
                "reason".into(),
                &WaitClock::default(),
            )
            .await
            .unwrap();
        let WorkflowResult::Committed { checks, .. } = result else {
            panic!("a scoped change commits: {result:?}");
        };
        let skipped: Vec<_> = checks
            .iter()
            .filter(|check| check.status == ValidationStatus::Skipped)
            .map(|check| check.check_name.as_str())
            .collect();
        assert_eq!(
            skipped,
            ["TypeCheck", "Lint", "Tests", "Semantic"],
            "a commit keeps every check it was accepted on, skipped ones too"
        );
        assert_eq!(
            repo.read_file(Path::new("src/lib.rs")).await.unwrap(),
            b"content"
        );
    }

    /// Passes every change and counts how often it ran.
    #[derive(Default)]
    struct CountingValidation(std::sync::atomic::AtomicUsize);

    #[async_trait]
    impl ValidationPipeline for CountingValidation {
        async fn validate(
            &self,
            workspace: &WorkspaceView,
            _task: &Task,
            _waits: &WaitClock,
        ) -> Result<ValidationReport, SystemError> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(ValidationReport {
                results: vec![ValidationResult::passed("TypeCheck", true)],
                validated_hashes: workspace.expected_hashes().clone(),
            })
        }
    }

    async fn complete_empty(
        coordinated: bool,
    ) -> (
        WorkflowResult,
        Arc<CountingValidation>,
        Arc<InMemoryRepository>,
    ) {
        let repo = baseline_repo().await;
        let validation = Arc::new(CountingValidation::default());
        let driver = TransactionalWorkflowDriver::new(repo.clone(), validation.clone());
        let result = driver
            .complete_task(
                &task(),
                AgentId::new(),
                SnapshotId::new(),
                super::Proposed {
                    coordinated,
                    ..Default::default()
                },
                "the change is to return 2".into(),
                &WaitClock::default(),
            )
            .await
            .unwrap();
        (result, validation, repo)
    }

    /// I-083 S6: a compile error alone is retried; any other failed hard
    /// check still ends the task.
    #[test]
    fn only_a_compile_error_among_hard_failures_is_retried() {
        let failed = |name: &str| ValidationResult::failed(name, true, "x");
        let lint = ValidationResult::failed("Lint", false, "x");
        assert!(!super::fails_fatally(&[failed("TypeCheck")], false));
        assert!(super::fails_fatally(&[failed("SourcePolicy")], false));
        assert!(super::fails_fatally(
            &[failed("TypeCheck"), failed("UTF-8")],
            false
        ));
        assert!(!super::fails_fatally(&[lint], false));
        assert!(
            super::fails_fatally(&[failed("TypeCheck")], true),
            "a split task's step leaves it to its parent's re-plan"
        );
    }

    #[tokio::test]
    async fn a_worker_that_wrote_no_file_fails_files_written_softly_without_validating() {
        let (result, validation, _) = complete_empty(false).await;

        let WorkflowResult::ValidationFailed {
            results, is_fatal, ..
        } = result
        else {
            panic!("an empty change from a worker is refused: {result:?}");
        };
        assert!(!is_fatal, "the task retries with the check's feedback");
        assert_eq!(results.len(), 1, "{results:?}");
        let check = &results[0];
        assert_eq!(check.check_name, koteli_core::workflow::FILES_WRITTEN_CHECK);
        assert!(check.is_failed() && !check.is_hard, "{check:?}");
        let message = check.message.as_deref().unwrap_or_default();
        assert!(
            message.contains("no file was written") && message.contains("src/lib.rs"),
            "{message}"
        );
        assert_eq!(
            validation.0.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "the refusal costs no build"
        );
    }

    #[tokio::test]
    async fn a_coordinators_empty_change_commits_as_before() {
        let (result, validation, repo) = complete_empty(true).await;

        assert!(
            matches!(result, WorkflowResult::Committed { .. }),
            "its children committed their changes: {result:?}"
        );
        assert_eq!(validation.0.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(
            repo.read_file(Path::new("src/lib.rs")).await.unwrap(),
            b"before"
        );
    }

    /// Fails a hard check, as a type error would.
    struct FailingValidation;

    #[async_trait]
    impl ValidationPipeline for FailingValidation {
        async fn validate(
            &self,
            workspace: &WorkspaceView,
            _task: &Task,
            _waits: &WaitClock,
        ) -> Result<ValidationReport, SystemError> {
            Ok(ValidationReport {
                results: vec![ValidationResult::failed("TypeCheck", true, "type error")],
                validated_hashes: workspace.expected_hashes().clone(),
            })
        }
    }

    async fn staged_fixture() -> (Arc<InMemoryRepository>, FileChange) {
        let repo = Arc::new(InMemoryRepository::new());
        repo.write_file(Path::new("src/lib.rs"), b"before")
            .await
            .unwrap();
        let change = FileChange {
            path: "src/lib.rs".into(),
            old_hash: Some(content_hash(b"before")),
            new_content: b"from the sub-task".to_vec(),
            change_type: ChangeType::Modify,
        };
        (repo, change)
    }

    /// Keeps what each rejection handed over.
    #[derive(Default)]
    struct RememberedRejections(std::sync::Mutex<Vec<(TaskId, Vec<WrittenFile>)>>);

    impl RejectedChanges for RememberedRejections {
        fn rejected(&self, task: TaskId, files: &[WrittenFile]) {
            self.0.lock().unwrap().push((task, files.to_vec()));
        }
    }

    async fn complete_with(
        driver: &TransactionalWorkflowDriver,
        task: &Task,
        changes: Vec<FileChange>,
    ) -> WorkflowResult {
        driver
            .complete_task(
                task,
                AgentId::new(),
                SnapshotId::new(),
                changes.into(),
                "reason".into(),
                &WaitClock::default(),
            )
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn a_rejected_change_hands_each_files_before_and_after_to_the_listener() {
        let repo = baseline_repo().await;
        let rejections = Arc::new(RememberedRejections::default());
        let driver = TransactionalWorkflowDriver::new(repo.clone(), Arc::new(FailingValidation))
            .with_rejections(rejections.clone());
        let mut rejected = task();
        rejected.context_refs.push(ContextRef {
            kind: ContextKind::File,
            id: "src/new.rs".into(),
            scope: Scope::ReadWrite,
        });
        let mut changes = modify_lib(b"before", b"after");
        changes.push(FileChange {
            path: "src/new.rs".into(),
            old_hash: None,
            new_content: b"fresh".to_vec(),
            change_type: ChangeType::Create,
        });

        let result = complete_with(&driver, &rejected, changes).await;

        assert!(matches!(result, WorkflowResult::ValidationFailed { .. }));
        let handed = rejections.0.lock().unwrap().clone();
        assert_eq!(
            handed,
            vec![(
                rejected.id,
                vec![
                    WrittenFile {
                        path: "src/lib.rs".into(),
                        before: Some(b"before".to_vec()),
                        after: Some(b"after".to_vec()),
                    },
                    WrittenFile {
                        path: "src/new.rs".into(),
                        before: None,
                        after: Some(b"fresh".to_vec()),
                    },
                ]
            )]
        );
    }

    #[tokio::test]
    async fn an_accepted_change_hands_nothing_to_the_listener() {
        let repo = baseline_repo().await;
        let rejections = Arc::new(RememberedRejections::default());
        let driver =
            TransactionalWorkflowDriver::new(repo.clone(), Arc::new(BaselineValidationPipeline))
                .with_rejections(rejections.clone());

        let result = complete_with(&driver, &task(), modify_lib(b"before", b"after")).await;

        assert!(
            matches!(result, WorkflowResult::Committed { .. }),
            "{result:?}"
        );
        assert!(rejections.0.lock().unwrap().is_empty());
    }

    /// Records the paths of each workspace it validated, and, like the
    /// real pipeline's `Semantic` check, fails a path the task may not write.
    #[derive(Default)]
    struct RecordingValidation(std::sync::Mutex<Vec<Vec<String>>>);

    #[async_trait]
    impl ValidationPipeline for RecordingValidation {
        async fn validate(
            &self,
            workspace: &WorkspaceView,
            task: &Task,
            _waits: &WaitClock,
        ) -> Result<ValidationReport, SystemError> {
            let mut paths: Vec<String> = workspace
                .changes()
                .iter()
                .map(|change| change.path.clone())
                .collect();
            paths.sort();
            let outside = paths
                .iter()
                .find(|path| !task.can_write_path(Path::new(path.as_str())))
                .cloned();
            self.0.lock().unwrap().push(paths);
            let result = match outside {
                Some(path) => ValidationResult::failed(
                    "Semantic",
                    true,
                    format!("out-of-scope write attempted: {path}"),
                ),
                None => ValidationResult::passed("Semantic", true),
            };
            Ok(ValidationReport {
                results: vec![result],
                validated_hashes: workspace.expected_hashes().clone(),
            })
        }
    }

    /// A step that waits for an earlier step of its split task read that
    /// step's staged change: its reads hold, and it is validated with that
    /// change, while only its own change is staged (I-051 S4b).
    #[tokio::test]
    async fn a_waiting_step_is_checked_against_the_changes_it_waits_for() {
        let repo = Arc::new(InMemoryRepository::new());
        repo.write_file(Path::new("src/defs.rs"), b"old defs")
            .await
            .unwrap();
        repo.write_file(Path::new("src/user.rs"), b"user")
            .await
            .unwrap();
        let staging = Arc::new(koteli_core::staging::StagingRegistry::default());
        let definer = task();
        staging.expect(definer.id);
        assert!(staging.stage(
            definer.id,
            vec![FileChange {
                path: "src/defs.rs".into(),
                old_hash: Some(content_hash(b"old defs")),
                new_content: b"new defs".to_vec(),
                change_type: ChangeType::Modify,
            }]
        ));
        let mut user = task();
        user.context_refs[0].id = "src/user.rs".into();
        user.dependencies = vec![definer.id];
        staging.expect(user.id);
        let validation = Arc::new(RecordingValidation::default());
        let driver = TransactionalWorkflowDriver::new(repo.clone(), validation.clone())
            .with_staging(staging.clone());
        let proposed = koteli_core::workflow::Proposed {
            changes: vec![FileChange {
                path: "src/user.rs".into(),
                old_hash: Some(content_hash(b"user")),
                new_content: b"uses new defs".to_vec(),
                change_type: ChangeType::Modify,
            }],
            reads: vec![koteli_core::repository::FileRead {
                path: "src/defs.rs".into(),
                hash: content_hash(b"new defs"),
            }],
            ..Default::default()
        };

        let result = driver
            .complete_task(
                &user,
                AgentId::new(),
                SnapshotId::new(),
                proposed,
                "reason".into(),
                &WaitClock::default(),
            )
            .await
            .unwrap();

        assert!(
            matches!(result, WorkflowResult::Staged { .. }),
            "{result:?}"
        );
        assert_eq!(
            *validation.0.lock().unwrap(),
            vec![vec!["src/defs.rs".to_owned(), "src/user.rs".to_owned()]]
        );
        let own = staging.take(user.id).expect("its change is staged");
        assert_eq!(own.len(), 1, "only its own file");
        assert_eq!(own[0].path, "src/user.rs");
        assert_eq!(
            repo.read_file(Path::new("src/defs.rs")).await.unwrap(),
            b"old defs"
        );
    }

    /// A step later steps wait for passes with a failed hard check, kept as
    /// information; the split task's combined change is checked later.
    #[tokio::test]
    async fn a_waited_on_step_stages_with_its_hard_failure_deferred() {
        for deferred in [true, false] {
            let (repo, change) = staged_fixture().await;
            let staging = Arc::new(koteli_core::staging::StagingRegistry::default());
            let step = task();
            staging.expect(step.id);
            if deferred {
                staging.defer(step.id);
            }
            let driver = TransactionalWorkflowDriver::new(repo, Arc::new(FailingValidation))
                .with_staging(staging);

            let result = driver
                .complete_task(
                    &step,
                    AgentId::new(),
                    SnapshotId::new(),
                    vec![change].into(),
                    "reason".into(),
                    &WaitClock::default(),
                )
                .await
                .unwrap();

            match (deferred, result) {
                (true, WorkflowResult::Staged { checks }) => {
                    let type_check = checks
                        .iter()
                        .find(|check| check.check_name == "TypeCheck")
                        .unwrap();
                    assert_eq!(type_check.status, ValidationStatus::Skipped);
                    assert_eq!(
                        type_check.message.as_deref(),
                        Some("deferred to the split task's combined check: type error")
                    );
                }
                (false, WorkflowResult::ValidationFailed { .. }) => {}
                (deferred, result) => panic!("deferred {deferred}: {result:?}"),
            }
        }
    }

    #[tokio::test]
    async fn an_expected_sub_task_change_is_staged_and_the_project_is_unchanged() {
        let (repo, change) = staged_fixture().await;
        let staging = Arc::new(koteli_core::staging::StagingRegistry::default());
        let child = task();
        staging.expect(child.id);
        let driver =
            TransactionalWorkflowDriver::new(repo.clone(), Arc::new(BaselineValidationPipeline))
                .with_staging(staging.clone());

        let result = driver
            .complete_task(
                &child,
                AgentId::new(),
                SnapshotId::new(),
                vec![change.clone()].into(),
                "reason".into(),
                &WaitClock::default(),
            )
            .await
            .unwrap();

        let WorkflowResult::Staged { checks } = result else {
            panic!("an expected sub-task stages: {result:?}");
        };
        let staged = checks.last().unwrap();
        assert_eq!(staged.check_name, koteli_core::staging::STAGED_CHECK);
        assert_eq!(staged.status, ValidationStatus::Passed);
        assert!(!staged.is_hard);
        assert_eq!(
            repo.read_file(Path::new("src/lib.rs")).await.unwrap(),
            b"before"
        );
        let taken = staging.take(child.id).expect("the staged change");
        assert_eq!(taken.len(), 1);
        assert_eq!(taken[0].new_content, change.new_content);
        assert_eq!(taken[0].old_hash, change.old_hash);
    }

    #[tokio::test]
    async fn a_task_nobody_expects_commits_with_staging_on() {
        let (repo, change) = staged_fixture().await;
        let staging = Arc::new(koteli_core::staging::StagingRegistry::default());
        let driver =
            TransactionalWorkflowDriver::new(repo.clone(), Arc::new(BaselineValidationPipeline))
                .with_staging(staging);

        let result = driver
            .complete_task(
                &task(),
                AgentId::new(),
                SnapshotId::new(),
                vec![change].into(),
                "reason".into(),
                &WaitClock::default(),
            )
            .await
            .unwrap();

        assert!(
            matches!(result, WorkflowResult::Committed { .. }),
            "{result:?}"
        );
        assert_eq!(
            repo.read_file(Path::new("src/lib.rs")).await.unwrap(),
            b"from the sub-task"
        );
    }

    #[tokio::test]
    async fn an_expected_sub_task_that_fails_a_check_stages_nothing() {
        let (repo, change) = staged_fixture().await;
        let staging = Arc::new(koteli_core::staging::StagingRegistry::default());
        let child = task();
        staging.expect(child.id);
        let driver = TransactionalWorkflowDriver::new(repo.clone(), Arc::new(FailingValidation))
            .with_staging(staging.clone());

        let result = driver
            .complete_task(
                &child,
                AgentId::new(),
                SnapshotId::new(),
                vec![change].into(),
                "reason".into(),
                &WaitClock::default(),
            )
            .await
            .unwrap();

        assert!(
            matches!(result, WorkflowResult::ValidationFailed { .. }),
            "{result:?}"
        );
        assert!(staging.take(child.id).is_none());
        assert_eq!(
            repo.read_file(Path::new("src/lib.rs")).await.unwrap(),
            b"before"
        );
    }

    /// A gate that answers with `decision` and counts how often it is asked.
    struct ScriptedGate {
        decision: GateDecision,
        asked: std::sync::atomic::AtomicUsize,
        /// Why it was last asked.
        need: std::sync::Mutex<Option<ApprovalNeed>>,
    }

    impl ScriptedGate {
        fn new(decision: GateDecision) -> Arc<Self> {
            Arc::new(Self {
                decision,
                asked: std::sync::atomic::AtomicUsize::new(0),
                need: std::sync::Mutex::new(None),
            })
        }

        fn asked(&self) -> usize {
            self.asked.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    #[async_trait]
    impl CompletionGate for ScriptedGate {
        async fn decide(
            &self,
            _task: &Task,
            verification: &Verification,
            _checks: &[ValidationResult],
            need: &ApprovalNeed,
        ) -> GateDecision {
            assert_eq!(verification.state, VerificationState::Partial);
            self.asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            *self.need.lock().unwrap() = Some(need.clone());
            self.decision.clone()
        }
    }

    fn high_risk() -> Task {
        let mut task = task();
        task.brief.risk =
            RiskAssessment::from_factors(vec![RiskFactor::SecuritySensitive("src/lib.rs".into())]);
        task
    }

    async fn complete(driver: &TransactionalWorkflowDriver, task: &Task) -> WorkflowResult {
        driver
            .complete_task(
                task,
                AgentId::new(),
                SnapshotId::new(),
                modify_lib(b"before", b"after").into(),
                "reason".into(),
                &WaitClock::default(),
            )
            .await
            .unwrap()
    }

    async fn baseline_repo() -> Arc<InMemoryRepository> {
        let repo = Arc::new(InMemoryRepository::new());
        repo.write_file(Path::new("src/lib.rs"), b"before")
            .await
            .unwrap();
        repo
    }

    fn gate_result(checks: &[ValidationResult]) -> &ValidationResult {
        checks
            .iter()
            .find(|check| check.check_name == GATE_CHECK)
            .expect("the gate records its decision")
    }

    #[tokio::test]
    async fn an_approved_high_risk_change_below_verified_commits() {
        let repo = baseline_repo().await;
        let gate = ScriptedGate::new(GateDecision::Approved {
            by: "a human".into(),
        });
        let driver =
            TransactionalWorkflowDriver::new(repo.clone(), Arc::new(BaselineValidationPipeline))
                .with_gate(gate.clone());

        let WorkflowResult::Committed { checks, .. } = complete(&driver, &high_risk()).await else {
            panic!("an approved change commits");
        };
        assert_eq!(gate.asked(), 1);
        let approval = gate_result(&checks);
        assert_eq!(approval.status, ValidationStatus::Passed);
        assert_eq!(
            approval.message.as_deref(),
            Some("approved by a human at PARTIAL")
        );
        assert_eq!(
            repo.read_file(Path::new("src/lib.rs")).await.unwrap(),
            b"after"
        );
    }

    /// Approves after a moment, noting whether its wait was marked.
    struct WaitObservingGate {
        waits: WaitClock,
        marked: std::sync::atomic::AtomicBool,
    }

    #[async_trait]
    impl CompletionGate for WaitObservingGate {
        async fn decide(
            &self,
            _task: &Task,
            _verification: &Verification,
            _checks: &[ValidationResult],
            _need: &ApprovalNeed,
        ) -> GateDecision {
            self.marked
                .store(self.waits.is_waiting(), std::sync::atomic::Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(20)).await;
            GateDecision::Approved {
                by: "a human".into(),
            }
        }
    }

    #[tokio::test]
    async fn the_gate_question_is_a_human_wait_and_is_timed() {
        let repo = baseline_repo().await;
        let waits = WaitClock::default();
        let gate = Arc::new(WaitObservingGate {
            waits: waits.clone(),
            marked: std::sync::atomic::AtomicBool::new(false),
        });
        let driver =
            TransactionalWorkflowDriver::new(repo.clone(), Arc::new(BaselineValidationPipeline))
                .with_gate(gate.clone());

        let result = driver
            .complete_task(
                &high_risk(),
                AgentId::new(),
                SnapshotId::new(),
                modify_lib(b"before", b"after").into(),
                "reason".into(),
                &waits,
            )
            .await
            .unwrap();

        assert!(gate.marked.load(std::sync::atomic::Ordering::SeqCst));
        assert!(!waits.is_waiting(), "the wait ends with the answer");
        assert!(waits.waited() >= Duration::from_millis(20));
        let WorkflowResult::Committed { checks, .. } = result else {
            panic!("an approved change commits");
        };
        assert!(gate_result(&checks).run.as_ref().unwrap().duration_ms >= 20);
    }

    /// Every task's plan scores the same.
    struct FixedScore(u16);

    impl TaskScores for FixedScore {
        fn complexity(&self, _task: TaskId) -> Option<Complexity> {
            Some(Complexity {
                thousandths: self.0,
                tier: ModelTier::for_score(self.0),
                factors: Vec::new(),
            })
        }
    }

    fn scored_driver(
        repo: Arc<InMemoryRepository>,
        gate: Arc<ScriptedGate>,
        score: u16,
    ) -> TransactionalWorkflowDriver {
        TransactionalWorkflowDriver::new(repo, Arc::new(BaselineValidationPipeline))
            .with_gate(gate)
            .with_scores(Arc::new(FixedScore(score)))
    }

    #[tokio::test]
    async fn a_low_risk_change_scoring_0_80_below_verified_asks_and_names_its_score() {
        let repo = baseline_repo().await;
        let gate = ScriptedGate::new(GateDecision::Approved {
            by: "a human".into(),
        });
        let driver = scored_driver(repo.clone(), gate.clone(), 850);

        let WorkflowResult::Committed { checks, .. } = complete(&driver, &task()).await else {
            panic!("an approved change commits");
        };
        assert_eq!(gate.asked(), 1);
        let need = gate.need.lock().unwrap().clone().unwrap();
        assert!(!need.high_risk);
        assert_eq!(
            need.complexity.map(|complexity| complexity.thousandths),
            Some(850)
        );
        assert_eq!(
            gate_result(&checks).message.as_deref(),
            Some("approved by a human at PARTIAL for a change scoring 0.85")
        );
    }

    #[tokio::test]
    async fn a_refused_high_scoring_change_says_its_score_and_is_not_committed() {
        let repo = baseline_repo().await;
        let gate = ScriptedGate::new(GateDecision::Refused {
            reason: "denied".into(),
        });
        let driver = scored_driver(repo.clone(), gate.clone(), 850);

        let WorkflowResult::ValidationFailed {
            results, is_fatal, ..
        } = complete(&driver, &task()).await
        else {
            panic!("a refused change does not commit");
        };
        assert!(is_fatal);
        assert_eq!(
            gate_result(&results).message.as_deref(),
            Some("change scoring 0.85 (powerful) at PARTIAL not approved: denied")
        );
        assert_eq!(
            repo.read_file(Path::new("src/lib.rs")).await.unwrap(),
            b"before"
        );
    }

    #[tokio::test]
    async fn a_low_risk_change_scoring_below_0_80_is_not_asked_about() {
        let repo = baseline_repo().await;
        let gate = ScriptedGate::new(GateDecision::Refused {
            reason: "must not be asked".into(),
        });
        let driver = scored_driver(repo.clone(), gate.clone(), 799);

        let WorkflowResult::Committed { checks, .. } = complete(&driver, &task()).await else {
            panic!("a change below the line commits unasked");
        };
        assert_eq!(gate.asked(), 0);
        assert!(checks.iter().all(|check| check.check_name != GATE_CHECK));
    }

    #[tokio::test]
    async fn a_refused_high_risk_change_fails_fatally_and_is_not_committed() {
        let repo = baseline_repo().await;
        let gate = ScriptedGate::new(GateDecision::Refused {
            reason: "denied".into(),
        });
        let driver =
            TransactionalWorkflowDriver::new(repo.clone(), Arc::new(BaselineValidationPipeline))
                .with_gate(gate.clone());

        let WorkflowResult::ValidationFailed {
            results, is_fatal, ..
        } = complete(&driver, &high_risk()).await
        else {
            panic!("a refused change does not commit");
        };
        assert!(is_fatal, "a retry would meet the same answer");
        let refusal = gate_result(&results);
        assert_eq!(refusal.status, ValidationStatus::Failed);
        assert_eq!(
            refusal.message.as_deref(),
            Some("high-risk change at PARTIAL not approved: denied")
        );
        assert_eq!(
            repo.read_file(Path::new("src/lib.rs")).await.unwrap(),
            b"before"
        );
    }

    #[tokio::test]
    async fn with_no_gate_a_high_risk_change_below_verified_is_refused() {
        let repo = baseline_repo().await;
        let driver =
            TransactionalWorkflowDriver::new(repo.clone(), Arc::new(BaselineValidationPipeline));

        let WorkflowResult::ValidationFailed { results, .. } =
            complete(&driver, &high_risk()).await
        else {
            panic!("no one could approve the change");
        };
        assert!(
            gate_result(&results)
                .message
                .as_deref()
                .is_some_and(|message| message.ends_with(NO_APPROVER))
        );
    }

    #[tokio::test]
    async fn a_change_that_is_not_high_risk_never_asks_the_gate() {
        let repo = baseline_repo().await;
        let gate = ScriptedGate::new(GateDecision::Refused {
            reason: "denied".into(),
        });
        let driver =
            TransactionalWorkflowDriver::new(repo.clone(), Arc::new(BaselineValidationPipeline))
                .with_gate(gate.clone());

        let WorkflowResult::Committed { checks, .. } = complete(&driver, &task()).await else {
            panic!("a low-risk change merges below VERIFIED");
        };
        assert_eq!(gate.asked(), 0);
        assert!(checks.iter().all(|check| check.check_name != GATE_CHECK));
    }

    /// A task on the directory `src/`, assessed as delegation does.
    fn broad() -> Task {
        let mut task = task();
        task.context_refs[0].id = "src/".into();
        task.brief.risk = koteli_core::task_risk::assess(&task);
        task
    }

    fn create(path: &str) -> Vec<FileChange> {
        vec![FileChange {
            path: path.into(),
            old_hash: None,
            new_content: b"new".to_vec(),
            change_type: ChangeType::Create,
        }]
    }

    async fn complete_broad(gate: Arc<ScriptedGate>, changes: Vec<FileChange>) -> WorkflowResult {
        let driver = TransactionalWorkflowDriver::new(
            baseline_repo().await,
            Arc::new(BaselineValidationPipeline),
        )
        .with_gate(gate);
        driver
            .complete_task(
                &broad(),
                AgentId::new(),
                SnapshotId::new(),
                changes.into(),
                "reason".into(),
                &WaitClock::default(),
            )
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn a_broad_change_that_writes_a_high_risk_file_asks_the_gate() {
        let gate = ScriptedGate::new(GateDecision::Approved {
            by: "a human".into(),
        });

        let result = complete_broad(gate.clone(), create("src/auth/session.rs")).await;

        assert!(matches!(result, WorkflowResult::Committed { .. }));
        assert_eq!(
            gate.asked(),
            1,
            "the written file made the change high-risk"
        );
    }

    #[tokio::test]
    async fn a_rejected_change_reports_the_risk_its_files_raised() {
        let refusing = || {
            ScriptedGate::new(GateDecision::Refused {
                reason: "denied".into(),
            })
        };

        let WorkflowResult::ValidationFailed { raised_risk, .. } =
            complete_broad(refusing(), create("src/auth/session.rs")).await
        else {
            panic!("the refused change is rejected");
        };
        let raised = raised_risk.expect("the written file raised the risk");
        assert_eq!(raised.level, koteli_shared::task::RiskLevel::High);
        assert!(raised.level > broad().brief.risk.level);

        let driver = TransactionalWorkflowDriver::new(
            baseline_repo().await,
            Arc::new(BaselineValidationPipeline),
        )
        .with_gate(refusing());
        let WorkflowResult::ValidationFailed { raised_risk, .. } =
            complete(&driver, &high_risk()).await
        else {
            panic!("the refused change is rejected");
        };
        assert_eq!(raised_risk, None, "its targets already declared the risk");
    }

    #[tokio::test]
    async fn a_broad_change_that_writes_plain_files_does_not_ask_the_gate() {
        let gate = ScriptedGate::new(GateDecision::Refused {
            reason: "denied".into(),
        });

        let result = complete_broad(gate.clone(), create("src/util.rs")).await;

        assert!(matches!(result, WorkflowResult::Committed { .. }));
        assert_eq!(gate.asked(), 0);
    }

    #[tokio::test]
    async fn workflow_rejects_hash_drift_before_commit() {
        let repo = Arc::new(InMemoryRepository::new());
        repo.write_file(Path::new("src/lib.rs"), b"original")
            .await
            .unwrap();
        let driver =
            TransactionalWorkflowDriver::new(repo.clone(), Arc::new(HashMismatchValidation));

        let result = driver
            .complete_task(
                &task(),
                AgentId::new(),
                SnapshotId::new(),
                vec![FileChange {
                    path: "src/lib.rs".into(),
                    old_hash: Some(content_hash(b"original")),
                    new_content: b"changed".to_vec(),
                    change_type: ChangeType::Modify,
                }]
                .into(),
                "reason".into(),
                &WaitClock::default(),
            )
            .await;

        assert!(matches!(result, Err(SystemError::Internal(_))));
        assert_eq!(
            repo.read_file(Path::new("src/lib.rs")).await.unwrap(),
            b"original"
        );
    }

    #[tokio::test]
    async fn command_validation_commits_the_exact_validated_overlay() {
        let (project, repo) = rust_repository();
        let driver = TransactionalWorkflowDriver::new(
            repo.clone(),
            command_validation(project.path().into()),
        );
        let validated_content = b"pub fn value() -> u8 { 2 }\n";

        let result = driver
            .complete_task(
                &task(),
                AgentId::new(),
                SnapshotId::new(),
                vec![FileChange {
                    path: "src/lib.rs".into(),
                    old_hash: Some(content_hash(b"pub fn value() -> u8 { 1 }\n")),
                    new_content: validated_content.to_vec(),
                    change_type: ChangeType::Modify,
                }]
                .into(),
                "validated overlay".into(),
                &WaitClock::default(),
            )
            .await
            .unwrap();

        assert!(matches!(result, WorkflowResult::Committed { .. }));
        let committed = repo.read_file(Path::new("src/lib.rs")).await.unwrap();
        assert_eq!(committed, validated_content);
        assert_eq!(content_hash(&committed), content_hash(validated_content));
    }

    #[tokio::test]
    async fn command_validation_failure_leaves_repository_unchanged() {
        let (project, repo) = rust_repository();
        let driver = TransactionalWorkflowDriver::new(
            repo.clone(),
            command_validation(project.path().into()),
        );

        let result = driver
            .complete_task(
                &task(),
                AgentId::new(),
                SnapshotId::new(),
                vec![FileChange {
                    path: "src/lib.rs".into(),
                    old_hash: Some(content_hash(b"pub fn value() -> u8 { 1 }\n")),
                    new_content: b"pub fn value( {\n".to_vec(),
                    change_type: ChangeType::Modify,
                }]
                .into(),
                "broken overlay".into(),
                &WaitClock::default(),
            )
            .await
            .unwrap();

        assert!(matches!(result, WorkflowResult::ValidationFailed { .. }));
        assert_eq!(
            repo.read_file(Path::new("src/lib.rs")).await.unwrap(),
            b"pub fn value() -> u8 { 1 }\n"
        );
    }
    #[tokio::test]
    async fn aborted_caller_does_not_interrupt_commit_and_quiesce_waits_for_it() {
        let repo = Arc::new(GatedCommitRepository::new());
        repo.write_file(Path::new("src/lib.rs"), b"before")
            .await
            .unwrap();
        let driver = Arc::new(TransactionalWorkflowDriver::new(
            repo.clone(),
            Arc::new(BaselineValidationPipeline),
        ));

        let caller = tokio::spawn({
            let driver = driver.clone();
            async move {
                driver
                    .complete_task(
                        &task(),
                        AgentId::new(),
                        SnapshotId::new(),
                        modify_lib(b"before", b"after").into(),
                        "reason".into(),
                        &WaitClock::default(),
                    )
                    .await
            }
        });
        repo.entered.notified().await;
        caller.abort();
        assert!(caller.await.unwrap_err().is_cancelled());

        let quiesce = tokio::spawn({
            let driver = driver.clone();
            async move { driver.quiesce().await }
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(
            !quiesce.is_finished(),
            "quiesce must wait for the in-flight commit"
        );

        repo.release.notify_one();
        quiesce.await.unwrap();
        assert_eq!(
            repo.read_file(Path::new("src/lib.rs")).await.unwrap(),
            b"after"
        );
    }

    #[tokio::test]
    async fn quiesced_driver_refuses_new_commits() {
        let repo = Arc::new(InMemoryRepository::new());
        repo.write_file(Path::new("src/lib.rs"), b"before")
            .await
            .unwrap();
        let driver =
            TransactionalWorkflowDriver::new(repo.clone(), Arc::new(BaselineValidationPipeline));
        driver.quiesce().await;

        let result = driver
            .complete_task(
                &task(),
                AgentId::new(),
                SnapshotId::new(),
                modify_lib(b"before", b"after").into(),
                "reason".into(),
                &WaitClock::default(),
            )
            .await;

        assert!(matches!(result, Err(SystemError::Internal(_))));
        assert_eq!(
            repo.read_file(Path::new("src/lib.rs")).await.unwrap(),
            b"before"
        );
    }

    /// Validates as [`BaselineValidationPipeline`] does, counting its runs,
    /// and on each run writes `during` into `repo` as another commit would.
    struct ConcurrentWriteValidation {
        repo: Arc<InMemoryRepository>,
        during: Option<(&'static str, &'static [u8])>,
        runs: std::sync::atomic::AtomicUsize,
    }

    #[async_trait]
    impl ValidationPipeline for ConcurrentWriteValidation {
        async fn validate(
            &self,
            workspace: &WorkspaceView,
            task: &Task,
            waits: &WaitClock,
        ) -> Result<ValidationReport, SystemError> {
            self.runs.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if let Some((path, content)) = self.during {
                self.repo
                    .write_file(Path::new(path), content)
                    .await
                    .unwrap();
            }
            BaselineValidationPipeline
                .validate(workspace, task, waits)
                .await
        }
    }

    /// A repository holding `src/lib.rs` and `src/api.rs`, and a driver over
    /// it whose validation writes `during`.
    async fn reads_fixture(
        during: Option<(&'static str, &'static [u8])>,
    ) -> (
        Arc<InMemoryRepository>,
        Arc<ConcurrentWriteValidation>,
        TransactionalWorkflowDriver,
    ) {
        let repo = Arc::new(InMemoryRepository::new());
        repo.write_file(Path::new("src/lib.rs"), b"before")
            .await
            .unwrap();
        repo.write_file(Path::new("src/api.rs"), b"api v1")
            .await
            .unwrap();
        let validation = Arc::new(ConcurrentWriteValidation {
            repo: repo.clone(),
            during,
            runs: Default::default(),
        });
        let driver = TransactionalWorkflowDriver::new(repo.clone(), validation.clone());
        (repo, validation, driver)
    }

    fn reading(paths: &[(&str, &[u8])]) -> super::Proposed {
        super::Proposed {
            world_version: None,
            changes: modify_lib(b"before", b"after"),
            reads: paths
                .iter()
                .map(|(path, content)| koteli_core::repository::FileRead {
                    path: (*path).to_owned(),
                    hash: content_hash(content),
                })
                .collect(),
            bases: Default::default(),
            coordinated: false,
            assumptions: Vec::new(),
        }
    }

    async fn propose(
        driver: &TransactionalWorkflowDriver,
        proposed: super::Proposed,
    ) -> WorkflowResult {
        driver
            .complete_task(
                &task(),
                AgentId::new(),
                SnapshotId::new(),
                proposed,
                "reason".into(),
                &WaitClock::default(),
            )
            .await
            .unwrap()
    }

    /// The failed checks of `result`, by name, with whether it is fatal.
    fn failed(result: &WorkflowResult) -> (Vec<(String, Option<String>)>, bool) {
        match result {
            WorkflowResult::ValidationFailed {
                results, is_fatal, ..
            } => (
                results
                    .iter()
                    .filter(|result| result.is_failed())
                    .map(|result| (result.check_name.clone(), result.message.clone()))
                    .collect(),
                *is_fatal,
            ),
            WorkflowResult::Committed { .. } | WorkflowResult::Staged { .. } => {
                panic!("accepted: {result:?}")
            }
        }
    }

    /// The world each call sees, in turn; the last repeats.
    struct SuccessiveEntities(std::sync::Mutex<Vec<(u64, koteli_core::world::EntityTable)>>);

    #[async_trait]
    impl koteli_core::assumption::EntityLookup for SuccessiveEntities {
        async fn entities_now(
            &self,
        ) -> Result<(u64, koteli_core::world::EntityTable), koteli_core::world::WorldError>
        {
            let mut seen = self.0.lock().unwrap();
            Ok(if seen.len() > 1 {
                seen.remove(0)
            } else {
                seen[0].clone()
            })
        }
    }

    /// A world at `now` whose `rust:src/api.rs::api#function` last changed
    /// at `version`.
    fn api_at(now: u64, version: u64) -> (u64, koteli_core::world::EntityTable) {
        let mut table = koteli_core::world::EntityTable::default();
        table.entities.insert(
            "rust:src/api.rs::api#function".into(),
            koteli_core::world::EntityRecord {
                kind: koteli_core::world::EntityKind::RustSymbol,
                path: "src/api.rs".into(),
                span: None,
                hash: format!("h{version}"),
                version,
            },
        );
        (now, table)
    }

    fn assuming_api(state: koteli_core::assumption::AssumptionState) -> super::Proposed {
        let mut proposed = reading(&[]);
        proposed.assumptions = vec![koteli_core::assumption::Assumption {
            id: "t-a1".into(),
            entity: "rust:src/api.rs::api#function".into(),
            statement: "returns u32".into(),
            world_version: 3,
            entity_version: 2,
            state,
            from_task: None,
            from_step: None,
        }];
        proposed
    }

    #[tokio::test]
    async fn a_change_resting_on_a_changed_assumption_is_refused_and_retried() {
        use koteli_core::assumption::AssumptionState;
        use std::sync::atomic::Ordering::SeqCst;
        let cases = [
            // Invalidated and never restated: refused before validation.
            (
                vec![api_at(5, 5)],
                AssumptionState::Invalidated {
                    invalidated_at: 5,
                    by: Some("task t2".into()),
                },
                0,
                "v5",
            ),
            // Open, but its definition changed with no notice: refused
            // before validation by comparing versions.
            (vec![api_at(4, 4)], AssumptionState::Open, 0, "v4"),
            // Open while validated, changed by a commit before the lock.
            (
                vec![api_at(3, 2), api_at(6, 6)],
                AssumptionState::Open,
                1,
                "v6",
            ),
        ];
        for (worlds, state, validated, at) in cases {
            let (repo, validation, driver) = reads_fixture(None).await;
            let driver = driver
                .with_entity_lookup(Arc::new(SuccessiveEntities(std::sync::Mutex::new(worlds))));

            let result = propose(&driver, assuming_api(state)).await;

            let (failed, is_fatal) = failed(&result);
            assert!(!is_fatal, "the retry restates or withdraws it");
            assert_eq!(failed.len(), 1, "{failed:?}");
            assert_eq!(failed[0].0, super::ASSUMPTIONS_CHECK);
            let message = failed[0].1.as_deref().unwrap();
            assert!(
                message.contains(&format!(
                    "src/api.rs::api#function \"returns u32\" (changed at world {at}"
                )),
                "{message}"
            );
            assert_eq!(validation.runs.load(SeqCst), validated);
            assert_eq!(
                repo.read_file(Path::new("src/lib.rs")).await.unwrap(),
                b"before"
            );
        }
    }

    #[tokio::test]
    async fn a_change_whose_assumptions_hold_or_were_withdrawn_commits() {
        use koteli_core::assumption::AssumptionState;
        for (world, state) in [
            (api_at(3, 2), AssumptionState::Open),
            (api_at(9, 9), AssumptionState::Withdrawn),
        ] {
            let (repo, _, driver) = reads_fixture(None).await;
            let driver = driver.with_entity_lookup(Arc::new(SuccessiveEntities(
                std::sync::Mutex::new(vec![world]),
            )));

            let result = propose(&driver, assuming_api(state)).await;

            assert!(
                matches!(result, WorkflowResult::Committed { .. }),
                "{result:?}"
            );
            assert_eq!(
                repo.read_file(Path::new("src/lib.rs")).await.unwrap(),
                b"after"
            );
        }
    }

    #[tokio::test]
    async fn a_change_whose_reads_still_hold_commits() {
        let (repo, _, driver) = reads_fixture(None).await;

        let result = propose(&driver, reading(&[("src/api.rs", b"api v1")])).await;

        assert!(
            matches!(result, WorkflowResult::Committed { .. }),
            "{result:?}"
        );
        assert_eq!(
            repo.read_file(Path::new("src/lib.rs")).await.unwrap(),
            b"after"
        );
    }

    #[tokio::test]
    async fn a_change_made_from_files_that_moved_on_is_retried_unvalidated() {
        let (repo, validation, driver) = reads_fixture(None).await;
        repo.write_file(Path::new("src/api.rs"), b"api v2")
            .await
            .unwrap();

        let result = propose(
            &driver,
            reading(&[("src/api.rs", b"api v1"), ("src/gone.rs", b"was here")]),
        )
        .await;

        let (failed, is_fatal) = failed(&result);
        assert!(!is_fatal, "a fresh attempt reads the files again");
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].0, super::READS_CHECK);
        let message = failed[0].1.as_deref().unwrap();
        assert!(message.contains("src/api.rs, src/gone.rs"), "{message}");
        assert_eq!(validation.runs.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert_eq!(
            repo.read_file(Path::new("src/lib.rs")).await.unwrap(),
            b"before"
        );
    }

    #[tokio::test]
    async fn a_read_file_changed_during_validation_stops_the_commit() {
        let (repo, validation, driver) = reads_fixture(Some(("src/api.rs", b"api v2"))).await;

        let result = propose(&driver, reading(&[("src/api.rs", b"api v1")])).await;

        let (failed, is_fatal) = failed(&result);
        assert!(!is_fatal);
        assert_eq!(
            failed
                .iter()
                .map(|(name, _)| name.as_str())
                .collect::<Vec<_>>(),
            [super::READS_CHECK]
        );
        assert_eq!(validation.runs.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(
            repo.read_file(Path::new("src/lib.rs")).await.unwrap(),
            b"before"
        );
    }

    fn failed_names(result: &WorkflowResult) -> Vec<String> {
        failed(result).0.into_iter().map(|(name, _)| name).collect()
    }

    #[tokio::test]
    async fn a_change_to_a_written_file_that_moved_on_is_retried_unvalidated() {
        let (repo, validation, driver) = reads_fixture(None).await;
        repo.write_file(Path::new("src/lib.rs"), b"theirs")
            .await
            .unwrap();

        let result = propose(&driver, reading(&[])).await;

        let (failed, is_fatal) = failed(&result);
        assert!(
            !is_fatal,
            "a fresh attempt makes its change on the new version"
        );
        assert_eq!(failed.len(), 1, "{failed:?}");
        assert_eq!(failed[0].0, super::WRITES_CHECK);
        let message = failed[0].1.as_deref().unwrap();
        assert!(message.contains("src/lib.rs"), "{message}");
        assert_eq!(validation.runs.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert_eq!(
            repo.read_file(Path::new("src/lib.rs")).await.unwrap(),
            b"theirs"
        );
    }

    #[tokio::test]
    async fn moved_on_reads_and_writes_are_both_named() {
        let (repo, _, driver) = reads_fixture(None).await;
        repo.write_file(Path::new("src/lib.rs"), b"theirs")
            .await
            .unwrap();
        repo.write_file(Path::new("src/api.rs"), b"api v2")
            .await
            .unwrap();

        let result = propose(&driver, reading(&[("src/api.rs", b"api v1")])).await;

        assert_eq!(
            failed_names(&result),
            [super::READS_CHECK, super::WRITES_CHECK]
        );
    }

    #[tokio::test]
    async fn a_created_file_that_now_exists_fails_writes_unchanged() {
        // `src/lib.rs` exists in the fixture: someone created it first.
        let (_, validation, driver) = reads_fixture(None).await;

        let result = propose(
            &driver,
            super::Proposed {
                changes: vec![FileChange {
                    path: "src/lib.rs".into(),
                    old_hash: None,
                    new_content: b"mine".to_vec(),
                    change_type: ChangeType::Create,
                }],
                ..Default::default()
            },
        )
        .await;

        assert_eq!(failed_names(&result), [super::WRITES_CHECK]);
        assert_eq!(validation.runs.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_written_file_changed_during_validation_fails_and_keeps_the_checks() {
        let (repo, validation, driver) = reads_fixture(Some(("src/lib.rs", b"theirs"))).await;

        let result = propose(&driver, reading(&[])).await;

        let (failed, is_fatal) = failed(&result);
        assert!(!is_fatal);
        assert_eq!(
            failed
                .iter()
                .map(|(name, _)| name.as_str())
                .collect::<Vec<_>>(),
            [super::WRITES_CHECK]
        );
        let WorkflowResult::ValidationFailed { results, .. } = &result else {
            unreachable!()
        };
        assert!(
            results
                .iter()
                .any(|result| result.check_name == "TypeCheck" && !result.is_failed()),
            "the checks the change passed are kept: {results:?}"
        );
        assert_eq!(validation.runs.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(
            repo.read_file(Path::new("src/lib.rs")).await.unwrap(),
            b"theirs"
        );
    }

    /// Passes every read through, but refuses each commit as a conflict on
    /// `src/lib.rs`: an edit outside the daemon landing between the
    /// driver's last check and the write.
    struct ConflictingCommitRepository(InMemoryRepository);

    #[async_trait]
    impl Repository for ConflictingCommitRepository {
        async fn read_file(&self, path: &Path) -> Result<Vec<u8>, RepoError> {
            self.0.read_file(path).await
        }
        async fn write_file(&self, path: &Path, content: &[u8]) -> Result<(), RepoError> {
            self.0.write_file(path, content).await
        }
        async fn snapshot(&self, scope: &[PathBuf]) -> Result<RepoSnapshot, RepoError> {
            self.0.snapshot(scope).await
        }
        async fn propose_change(&self, proposal: ChangeProposal) -> Result<(), RepoError> {
            self.0.propose_change(proposal).await
        }
        async fn commit(&self, _proposal_id: ProposalId) -> Result<CommitId, RepoError> {
            Err(RepoError::MergeConflict {
                path: PathBuf::from("src/lib.rs"),
                details: "content changed since snapshot".into(),
            })
        }
        async fn rollback(&self, snapshot: RepoSnapshot) -> Result<(), RepoError> {
            self.0.rollback(snapshot).await
        }
        async fn exists(&self, path: &Path) -> Result<bool, RepoError> {
            self.0.exists(path).await
        }
        async fn glob(&self, pattern: &str) -> Result<Vec<PathBuf>, RepoError> {
            self.0.glob(pattern).await
        }
        async fn diff(
            &self,
            from: &SnapshotId,
            to: &SnapshotId,
        ) -> Result<Vec<FileChange>, RepoError> {
            self.0.diff(from, to).await
        }
    }

    #[tokio::test]
    async fn a_conflict_the_repository_finds_at_commit_is_a_failed_check_not_an_error() {
        let repo = ConflictingCommitRepository(InMemoryRepository::new());
        repo.write_file(Path::new("src/lib.rs"), b"before")
            .await
            .unwrap();
        let driver =
            TransactionalWorkflowDriver::new(Arc::new(repo), Arc::new(BaselineValidationPipeline));

        let result = driver
            .complete_task(
                &task(),
                AgentId::new(),
                SnapshotId::new(),
                reading(&[]),
                "reason".into(),
                &WaitClock::default(),
            )
            .await;

        let result = result.expect("a conflict is a check the runtime retries");
        let (failed, is_fatal) = failed(&result);
        assert!(!is_fatal);
        assert_eq!(failed.len(), 1, "{failed:?}");
        assert_eq!(failed[0].0, super::WRITES_CHECK);
        assert!(failed[0].1.as_deref().unwrap().contains("src/lib.rs"));
    }

    const BASE: &[u8] = b"fn a() {\n    1\n}\n\nfn b() {\n    2\n}\n";
    const OURS: &[u8] = b"fn a() {\n    10\n}\n\nfn b() {\n    2\n}\n";
    const THEIRS: &[u8] = b"fn a() {\n    1\n}\n\nfn b() {\n    20\n}\n";
    const MERGED: &[u8] = b"fn a() {\n    10\n}\n\nfn b() {\n    20\n}\n";

    /// A change of `src/lib.rs` from [`BASE`] to `ours`, with `base` kept
    /// as its version when given, while the project holds `theirs`.
    async fn merge_fixture(
        theirs: &'static [u8],
        during: Option<(&'static str, &'static [u8])>,
    ) -> (
        Arc<InMemoryRepository>,
        Arc<ConcurrentWriteValidation>,
        TransactionalWorkflowDriver,
    ) {
        let (repo, validation, driver) = reads_fixture(during).await;
        repo.write_file(Path::new("src/lib.rs"), theirs)
            .await
            .unwrap();
        (repo, validation, driver)
    }

    fn changing(ours: &[u8], base: Option<&[u8]>) -> super::Proposed {
        super::Proposed {
            changes: modify_lib(BASE, ours),
            bases: base
                .map(|base| [("src/lib.rs".to_owned(), base.to_vec())].into())
                .unwrap_or_default(),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn a_written_file_moved_on_elsewhere_is_merged_checked_again_and_committed() {
        let (repo, validation, driver) = merge_fixture(THEIRS, None).await;

        let result = propose(&driver, changing(OURS, Some(BASE))).await;

        let WorkflowResult::Committed {
            checks, rebased, ..
        } = &result
        else {
            panic!("a clean merge commits: {result:?}");
        };
        assert_eq!(
            rebased
                .iter()
                .map(|change| (change.path.as_str(), change.new_content.as_slice()))
                .collect::<Vec<_>>(),
            [("src/lib.rs", MERGED)],
            "the runtime is told what landed"
        );
        assert_eq!(rebased[0].old_hash, Some(content_hash(THEIRS)));
        let rebased = checks
            .iter()
            .find(|check| check.check_name == super::REBASED_CHECK)
            .expect("the merge is recorded");
        assert_eq!(rebased.status, ValidationStatus::Passed);
        assert!(!rebased.is_hard);
        assert!(rebased.message.as_deref().unwrap().contains("src/lib.rs"));
        assert_eq!(validation.runs.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(
            repo.read_file(Path::new("src/lib.rs")).await.unwrap(),
            MERGED,
            "both edits land"
        );
    }

    /// Answers every question with the conflicts it was given, and counts.
    struct FixedConflicts(Vec<String>, std::sync::atomic::AtomicUsize);

    #[async_trait::async_trait]
    impl koteli_core::world::EntityConflicts for FixedConflicts {
        async fn conflicts(
            &self,
            path: &str,
            base: &[u8],
            ours: &[u8],
            current: &[u8],
        ) -> Vec<String> {
            assert_eq!(
                (path, base, ours, current),
                ("src/lib.rs", BASE, OURS, THEIRS)
            );
            self.1.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.0.clone()
        }
    }

    #[tokio::test]
    async fn a_moved_file_whose_touched_definition_changed_is_refused_not_merged() {
        let (repo, validation, driver) = merge_fixture(THEIRS, None).await;
        let check = Arc::new(FixedConflicts(
            vec![
                "rust:src/lib.rs::a#function changed at world v3 since src/lib.rs was read".into(),
            ],
            Default::default(),
        ));
        let driver = driver.with_entity_conflicts(check.clone());

        let result = propose(&driver, changing(OURS, Some(BASE))).await;

        assert_eq!(
            failed_names(&result),
            [super::WRITES_CHECK, koteli_core::workflow::ENTITIES_CHECK]
        );
        let (failed, is_fatal) = failed(&result);
        assert!(!is_fatal, "the runtime retries it");
        assert!(
            failed[1]
                .1
                .as_deref()
                .unwrap()
                .contains("a#function changed at world v3")
        );
        assert_eq!(check.1.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(validation.runs.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert_eq!(
            repo.read_file(Path::new("src/lib.rs")).await.unwrap(),
            THEIRS,
            "nothing landed"
        );
    }

    struct FixedClock(u64);

    impl koteli_core::world::WorldClock for FixedClock {
        fn version(&self) -> u64 {
            self.0
        }
    }

    #[tokio::test]
    async fn a_rebase_names_the_world_version_read_and_the_one_merged_onto() {
        for (read, expected) in [
            (Some(3), " (read at world v3, merged onto v5)"),
            (None, " (merged onto world v5)"),
        ] {
            let (_repo, _validation, driver) = merge_fixture(THEIRS, None).await;
            let driver = driver.with_world_clock(Arc::new(FixedClock(5)));
            let mut proposed = changing(OURS, Some(BASE));
            proposed.world_version = read;

            let result = propose(&driver, proposed).await;

            let WorkflowResult::Committed { checks, .. } = &result else {
                panic!("{result:?}");
            };
            let message = checks
                .iter()
                .find(|check| check.check_name == super::REBASED_CHECK)
                .and_then(|check| check.message.clone())
                .unwrap();
            assert!(message.contains(expected), "{message}");
        }
        let (_repo, _validation, driver) = merge_fixture(THEIRS, None).await;
        let result = propose(&driver, changing(OURS, Some(BASE))).await;
        let WorkflowResult::Committed { checks, .. } = &result else {
            panic!("{result:?}");
        };
        assert!(
            !checks.iter().any(|check| check
                .message
                .as_deref()
                .is_some_and(|m| m.contains("world v"))),
            "no world, no versions"
        );
    }

    fn conflicting() -> Arc<FixedConflicts> {
        Arc::new(FixedConflicts(
            vec!["rust:src/lib.rs::a#function changed".into()],
            Default::default(),
        ))
    }

    #[tokio::test]
    async fn at_consistency_strong_a_moved_file_is_never_merged() {
        use koteli_core::workflow::ConsistencyLevel;
        let (repo, validation, driver) = merge_fixture(THEIRS, None).await;
        let driver = driver.with_consistency(ConsistencyLevel::Strong, Default::default());

        let result = propose(&driver, changing(OURS, Some(BASE))).await;

        assert_eq!(failed_names(&result), [super::WRITES_CHECK]);
        let (failed, _) = failed(&result);
        assert!(
            failed[0]
                .1
                .as_deref()
                .unwrap()
                .contains("At consistency strong"),
            "{failed:?}"
        );
        assert_eq!(validation.runs.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert_eq!(
            repo.read_file(Path::new("src/lib.rs")).await.unwrap(),
            THEIRS
        );
    }

    #[tokio::test]
    async fn at_consistency_eventual_a_conflicting_definition_still_merges_as_text() {
        use koteli_core::workflow::ConsistencyLevel;
        let (repo, _validation, driver) = merge_fixture(THEIRS, None).await;
        let check = conflicting();
        let driver = driver
            .with_entity_conflicts(check.clone())
            .with_consistency(ConsistencyLevel::Eventual, Default::default());

        let result = propose(&driver, changing(OURS, Some(BASE))).await;

        let WorkflowResult::Committed { checks, .. } = &result else {
            panic!("{result:?}");
        };
        assert_eq!(
            check.1.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "not asked"
        );
        assert!(checks.iter().any(|c| {
            c.message
                .as_deref()
                .is_some_and(|m| m.contains("at consistency eventual"))
        }));
        assert_eq!(
            repo.read_file(Path::new("src/lib.rs")).await.unwrap(),
            MERGED
        );
    }

    #[tokio::test]
    async fn a_profile_s_level_beats_the_project_s() {
        use koteli_core::workflow::ConsistencyLevel;
        let (_repo, _validation, driver) = merge_fixture(THEIRS, None).await;
        let driver = driver.with_consistency(
            ConsistencyLevel::Strong,
            [("loose".to_owned(), ConsistencyLevel::Eventual)].into(),
        );
        let mut loose = task();
        loose.agent_profile = Some("loose".into());

        let result = driver
            .complete_task(
                &loose,
                AgentId::new(),
                SnapshotId::new(),
                changing(OURS, Some(BASE)),
                "reason".into(),
                &WaitClock::default(),
            )
            .await
            .unwrap();

        assert!(
            matches!(result, WorkflowResult::Committed { .. }),
            "{result:?}"
        );
    }

    #[tokio::test]
    async fn a_moved_file_whose_other_definitions_changed_still_merges() {
        let (repo, _validation, driver) = merge_fixture(THEIRS, None).await;
        let driver =
            driver.with_entity_conflicts(Arc::new(FixedConflicts(Vec::new(), Default::default())));

        let result = propose(&driver, changing(OURS, Some(BASE))).await;

        assert!(
            matches!(result, WorkflowResult::Committed { .. }),
            "{result:?}"
        );
        assert_eq!(
            repo.read_file(Path::new("src/lib.rs")).await.unwrap(),
            MERGED
        );
    }

    #[tokio::test]
    async fn a_written_file_that_cannot_be_merged_still_fails_writes_unchanged() {
        let overlapping: &'static [u8] = b"fn a() {\n    11\n}\n\nfn b() {\n    2\n}\n";
        let cases: [(&str, &'static [u8], super::Proposed); 3] = [
            (
                "both edited one line",
                overlapping,
                changing(OURS, Some(BASE)),
            ),
            ("no base kept", THEIRS, changing(OURS, None)),
            ("not UTF-8", b"\xff\xfe", changing(OURS, Some(BASE))),
        ];
        for (name, theirs, proposed) in cases {
            let (repo, validation, driver) = merge_fixture(theirs, None).await;

            let result = propose(&driver, proposed).await;

            assert_eq!(failed_names(&result), [super::WRITES_CHECK], "{name}");
            assert_eq!(
                validation.runs.load(std::sync::atomic::Ordering::SeqCst),
                0,
                "{name}"
            );
            assert_eq!(
                repo.read_file(Path::new("src/lib.rs")).await.unwrap(),
                theirs,
                "{name}"
            );
        }
    }

    #[tokio::test]
    async fn stale_reads_beside_a_mergeable_write_are_retried_unmerged() {
        let (repo, _, driver) = merge_fixture(THEIRS, None).await;
        repo.write_file(Path::new("src/api.rs"), b"api v2")
            .await
            .unwrap();
        let mut proposed = changing(OURS, Some(BASE));
        proposed.reads = vec![koteli_core::repository::FileRead {
            path: "src/api.rs".into(),
            hash: content_hash(b"api v1"),
        }];

        let result = propose(&driver, proposed).await;

        assert_eq!(
            failed_names(&result),
            [super::READS_CHECK, super::WRITES_CHECK]
        );
    }

    #[tokio::test]
    async fn a_merged_file_that_moves_again_during_validation_is_retried() {
        let (repo, validation, driver) =
            merge_fixture(THEIRS, Some(("src/lib.rs", b"third version\n"))).await;

        let result = propose(&driver, changing(OURS, Some(BASE))).await;

        let names = failed_names(&result);
        assert_eq!(names, [super::WRITES_CHECK]);
        let WorkflowResult::ValidationFailed { results, .. } = &result else {
            unreachable!()
        };
        assert!(
            results
                .iter()
                .any(|check| check.check_name == super::REBASED_CHECK),
            "the merge that was checked is still recorded: {results:?}"
        );
        assert_eq!(validation.runs.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(
            repo.read_file(Path::new("src/lib.rs")).await.unwrap(),
            b"third version\n"
        );
    }
}
