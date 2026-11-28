//! Independent review of high-risk changes, and of elevated-risk changes
//! that state acceptance criteria (ADR-0013, slice AO7a).
//!
//! After every validation check passed, such a change is shown to a
//! reviewer with its own context — the task's words, criteria, and
//! constraints, and each changed file before and after — never the
//! implementer's reasoning. `koteli_core::review` turns the answer into the
//! `Review` check; only a grounded unmet criterion rejects the change.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use koteli_core::claims;
use koteli_core::criteria;
use koteli_core::dispute::{self, Dispute, DisputeLedger, Settler};
use koteli_core::message::WaitClock;
use koteli_core::model::{Conversation, Message, SamplingBackend};
use koteli_core::repository::Repository;
use koteli_core::review::{self, Finding, Verdict};
use koteli_core::usage::ModelCall;
use koteli_core::validation::{
    CheckRun, ValidationPipeline, ValidationReport, ValidationResult, ValidationStatus,
    WorkspaceView,
};
use koteli_shared::context::{LlmUsage, truncate_chars};
use koteli_shared::error::SystemError;
use koteli_shared::id::TaskId;
use koteli_shared::task::{RiskLevel, Task, TaskBrief};
use tracing::info;

use super::ApplicationBehaviorFactory;
use super::plan_log::PLAN_LOG_CAPACITY;

/// How long the reviewer may take before the review is skipped.
pub const REVIEW_WAIT: Duration = Duration::from_secs(30);

/// The longest answer asked for.
///
/// WHY this many: a model that reasons before it answers spends part of it
/// thinking, and at 1,024 a free reasoning model (Kilo's nemotron) was cut
/// off before its JSON every time; a cap is a ceiling, and only what the
/// answer spends counts against the task's budget.
const MAX_ANSWER_TOKENS: u64 = 8192;
const FILE_CHARS: usize = 8_000;

/// The falsifier's instructions (I-070 S3): the reviewer's JSON, asked to
/// break what the review accepted.
const FALSIFIER_PROMPT: &str = "You try to refute a code review. You see the task, numbered \
acceptance criteria a reviewer found met, and each changed file after and before the change. \
For each criterion, look for one line of a changed file after the change that shows it is NOT \
met. Reply with one JSON object and nothing else: {\"findings\": [{\"index\": <criterion \
number>, \"verdict\": \"unmet\" | \"met\", \"file\": \"<changed file path>\", \"quote\": \
\"<one line copied exactly from that file after the change>\", \"reason\": \"<one sentence>\"}]}. \
Say unmet only with such a quote; when you find none, say met. Do not refute a criterion for \
something the change does not need to do.";

/// Two calls' usage as one: exact only when both were.
fn summed(first: LlmUsage, second: LlmUsage) -> LlmUsage {
    let add = |a: Option<u64>, b: Option<u64>| match (a, b) {
        (Some(a), Some(b)) => Some(a.saturating_add(b)),
        (one, None) | (None, one) => one,
    };
    LlmUsage {
        status: if first.status == second.status {
            first.status
        } else {
            koteli_shared::context::LlmUsageStatus::Estimated
        },
        input_tokens: add(first.input_tokens, second.input_tokens),
        output_tokens: add(first.output_tokens, second.output_tokens),
        cached_input_tokens: add(first.cached_input_tokens, second.cached_input_tokens),
        cache_write_tokens: add(first.cache_write_tokens, second.cache_write_tokens),
        reasoning_tokens: add(first.reasoning_tokens, second.reasoning_tokens),
        total_tokens: add(first.total_tokens, second.total_tokens),
        fallback_model: first.fallback_model.or(second.fallback_model),
    }
}

const SYSTEM_PROMPT: &str = "You review a code change against its acceptance criteria. You \
see the task, its numbered acceptance criteria, its constraints, and each changed file after \
and before the change. Decide for each criterion whether the change meets it. Reply with one \
JSON object and nothing else: {\"findings\": [{\"index\": <criterion number>, \"verdict\": \
\"met\" | \"unmet\" | \"unclear\", \"file\": \"<changed file path>\", \"quote\": \"<one line \
copied exactly from that file after the change>\", \"reason\": \"<one sentence>\"}]}. Answer \
every criterion. For unmet, quote the line of the changed file that shows it is not met; when \
you cannot point at such a line, say unclear. Messages after the change, headed by a compiled-context header, are history about the changed \
files (project memory, recorded evidence): context, not part of the change to judge.";

/// The profile name whose provider and model review changes when it exists.
pub const REVIEWER_PROFILE: &str = "reviewer";

/// The model a review runs on, and how the report names it.
pub struct ReviewModel {
    pub backend: Arc<dyn SamplingBackend>,
    /// `profile reviewer (<model>)` or `the implementer's model (<model>)`.
    pub label: String,
    /// The model's name, which prices the review's tokens.
    pub model: String,
    /// The model's window in tokens, which sizes the compiled context
    /// (I-060 S4).
    pub context_window: Option<u64>,
}

/// What the reviewer is told about the changed files' history (I-060 S4).
#[derive(Debug, Clone, Default)]
pub struct ReviewHints {
    pub world_version: Option<u64>,
    /// The project memory of the changed files.
    pub memory: Option<String>,
    /// The Semantic World facts about their definitions.
    pub world: Option<crate::world_facts::WorldFacts>,
    /// What the journal recently recorded about them (I-068).
    pub events: Option<String>,
    /// Sections whose source could not be read, and why.
    pub unknown: Vec<(&'static str, String)>,
}

/// Where the reviewer's model comes from.
#[async_trait]
pub trait ReviewModels: Send + Sync {
    async fn model_for(&self, task: &Task) -> Result<ReviewModel, String>;

    /// The history of `files` (the change's paths) for `task`'s reviewer;
    /// none by default.
    async fn hints(&self, _task: &Task, _files: &[String]) -> ReviewHints {
        ReviewHints::default()
    }
}

#[async_trait]
impl ReviewModels for ApplicationBehaviorFactory {
    /// The `reviewer` profile when one is configured, else the model the
    /// task itself ran on (its risk profile's, or its own profile's).
    ///
    /// WHY no fallback when `reviewer` fails: a review that quietly ran on
    /// the implementer's model would claim more independence than it had.
    async fn model_for(&self, task: &Task) -> Result<ReviewModel, String> {
        if self.profiles().contains_key(REVIEWER_PROFILE) {
            return self
                .resolve_chat_backend(Some(REVIEWER_PROFILE))
                .await
                .map(|resolved| ReviewModel {
                    label: format!("profile {REVIEWER_PROFILE} ({})", resolved.model),
                    model: resolved.model,
                    backend: resolved.backend,
                    context_window: resolved.context_window,
                })
                .map_err(|error| format!("the {REVIEWER_PROFILE} profile failed: {error}"));
        }
        // WHY named apart: the review judges the change at the risk its files
        // raised, and after rejected attempts, which may route to another
        // profile than the implementer's.
        let routed = self.model_profile(task).map(str::to_owned);
        self.resolve_task_backend(task)
            .await
            .map(|resolved| ReviewModel {
                label: match routed {
                    Some(profile) => format!("profile {profile} ({})", resolved.model),
                    None => format!("the implementer's model ({})", resolved.model),
                },
                model: resolved.model,
                backend: resolved.backend,
                context_window: resolved.context_window,
            })
            .map_err(|error| error.to_string())
    }

    /// The project memory and Semantic World facts of the changed `files`,
    /// at the world's version (I-060 S4).
    async fn hints(&self, task: &Task, files: &[String]) -> ReviewHints {
        let mut hints = ReviewHints {
            world_version: self.world_version(),
            ..ReviewHints::default()
        };
        match self.project_memory_for(task, files.to_vec()).await {
            Ok(memory) => hints.memory = memory,
            Err(reason) => hints.unknown.push(("project memory", reason)),
        }
        match self.world_facts_for(task, files.to_vec()).await {
            Ok(world) => hints.world = world,
            Err(reason) => hints.unknown.push(("Semantic World", reason)),
        }
        if task.tool_permissions.read {
            match self.recent_events_of(files, &task.id.to_string()).await {
                Ok(events) => hints.events = events,
                Err(reason) => hints.unknown.push(("recent events", reason)),
            }
        }
        hints
    }
}

/// The tokens each task's reviews spent (ADR-0013, AO2), shared by the
/// reviewer that spends them, the factory that charges them to the task's
/// next attempt, and the delegation that reports them.
///
/// WHY in process: the reviewer is no agent, so no journaled event carries
/// its tokens, and a new event would be a wire change (as for `PlanLog`).
#[derive(Clone, Default)]
pub struct ReviewSpend(Arc<Mutex<Spends>>);

#[derive(Default)]
struct Spends {
    tokens: HashMap<TaskId, u64>,
    /// Insertion order, oldest first, for the bound.
    order: VecDeque<TaskId>,
}

impl ReviewSpend {
    /// Add `tokens` to what `task`'s reviews spent.
    pub fn add(&self, task: TaskId, tokens: u64) {
        if tokens == 0 {
            return;
        }
        let mut spends = self.lock();
        let spent = spends.tokens.entry(task).or_insert(0);
        let first = *spent == 0;
        *spent = spent.saturating_add(tokens);
        if first {
            spends.order.push_back(task);
        }
        // WHY bounded: a task no delegation reports (a `task retry`) would
        // otherwise stay for the daemon's lifetime.
        while spends.order.len() > PLAN_LOG_CAPACITY {
            if let Some(oldest) = spends.order.pop_front() {
                spends.tokens.remove(&oldest);
            }
        }
    }

    /// What `task`'s reviews spent so far.
    pub fn spent(&self, task: TaskId) -> u64 {
        self.lock().tokens.get(&task).copied().unwrap_or(0)
    }

    /// Remove and return what `task`'s reviews spent.
    pub fn take(&self, task: TaskId) -> u64 {
        let mut spends = self.lock();
        let Some(spent) = spends.tokens.remove(&task) else {
            return 0;
        };
        spends.order.retain(|kept| *kept != task);
        spent
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Spends> {
        // WHY recover: the map holds plain numbers, and a panic elsewhere
        // must not stop every later review from being counted.
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// A validation pipeline that adds the `Review` check to a change its inner
/// pipeline accepted when [`reviews`] says the change gets one.
pub struct ReviewingPipeline {
    inner: Arc<dyn ValidationPipeline>,
    repository: Arc<dyn Repository>,
    /// Installed once the behavior factory exists: it is built after the
    /// workflow that owns this pipeline.
    installed: OnceLock<Installed>,
    wait: Duration,
    /// The directory whose `AGENTS.md` the reviewer receives; none sends
    /// it no project instructions.
    instructions_root: Option<PathBuf>,
}

struct Installed {
    models: Arc<dyn ReviewModels>,
    spend: ReviewSpend,
    /// The implementers' disputes, and what each task's last review found
    /// unmet.
    disputes: Arc<DisputeLedger>,
}

impl ReviewingPipeline {
    pub fn new(inner: Arc<dyn ValidationPipeline>, repository: Arc<dyn Repository>) -> Self {
        Self {
            inner,
            repository,
            installed: OnceLock::new(),
            wait: REVIEW_WAIT,
            instructions_root: None,
        }
    }

    /// Send the reviewer the `AGENTS.md` at `root`, the directory the
    /// pipeline's repository serves, as untrusted guidance after the change.
    ///
    /// WHY the same file as the workers: the reviewer judges a change they
    /// made under its conventions. It stays data: the verdicts are still
    /// only on the acceptance criteria and specialist checks.
    pub fn with_project_instructions(mut self, root: PathBuf) -> Self {
        self.instructions_root = Some(root);
        self
    }

    /// Give the reviewer its models, the log its tokens go to, and the
    /// ledger the implementers' disputes are filed in; a second call is
    /// ignored.
    pub fn install(
        &self,
        models: Arc<dyn ReviewModels>,
        spend: ReviewSpend,
        disputes: Arc<DisputeLedger>,
    ) {
        let _ = self.installed.set(Installed {
            models,
            spend,
            disputes,
        });
    }

    /// The `Review` check, the `ReviewDispute` check when a finding and the
    /// implementer's dispute of it both stand, and the grounded findings the
    /// claims are derived from (none when the review did not run).
    async fn review(
        &self,
        workspace: &WorkspaceView,
        task: &Task,
        checks: &[ValidationResult],
    ) -> (ValidationResult, Option<ValidationResult>, Vec<Finding>) {
        if checks_for(task).is_empty() {
            return (
                review::skipped("no acceptance criteria or specialist checks to review against"),
                None,
                Vec::new(),
            );
        }
        let Some(installed) = self.installed.get() else {
            return (
                review::skipped("no reviewer model is installed"),
                None,
                Vec::new(),
            );
        };
        let model = match installed.models.model_for(task).await {
            Ok(model) => model,
            Err(error) => {
                return (
                    review::skipped(format!("no reviewer model: {error}")),
                    None,
                    Vec::new(),
                );
            }
        };
        let (disputes, mut notes) =
            dispute::ground(installed.disputes.take(task.id), workspace.changes());
        let started = std::time::Instant::now();
        let files: Vec<String> = workspace
            .changes()
            .iter()
            .map(|change| change.path.clone())
            .collect();
        let hints = installed.models.hints(task, &files).await;
        let (answer, mut tokens, mut usage) =
            self.ask(workspace, task, &model, &disputes, hints).await;
        let findings = match answer.and_then(|answer| {
            review::parse(&answer, &checks_for(task))
                .map_err(|error| review::skipped(format!("the reviewer's {error}")))
        }) {
            Ok(findings) => review::ground(findings, workspace.changes()),
            Err(skipped) => {
                installed.spend.add(task.id, tokens);
                let run = CheckRun::new(started.elapsed(), false)
                    .with_model_tokens(tokens)
                    .with_model_call(ModelCall::reported(&model.model, &usage));
                return (with_notes(skipped, &notes).with_run(run), None, Vec::new());
            }
        };
        let (findings, falsified) = self
            .falsify(workspace, task, &model, checks, findings)
            .await;
        if let Some((spent, spent_usage, note)) = falsified {
            tokens = tokens.saturating_add(spent);
            usage = summed(usage, spent_usage);
            notes.extend(note);
        }
        installed.spend.add(task.id, tokens);
        // WHY on the check: the runtime records the attempt's usage from the
        // checks it ran, so the last attempt's review is counted too.
        let run = CheckRun::new(started.elapsed(), false)
            .with_model_tokens(tokens)
            .with_model_call(ModelCall::reported(&model.model, &usage));
        let (findings, contests) = dispute::contest(findings, &disputes);
        installed.disputes.record_unmet(
            task.id,
            findings
                .iter()
                .filter(|finding| finding.verdict == Verdict::Unmet)
                .map(|finding| finding.criterion.clone())
                .collect(),
        );
        let mut result = with_notes(review::check(&findings), &notes);
        // WHY not on a failure: its message is the implementer's retry
        // feedback, which needs the finding, not who found it.
        if result.status != ValidationStatus::Failed {
            let message = result.message.take().unwrap_or_default();
            result.message = Some(format!("{message}; reviewed by {}", model.label));
        }
        (
            result.with_run(run),
            dispute::check(&contests, settler(task)),
            findings,
        )
    }

    /// `findings` with each `met` the falsifier refuted with a grounded
    /// quote turned `unmet`, and, when it was asked, its tokens, usage, and a
    /// note when it gave no usable answer (I-070 S3).
    ///
    /// WHY only unproven criteria: a passing check already decided a proven
    /// one, and a model may not overrule it; asking nothing costs nothing.
    async fn falsify(
        &self,
        workspace: &WorkspaceView,
        task: &Task,
        review_model: &ReviewModel,
        checks: &[ValidationResult],
        mut findings: Vec<Finding>,
    ) -> (Vec<Finding>, Option<(u64, LlmUsage, Option<String>)>) {
        let reviewed: Vec<String> = claims::claims(
            &task.brief.acceptance_criteria,
            workspace.changes(),
            checks,
            &findings,
        )
        .into_iter()
        .filter(|claim| claim.state == claims::ClaimState::Reviewed)
        .map(|claim| task.brief.acceptance_criteria[claim.number - 1].clone())
        .collect();
        if reviewed.is_empty() {
            return (findings, None);
        }
        let mut question = format!(
            "Task: {}\n\nCriteria a reviewer found met:\n",
            task.description
        );
        for (index, criterion) in reviewed.iter().enumerate() {
            question.push_str(&format!("{}. {criterion}\n", index + 1));
        }
        question.push_str(&self.changed_files(workspace).await);
        let conversation = Conversation::new(
            Some(FALSIFIER_PROMPT.into()),
            vec![Message::untrusted_user(question, "change_falsify")],
            MAX_ANSWER_TOKENS,
        );
        let model = review_model.backend.as_ref();
        let response = match tokio::time::timeout(self.wait, model.think(conversation)).await {
            Err(_) => {
                let note = format!("the falsifier gave no answer within {:?}", self.wait);
                return (findings, Some((0, LlmUsage::default(), Some(note))));
            }
            Ok(Err(error)) => {
                let note = format!("the falsifier failed: {error}");
                return (findings, Some((0, LlmUsage::default(), Some(note))));
            }
            Ok(Ok(response)) => response,
        };
        let spent = (response.token_usage, response.usage);
        let refutations = match review::parse(&response.content, &reviewed) {
            Ok(found) => review::ground(found, workspace.changes()),
            Err(error) => {
                let note = format!("the falsifier's {error}");
                return (findings, Some((spent.0, spent.1, Some(note))));
            }
        };
        for refutation in refutations
            .into_iter()
            .filter(|refutation| refutation.verdict == Verdict::Unmet)
        {
            if let Some(finding) = findings
                .iter_mut()
                .find(|finding| finding.criterion == refutation.criterion)
            {
                finding.verdict = Verdict::Unmet;
                finding.reason = Some(format!(
                    "{}{}",
                    claims::FALSIFIER_REASON,
                    refutation.reason.unwrap_or_default()
                ));
                finding.file = refutation.file;
                finding.quote = refutation.quote;
            }
        }
        (findings, Some((spent.0, spent.1, None)))
    }

    /// The reviewer's answer, or the skipped check when it gave none, and
    /// the tokens the provider says it spent.
    async fn ask(
        &self,
        workspace: &WorkspaceView,
        task: &Task,
        review_model: &ReviewModel,
        disputes: &[Dispute],
        hints: ReviewHints,
    ) -> (Result<String, ValidationResult>, u64, LlmUsage) {
        let model = review_model.backend.as_ref();
        let mut messages = vec![Message::untrusted_user(
            self.question(workspace, task, disputes).await,
            "change_review",
        )];
        // WHY read for every review: a retried change is judged under the
        // file as it is now.
        let instructions = self
            .instructions_root
            .as_deref()
            .and_then(crate::project_instructions::project_instructions);
        messages.extend(compiled_hints(
            instructions,
            hints,
            review_model.context_window,
        ));
        let conversation =
            Conversation::new(Some(SYSTEM_PROMPT.into()), messages, MAX_ANSWER_TOKENS);
        // WHY no tokens on a timeout or an error: the provider reported
        // none, and an estimate would be charged as if it were spent.
        let response = match tokio::time::timeout(self.wait, model.think(conversation)).await {
            Err(_) => {
                return (
                    Err(review::skipped(format!("no answer within {:?}", self.wait))),
                    0,
                    LlmUsage::default(),
                );
            }
            Ok(Err(error)) => {
                return (
                    Err(review::skipped(format!("the reviewer failed: {error}"))),
                    0,
                    LlmUsage::default(),
                );
            }
            Ok(Ok(response)) => response,
        };
        (Ok(response.content), response.token_usage, response.usage)
    }

    /// The task's words, the implementer's disputes, and each changed file
    /// after and before the change.
    ///
    /// WHY no proposal reasoning: the reviewer judges the change, not the
    /// implementer's account of it. A dispute is not that account: it is a
    /// claim the system already checked against a line of the change, and
    /// the reviewer may concede it (Roadmap 4.2).
    async fn question(
        &self,
        workspace: &WorkspaceView,
        task: &Task,
        disputes: &[Dispute],
    ) -> String {
        let criteria = checks_for(task);
        let mut question = format!("Task: {}\n\nAcceptance criteria:\n", task.description);
        for (index, criterion) in criteria.iter().enumerate() {
            question.push_str(&format!("{}. {criterion}\n", index + 1));
        }
        if !disputes.is_empty() {
            question.push_str(
                "\nThe implementer disputes an earlier review that found these criteria unmet. \
                 Weigh each line against the criterion; say met if it shows the criterion met:\n",
            );
            for dispute in disputes {
                let index = criteria
                    .iter()
                    .position(|criterion| *criterion == dispute.criterion)
                    .map_or_else(|| "?".to_owned(), |index| (index + 1).to_string());
                question.push_str(&format!(
                    "- criterion {index}: {}: `{}` — {}\n",
                    dispute.file, dispute.quote, dispute.claim
                ));
            }
        }
        if !task.brief.constraints.is_empty() {
            question.push_str("\nConstraints:\n");
            for constraint in &task.brief.constraints {
                question.push_str(&format!("- {constraint}\n"));
            }
        }
        question.push_str(&self.changed_files(workspace).await);
        question
    }

    /// Each changed file after and before the change.
    async fn changed_files(&self, workspace: &WorkspaceView) -> String {
        let mut question = String::new();
        for change in workspace.changes() {
            let after = String::from_utf8_lossy(&change.new_content);
            let before = match self.repository.read_file(Path::new(&change.path)).await {
                Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
                Err(_) => "(the file did not exist)".into(),
            };
            question.push_str(&format!(
                "\n=== {} after the change ===\n{}\n=== {} before the change ===\n{}\n",
                change.path,
                truncate_chars(&after, FILE_CHARS),
                change.path,
                truncate_chars(&before, FILE_CHARS)
            ));
        }
        question
    }
}

/// Whether an accepted change under `brief` gets the independent review:
/// every high-risk one, and an elevated-risk one that states a prose
/// acceptance criterion (one the system does not check itself). The delegation report reads the same rule to tell a review the
/// declared risk asked for from one the written files' raised risk did.
///
/// WHY not an elevated-risk change without criteria: it has nothing to be
/// reviewed against (specialist checks come only with high-risk factors),
/// and a skipped `Review` check would lower its verification for nothing.
/// The same holds when the system checks all its criteria (I-032 S4).
/// WHY not low risk: a model call on most delegations, for changes whose
/// checks already say enough (I-011, the owner's decision).
pub(crate) fn reviews(brief: &TaskBrief) -> bool {
    match brief.risk.level {
        RiskLevel::High => true,
        RiskLevel::Elevated => !prose_criteria(brief).is_empty(),
        RiskLevel::Low => false,
    }
}

/// Who settles a finding the reviewer and the implementer both ground: the
/// completion gate asks a human only about a high-risk change.
fn settler(task: &Task) -> Settler {
    match task.brief.risk.level {
        RiskLevel::High => Settler::Human,
        RiskLevel::Elevated | RiskLevel::Low => Settler::Report,
    }
}

/// The acceptance criteria of `brief` the system does not check itself.
///
/// WHY: a criterion the `Criteria` check decides has evidence already; a
/// model's rating of it adds a call and an opinion, never more evidence.
fn prose_criteria(brief: &TaskBrief) -> Vec<String> {
    brief
        .acceptance_criteria
        .iter()
        .filter(|criterion| criteria::parse(criterion).is_none())
        .cloned()
        .collect()
}

/// What the review checks: the delegator's prose acceptance criteria, then
/// the specialist checks for what made the task high-risk, numbered in that
/// order for the reviewer.
fn checks_for(task: &Task) -> Vec<String> {
    let mut checks = prose_criteria(&task.brief);
    checks.extend(review::specialist_checks(&task.brief.risk));
    checks
}

/// `result` with a note for each dispute the review did not weigh, so the
/// implementer's retry says why.
fn with_notes(mut result: ValidationResult, notes: &[String]) -> ValidationResult {
    if !notes.is_empty() {
        let message = result.message.take().unwrap_or_default();
        result.message = Some(format!("{message}; {}", notes.join("; ")));
    }
    result
}

#[async_trait]
impl ValidationPipeline for ReviewingPipeline {
    async fn validate(
        &self,
        workspace: &WorkspaceView,
        task: &Task,
        waits: &WaitClock,
    ) -> Result<ValidationReport, SystemError> {
        let mut report = self.inner.validate(workspace, task, waits).await?;
        let findings = self.reviewed(workspace, task, &mut report).await;
        // WHY every task with criteria, reviewed or not: a claim says what
        // the system's own checks cover, which needs no model (I-070).
        let recorded = claims::claims(
            &task.brief.acceptance_criteria,
            workspace.changes(),
            &report.results,
            &findings,
        );
        if let Some(recorded) = claims::check(&recorded) {
            info!(
                task = %task.id,
                claims = recorded.message.as_deref().unwrap_or(""),
                "claims per acceptance criterion"
            );
            report.results.push(recorded);
        }
        Ok(report)
    }
}

impl ReviewingPipeline {
    /// Add the review's checks to `report` when the change gets one, and
    /// return its grounded findings.
    async fn reviewed(
        &self,
        workspace: &WorkspaceView,
        task: &Task,
        report: &mut ValidationReport,
    ) -> Vec<Finding> {
        // WHY after the checks: a change they reject costs no model call.
        if !reviews(&task.brief) || !report.accepted() {
            return Vec::new();
        }
        let checks = report.results.clone();
        let (result, contested, findings) = self.review(workspace, task, &checks).await;
        info!(
            task = %task.id,
            status = ?result.status,
            review_tokens = self
                .installed
                .get()
                .map_or(0, |installed| installed.spend.spent(task.id)),
            message = result.message.as_deref().unwrap_or(""),
            "independent review"
        );
        report.results.push(result);
        if let Some(contested) = contested {
            info!(
                task = %task.id,
                message = contested.message.as_deref().unwrap_or(""),
                settler = ?settler(task),
                "a review finding stays disputed"
            );
            report.results.push(contested);
        }
        findings
    }
}

/// The reviewer's compiled history after its question (I-060 S4): a header,
/// then the instructions, the memory, and the world facts that fit.
fn compiled_hints(
    instructions: Option<Message>,
    hints: ReviewHints,
    context_window: Option<u64>,
) -> Vec<Message> {
    use koteli_core::context::{Section, SectionBody};
    let mut sections = Vec::new();
    let mut sources = Vec::new();
    let unknown = |name: &'static str| {
        hints
            .unknown
            .iter()
            .find(|(section, _)| *section == name)
            .map(|(_, reason)| SectionBody::Unknown(reason.clone()))
    };
    if let Some(message) = &instructions {
        sections.push(Section {
            name: "project instructions",
            body: SectionBody::Whole(message.content.clone()),
            notes: Vec::new(),
        });
        sources.push(None);
    }
    if let Some(body) =
        unknown("project memory").or_else(|| hints.memory.clone().map(SectionBody::Lines))
    {
        sections.push(Section {
            name: "project memory",
            body,
            notes: Vec::new(),
        });
        sources.push(Some("review_project_memory"));
    }
    let world = hints.world.clone().unwrap_or_default();
    if let Some(body) = unknown("Semantic World")
        .or_else(|| world.text.clone().map(SectionBody::Lines))
        .or_else(|| (!world.notes.is_empty()).then(|| SectionBody::Whole(String::new())))
    {
        sections.push(Section {
            name: "Semantic World",
            body,
            notes: world.notes.clone(),
        });
        sources.push(Some("review_world_facts"));
    }
    if let Some(body) =
        unknown("recent events").or_else(|| hints.events.clone().map(SectionBody::Lines))
    {
        sections.push(Section {
            name: "recent events",
            body,
            notes: Vec::new(),
        });
        sources.push(Some("review_recent_events"));
    }
    if sections.is_empty() {
        return Vec::new();
    }
    let compiled = koteli_core::context::compile(
        hints.world_version,
        koteli_core::context::budget(context_window),
        sections,
    );
    let mut messages = vec![Message::untrusted_user(
        compiled.header,
        "review_context_header",
    )];
    for (source, kept) in sources.into_iter().zip(compiled.kept) {
        match (source, kept) {
            (None, Some(_)) => messages.extend(instructions.clone()),
            (Some(source), Some(content)) => {
                messages.push(Message::untrusted_user(content, source))
            }
            _ => {}
        }
    }
    messages
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use koteli_core::validation::ValidationStatus;
    use koteli_infrastructure::repository::InMemoryRepository;
    use koteli_infrastructure::validation::BaselineValidationPipeline;
    use koteli_shared::event::{ChangeType, FileChange};

    use super::super::policy_gateway::tests::ScriptedBackend;
    use super::*;
    use crate::daemon::{TaskRequest, build_task};

    const UNMET: &str = "{\"findings\": [{\"index\": 1, \"verdict\": \"unmet\", \"file\": \
        \"src/auth/session.rs\", \"quote\": \"pub const TTL: u64 = 7200;\", \"reason\": \
        \"two hours, not one\"}]}";

    /// Hands out one scripted model and counts the calls.
    struct Models {
        model: Arc<ScriptedBackend>,
        asked: AtomicUsize,
    }

    #[async_trait]
    impl ReviewModels for Models {
        async fn model_for(&self, _task: &Task) -> Result<ReviewModel, String> {
            self.asked.fetch_add(1, Ordering::SeqCst);
            Ok(ReviewModel {
                backend: self.model.clone(),
                label: "profile reviewer (scripted)".into(),
                model: "scripted".into(),
                context_window: None,
            })
        }
    }

    fn factory(profiles: &[(&str, &str)]) -> ApplicationBehaviorFactory {
        let profiles = profiles
            .iter()
            .map(|(name, provider)| {
                let profile = koteli_core::agent::AgentProfile {
                    consistency: None,
                    name: (*name).into(),
                    description: String::new(),
                    provider: (*provider).into(),
                    model: format!("{name}-model"),
                    api_key: "key".into(),
                    base_url: None,
                    temperature: None,
                    context_window: None,
                    prompt: String::new(),
                    tool_permissions: koteli_shared::task::ToolPermissions::default(),
                    fallback: Vec::new(),
                    escalate: None,
                    budget_usd: None,
                    reasoning: Vec::new(),
                    capabilities: Vec::new(),
                };
                ((*name).to_owned(), profile)
            })
            .collect();
        ApplicationBehaviorFactory::with_profiles_and_context(
            Arc::new(koteli_infrastructure::model::OfflineBackend),
            Arc::new(InMemoryRepository::new()),
            "offline".into(),
            "implementer-model".into(),
            None,
            None,
            profiles,
        )
    }

    #[test]
    fn the_reviewer_gets_its_history_compiled_after_the_question_with_a_header() {
        let instructions =
            Message::untrusted_user("Run make check.", "project_instructions:AGENTS.md");
        let hints = ReviewHints {
            world_version: Some(9),
            memory: Some("Project memory:\n[failure] Tests failed — src/lib.rs".into()),
            world: Some(crate::world_facts::WorldFacts {
                text: Some(
                    "Semantic World:\nfunction src/lib.rs::add (block changed at v9): STALE: …"
                        .into(),
                ),
                notes: vec![
                    "STALE: Semantic World (1 definition's latest evidence predates its code)"
                        .into(),
                ],
            }),
            unknown: Vec::new(),
            events: Some(
                "Recent events about these files:\n[2026-11-28 09:00] task-1 wrote src/lib.rs"
                    .into(),
            ),
        };

        let messages = compiled_hints(Some(instructions), hints, None);

        let sources: Vec<&str> = messages
            .iter()
            .map(|message| message.source.as_deref().unwrap_or_default())
            .collect();
        assert_eq!(
            sources,
            [
                "review_context_header",
                "project_instructions:AGENTS.md",
                "review_project_memory",
                "review_world_facts",
                "review_recent_events"
            ]
        );
        assert!(
            messages[0].content.contains("Compiled context at world v9"),
            "{}",
            messages[0].content
        );
        assert!(
            messages[0]
                .content
                .contains("STALE: Semantic World (1 definition"),
            "{}",
            messages[0].content
        );
        assert!(messages[2].content.contains("Tests failed"));
    }

    #[test]
    fn the_reviewer_s_history_beyond_the_budget_is_left_out_and_said() {
        let memory = format!("Project memory:\n{}", "x".repeat(70 * 1024));
        let hints = ReviewHints {
            memory: Some(memory),
            unknown: vec![
                (
                    "Semantic World",
                    "the entity table or evidence log could not be read".into(),
                ),
                ("recent events", "the journal could not be read".into()),
            ],
            ..ReviewHints::default()
        };

        let messages = compiled_hints(None, hints, None);

        assert_eq!(messages.len(), 1, "only the header");
        assert!(messages[0].content.contains("world unknown"));
        assert!(
            messages[0]
                .content
                .contains("Omitted: project memory (1 line; budget)"),
            "{}",
            messages[0].content
        );
        assert!(
            messages[0]
                .content
                .contains("UNKNOWN: Semantic World (the entity table"),
            "{}",
            messages[0].content
        );
        assert!(
            messages[0]
                .content
                .contains("UNKNOWN: recent events (the journal could not be read)"),
            "{}",
            messages[0].content
        );
        assert!(
            compiled_hints(None, ReviewHints::default(), None).is_empty(),
            "nothing to compile, nothing sent"
        );
    }

    #[tokio::test]
    async fn a_reviewer_profile_reviews_on_its_own_model() {
        let task = task(
            "src/auth/session.rs",
            &["a session older than an hour is rejected"],
        );

        let separate = factory(&[(REVIEWER_PROFILE, "mock")])
            .model_for(&task)
            .await
            .unwrap();
        assert_eq!(separate.label, "profile reviewer (mock-backend)");

        let shared = factory(&[]).model_for(&task).await.unwrap();
        assert_eq!(shared.label, "the implementer's model (offline)");

        let routed = factory(&[("high-risk", "openai")])
            .model_for(&task)
            .await
            .unwrap();
        assert_eq!(
            routed.label, "profile high-risk (high-risk-model)",
            "the review names the profile its risk routed it to"
        );
    }

    #[tokio::test]
    async fn a_broken_reviewer_profile_never_falls_back_to_the_implementer() {
        let task = task(
            "src/auth/session.rs",
            &["a session older than an hour is rejected"],
        );

        let error = factory(&[(REVIEWER_PROFILE, "no-such-provider")])
            .model_for(&task)
            .await
            .err()
            .expect("a reviewer profile that cannot resolve is an error");

        assert!(error.starts_with("the reviewer profile failed"), "{error}");
    }

    fn pipeline(model: ScriptedBackend) -> (ReviewingPipeline, Arc<Models>) {
        let (pipeline, models, _) = spending(model);
        (pipeline, models)
    }

    fn spending(model: ScriptedBackend) -> (ReviewingPipeline, Arc<Models>, ReviewSpend) {
        let (pipeline, models, spend, _) = disputing(model);
        (pipeline, models, spend)
    }

    fn disputing(
        model: ScriptedBackend,
    ) -> (
        ReviewingPipeline,
        Arc<Models>,
        ReviewSpend,
        Arc<DisputeLedger>,
    ) {
        let repository = Arc::new(InMemoryRepository::new());
        let pipeline = ReviewingPipeline::new(Arc::new(BaselineValidationPipeline), repository);
        let models = Arc::new(Models {
            model: Arc::new(model),
            asked: AtomicUsize::new(0),
        });
        let spend = ReviewSpend::default();
        let disputes = Arc::new(DisputeLedger::new(PLAN_LOG_CAPACITY));
        pipeline.install(models.clone(), spend.clone(), disputes.clone());
        (pipeline, models, spend, disputes)
    }

    const TTL_CRITERION: &str = "a session older than an hour is rejected";

    fn ttl_dispute(quote: &str) -> Dispute {
        Dispute {
            criterion: TTL_CRITERION.into(),
            file: "src/auth/session.rs".into(),
            quote: quote.into(),
            claim: "the constant is in minutes, so 7200 is under an hour and a half".into(),
        }
    }

    #[tokio::test]
    async fn a_finding_both_sides_ground_is_left_to_a_human_not_sent_back() {
        let (pipeline, models, _, disputes) = disputing(ScriptedBackend::answering(UNMET));
        let session_task = task("src/auth/session.rs", &[TTL_CRITERION]);
        let changed = workspace("src/auth/session.rs", "pub const TTL: u64 = 7200;\n");

        let first = pipeline
            .validate(&changed, &session_task, &WaitClock::default())
            .await
            .unwrap();
        assert!(!first.accepted());
        assert!(
            disputes.has_open(session_task.id),
            "the unmet one may be disputed"
        );
        disputes
            .submit(session_task.id, ttl_dispute("pub const TTL: u64 = 7200;"))
            .unwrap();

        let second = pipeline
            .validate(&changed, &session_task, &WaitClock::default())
            .await
            .unwrap();

        let seen = models.model.seen.lock().unwrap();
        // WHY at least 8192: a reasoning model thinks inside its answer, and
        // 1,024 cut a free one off before its JSON (seen live on Kilo).
        assert!(seen.iter().all(|asked| asked.max_tokens >= 8192));
        let question = &seen[1].messages[0].content;
        assert!(
            question.contains(
                "- criterion 1: src/auth/session.rs: `pub const TTL: u64 = 7200;` — the constant \
                 is in minutes"
            ),
            "the reviewer weighs the dispute: {question}"
        );
        assert!(
            !seen[0].messages[0].content.contains("disputes"),
            "no dispute before one is filed"
        );
        assert!(second.accepted(), "a contest does not send the change back");
        let review = review_of(&second).unwrap();
        assert_eq!(review.status, ValidationStatus::Passed);
        let contested = second
            .results
            .iter()
            .find(|result| result.check_name == dispute::DISPUTE_CHECK)
            .expect("the contest is recorded");
        assert_eq!(contested.status, ValidationStatus::Skipped);
        assert!(
            contested.message.as_deref().is_some_and(|message| message
                .contains("reviewer src/auth/session.rs: `pub const TTL: u64 = 7200;`")
                && message.contains("a human decides")),
            "{contested:?}"
        );
        assert!(!disputes.has_open(session_task.id), "no second round");
    }

    #[tokio::test]
    async fn a_dispute_that_quotes_no_line_of_the_change_is_not_weighed() {
        let (pipeline, models, _, disputes) = disputing(ScriptedBackend::answering(UNMET));
        let session_task = task("src/auth/session.rs", &[TTL_CRITERION]);
        let changed = workspace("src/auth/session.rs", "pub const TTL: u64 = 7200;\n");
        pipeline
            .validate(&changed, &session_task, &WaitClock::default())
            .await
            .unwrap();
        disputes
            .submit(session_task.id, ttl_dispute("pub const TTL: u64 = 3600;"))
            .unwrap();

        let second = pipeline
            .validate(&changed, &session_task, &WaitClock::default())
            .await
            .unwrap();

        assert!(!second.accepted(), "the finding stands");
        let review = review_of(&second).unwrap();
        assert!(
            review
                .message
                .as_deref()
                .is_some_and(|message| message.contains(
                    "the dispute of \"a session older than an hour is rejected\" was not weighed"
                )),
            "the retry says why: {review:?}"
        );
        let seen = models.model.seen.lock().unwrap();
        assert!(
            !seen[1].messages[0].content.contains("disputes"),
            "the reviewer never sees it"
        );
    }

    #[tokio::test]
    async fn a_review_its_provider_reported_carries_its_call_for_pricing() {
        let session_task = task(
            "src/auth/session.rs",
            &["a session older than an hour is rejected"],
        );
        let changed = workspace("src/auth/session.rs", "pub const TTL: u64 = 7200;\n");
        let mut model = ScriptedBackend::answering(UNMET);
        model.tokens = 1_500;
        model.usage = LlmUsage {
            status: koteli_shared::context::LlmUsageStatus::Exact,
            input_tokens: Some(1_400),
            output_tokens: Some(100),
            cached_input_tokens: Some(600),
            ..LlmUsage::default()
        };
        let (pipeline, _, _) = spending(model);

        let report = pipeline
            .validate(&changed, &session_task, &WaitClock::default())
            .await
            .unwrap();

        let call = review_of(&report)
            .and_then(|review| review.run.clone()?.model_call)
            .expect("the review's reported call");
        assert_eq!(call.model, "scripted");
        assert_eq!(
            (
                call.input_tokens,
                call.output_tokens,
                call.cached_input_tokens
            ),
            (1_400, 100, 600)
        );
    }

    #[tokio::test]
    async fn every_answered_review_records_its_tokens() {
        let session_task = task(
            "src/auth/session.rs",
            &["a session older than an hour is rejected"],
        );
        let changed = workspace("src/auth/session.rs", "pub const TTL: u64 = 7200;\n");
        for answer in [UNMET, "not json"] {
            let mut model = ScriptedBackend::answering(answer);
            model.tokens = 1_500;
            let (pipeline, _, spend) = spending(model);

            let first = pipeline
                .validate(&changed, &session_task, &WaitClock::default())
                .await
                .unwrap();
            assert_eq!(
                review_of(&first).and_then(|review| review.run.as_ref()?.model_tokens),
                Some(1_500),
                "the check carries what it spent: {answer}"
            );
            assert_eq!(
                review_of(&first).and_then(|review| review.run.clone()?.model_call),
                None::<Box<ModelCall>>,
                "an estimated usage is not priced: {answer}"
            );
            pipeline
                .validate(&changed, &session_task, &WaitClock::default())
                .await
                .unwrap();

            assert_eq!(spend.spent(session_task.id), 3_000, "{answer}");
            assert_eq!(spend.take(session_task.id), 3_000, "{answer}");
            assert_eq!(spend.spent(session_task.id), 0, "taken: {answer}");
        }
    }

    #[tokio::test]
    async fn a_review_that_never_asked_records_nothing() {
        let mut model = ScriptedBackend::answering(UNMET);
        model.tokens = 1_500;
        let (pipeline, models, spend) = spending(model);
        let util = task("src/util.rs", &["it compiles"]);

        pipeline
            .validate(
                &workspace("src/util.rs", "pub fn f() {}\n"),
                &util,
                &WaitClock::default(),
            )
            .await
            .unwrap();

        assert_eq!(models.asked.load(Ordering::SeqCst), 0);
        assert_eq!(spend.spent(util.id), 0);
    }

    #[test]
    fn past_its_bound_the_spend_drops_the_oldest_task() {
        let spend = ReviewSpend::default();
        let first = TaskId::new();
        spend.add(first, 10);
        spend.add(first, 5);
        assert_eq!(spend.spent(first), 15);
        for _ in 0..PLAN_LOG_CAPACITY {
            spend.add(TaskId::new(), 1);
        }

        assert_eq!(spend.spent(first), 0);
        assert_eq!(spend.lock().order.len(), PLAN_LOG_CAPACITY);
    }

    fn task(target: &str, criteria: &[&str]) -> Task {
        let mut request = TaskRequest::new("expire sessions after an hour", [target], "implement");
        request.acceptance_criteria = criteria.iter().map(|c| (*c).into()).collect();
        build_task(request).unwrap()
    }

    /// Answers the review with `review` and the falsifier with `falsifier`,
    /// each reporting 7 tokens.
    struct ReviewThenFalsify {
        review: &'static str,
        falsifier: &'static str,
        systems: Mutex<Vec<String>>,
    }

    #[async_trait]
    impl SamplingBackend for ReviewThenFalsify {
        async fn think(
            &self,
            conversation: Conversation,
        ) -> Result<koteli_core::model::Response, koteli_shared::error::LLMError> {
            let system = conversation.system_prompt.clone().unwrap_or_default();
            let answer = if system == FALSIFIER_PROMPT {
                self.falsifier
            } else {
                self.review
            };
            self.systems.lock().unwrap().push(system);
            Ok(koteli_core::model::Response {
                content: answer.into(),
                reasoning: String::new(),
                reasoning_signature: None,
                provider_state: None,
                token_usage: 7,
                usage: LlmUsage::default(),
                tool_calls: Vec::new(),
            })
        }
    }

    struct Falsifying(Arc<ReviewThenFalsify>);

    #[async_trait]
    impl ReviewModels for Falsifying {
        async fn model_for(&self, _task: &Task) -> Result<ReviewModel, String> {
            Ok(ReviewModel {
                backend: self.0.clone(),
                label: "profile reviewer (scripted)".into(),
                model: "scripted".into(),
                context_window: None,
            })
        }
    }

    /// Its inner checks, with `Tests` passed.
    struct TestsPass;

    #[async_trait]
    impl ValidationPipeline for TestsPass {
        async fn validate(
            &self,
            _workspace: &WorkspaceView,
            _task: &Task,
            _waits: &WaitClock,
        ) -> Result<ValidationReport, SystemError> {
            Ok(ValidationReport {
                results: vec![ValidationResult::passed("Tests", false)],
                validated_hashes: Default::default(),
            })
        }
    }

    /// The report of reviewing `content` at the TTL task, the falsifier's
    /// and the review's system prompts in order, and the review's spend.
    async fn falsified(
        review: &'static str,
        falsifier: &'static str,
        content: &str,
    ) -> (ValidationReport, Vec<String>, u64) {
        let backend = Arc::new(ReviewThenFalsify {
            review,
            falsifier,
            systems: Mutex::new(Vec::new()),
        });
        let pipeline =
            ReviewingPipeline::new(Arc::new(TestsPass), Arc::new(InMemoryRepository::new()));
        let spend = ReviewSpend::default();
        pipeline.install(
            Arc::new(Falsifying(backend.clone())),
            spend.clone(),
            Arc::new(DisputeLedger::new(PLAN_LOG_CAPACITY)),
        );
        let task = task("src/auth/session.rs", &[TTL_CRITERION]);
        let report = pipeline
            .validate(
                &workspace("src/auth/session.rs", content),
                &task,
                &WaitClock::default(),
            )
            .await
            .unwrap();
        let systems = backend.systems.lock().unwrap().clone();
        (report, systems, spend.spent(task.id))
    }

    const ALL_MET: &str = "{\"findings\": [{\"index\": 1, \"verdict\": \"met\"}, \
        {\"index\": 2, \"verdict\": \"met\"}, {\"index\": 3, \"verdict\": \"met\"}]}";
    const REFUTES_TTL: &str = "{\"findings\": [{\"index\": 1, \"verdict\": \"unmet\", \
        \"file\": \"src/auth/session.rs\", \"quote\": \"pub const TTL: u64 = 7200;\", \
        \"reason\": \"two hours\"}]}";

    #[tokio::test]
    async fn a_grounded_refutation_by_the_falsifier_fails_the_review_softly() {
        let (report, systems, spent) =
            falsified(ALL_MET, REFUTES_TTL, "pub const TTL: u64 = 7200;\n").await;

        assert_eq!(systems.len(), 2, "one review, then one falsifier request");
        assert_eq!(systems[1], FALSIFIER_PROMPT);
        let review = review_of(&report).unwrap();
        assert_eq!(review.status, ValidationStatus::Failed, "{review:?}");
        assert!(!report.accepted(), "the attempt retries");
        assert!(
            review
                .message
                .as_deref()
                .is_some_and(|message| message.contains("`pub const TTL: u64 = 7200;`")),
            "the retry gets the quote: {review:?}"
        );
        assert_eq!(
            claims_of(&report).as_deref(),
            Some(
                "1. refuted (falsifier quotes src/auth/session.rs: `pub const TTL: u64 = 7200;`): \
                 a session older than an hour is rejected"
            )
        );
        assert_eq!(spent, 14, "the falsifier's tokens count with the review's");
        assert_eq!(
            review.run.as_ref().and_then(|run| run.model_tokens),
            Some(14)
        );
    }

    #[tokio::test]
    async fn an_ungrounded_refutation_is_ignored_and_a_proven_criterion_is_not_asked_about() {
        let (report, systems, _) =
            falsified(ALL_MET, REFUTES_TTL, "pub const TTL: u64 = 3600;\n").await;
        assert_eq!(systems.len(), 2);
        assert_eq!(review_of(&report).unwrap().status, ValidationStatus::Passed);
        assert_eq!(
            claims_of(&report).as_deref(),
            Some("1. reviewed: a session older than an hour is rejected"),
            "a quote that is not in the change refutes nothing"
        );

        let proven = "pub const TTL: u64 = 7200;\n#[test]\nfn criterion_1_expires() {}\n";
        let (report, systems, spent) = falsified(ALL_MET, REFUTES_TTL, proven).await;
        assert_eq!(
            systems.len(),
            1,
            "a proven criterion is not falsified: {systems:?}"
        );
        assert_eq!(spent, 7);
        assert!(
            claims_of(&report).is_some_and(|claims| claims
                .starts_with("1. proven (test src/auth/session.rs::criterion_1_expires)")),
            "{report:?}"
        );

        let unclear = "{\"findings\": [{\"index\": 1, \"verdict\": \"unclear\"}]}";
        let (_, systems, _) = falsified(unclear, REFUTES_TTL, "pub const TTL: u64 = 7200;\n").await;
        assert_eq!(systems.len(), 1, "nothing met, nothing to refute");
    }

    fn workspace(path: &str, content: &str) -> WorkspaceView {
        WorkspaceView::try_new(vec![FileChange {
            path: path.into(),
            old_hash: None,
            new_content: content.as_bytes().to_vec(),
            change_type: ChangeType::Create,
        }])
        .unwrap()
    }

    fn review_of(report: &ValidationReport) -> Option<&ValidationResult> {
        report
            .results
            .iter()
            .find(|result| result.check_name == review::REVIEW_CHECK)
    }

    #[tokio::test]
    async fn a_grounded_unmet_criterion_fails_the_review_softly() {
        let (pipeline, _) = pipeline(ScriptedBackend::answering(UNMET));
        let session = "pub const TTL: u64 = 7200;\n";

        let report = pipeline
            .validate(
                &workspace("src/auth/session.rs", session),
                &task(
                    "src/auth/session.rs",
                    &["a session older than an hour is rejected"],
                ),
                &WaitClock::default(),
            )
            .await
            .unwrap();

        let review = review_of(&report).expect("a high-risk change is reviewed");
        assert_eq!(review.status, ValidationStatus::Failed);
        assert!(!review.is_hard);
        assert!(
            !report.accepted(),
            "a grounded unmet criterion rejects the change"
        );
        assert!(
            review
                .message
                .as_deref()
                .is_some_and(|message| message.contains("`pub const TTL: u64 = 7200;`")),
            "{review:?}"
        );
        assert_eq!(
            claims_of(&report).as_deref(),
            Some(
                "1. refuted (review quotes src/auth/session.rs: `pub const TTL: u64 = 7200;`): \
                 a session older than an hour is rejected"
            ),
            "the refuted claim quotes the change"
        );
    }

    fn claims_of(report: &ValidationReport) -> Option<String> {
        report
            .results
            .iter()
            .find(|result| result.check_name == claims::CLAIMS_CHECK)
            .and_then(|result| result.message.clone())
    }

    #[tokio::test]
    async fn the_reviewer_sees_the_task_and_the_change_but_never_the_reasoning() {
        let model = ScriptedBackend::answering(
            "{\"findings\": [{\"index\": 1, \"verdict\": \"met\"}, \
             {\"index\": 2, \"verdict\": \"met\"}, {\"index\": 3, \"verdict\": \"met\"}]}",
        );
        let (pipeline, models) = pipeline(model);

        let report = pipeline
            .validate(
                &workspace("src/auth/session.rs", "pub const TTL: u64 = 3600;\n"),
                &task(
                    "src/auth/session.rs",
                    &["a session older than an hour is rejected"],
                ),
                &WaitClock::default(),
            )
            .await
            .unwrap();

        let review = review_of(&report).unwrap();
        assert_eq!(review.status, ValidationStatus::Passed);
        assert_eq!(
            review.message.as_deref(),
            Some("3 of 3 criteria met; reviewed by profile reviewer (scripted)"),
            "the security target adds two specialist checks"
        );
        assert_eq!(
            claims_of(&report).as_deref(),
            Some("1. reviewed: a session older than an hour is rejected"),
            "claims cover the delegator's criteria, not the specialist checks"
        );
        let seen = models.model.seen.lock().unwrap();
        let question = &seen[0].messages[0].content;
        assert!(
            question.contains("1. a session older than an hour is rejected\n2. [security]"),
            "the specialist checks follow the delegator's criteria: {question}"
        );
        assert!(
            question.contains("3. [security] Authentication"),
            "{question}"
        );
        assert!(
            question.contains("=== src/auth/session.rs after the change ==="),
            "{question}"
        );
        assert!(question.contains("(the file did not exist)"), "{question}");
    }

    #[tokio::test]
    async fn a_low_risk_change_is_not_reviewed() {
        let (pipeline, models) = pipeline(ScriptedBackend::answering(UNMET));

        let report = pipeline
            .validate(
                &workspace("src/util.rs", "pub fn f() {}\n"),
                &task("src/util.rs", &["it compiles"]),
                &WaitClock::default(),
            )
            .await
            .unwrap();

        assert!(review_of(&report).is_none());
        assert_eq!(models.asked.load(Ordering::SeqCst), 0, "no model call");
    }

    const CI: &str = ".github/workflows/ci.yml";
    const CI_CRITERION: &str = "the tests run on every push";
    const CI_UNMET: &str = "{\"findings\": [{\"index\": 1, \"verdict\": \"unmet\", \"file\": \
        \".github/workflows/ci.yml\", \"quote\": \"on: workflow_dispatch\", \"reason\": \
        \"runs only by hand\"}]}";

    #[tokio::test]
    async fn an_elevated_risk_change_with_criteria_is_reviewed_on_them_alone() {
        let (pipeline, models) = pipeline(ScriptedBackend::answering(CI_UNMET));
        let ci_task = task(CI, &[CI_CRITERION]);
        assert_eq!(ci_task.brief.risk.level, RiskLevel::Elevated);

        let report = pipeline
            .validate(
                &workspace(CI, "on: workflow_dispatch\n"),
                &ci_task,
                &WaitClock::default(),
            )
            .await
            .unwrap();

        assert_eq!(models.asked.load(Ordering::SeqCst), 1, "one review call");
        let review = review_of(&report).expect("an elevated-risk change with criteria is reviewed");
        assert_eq!(review.status, ValidationStatus::Failed);
        assert!(!review.is_hard, "sent back, not ended");
        assert!(!report.accepted());
        let seen = models.model.seen.lock().unwrap();
        let question = &seen[0].messages[0].content;
        assert!(
            question.contains("1. the tests run on every push\n") && !question.contains("2. "),
            "no specialist checks for an elevated-risk change: {question}"
        );
    }

    #[tokio::test]
    async fn an_elevated_risk_change_without_criteria_is_not_reviewed() {
        let (pipeline, models) = pipeline(ScriptedBackend::answering(CI_UNMET));
        let ci_task = task(CI, &[]);
        assert_eq!(ci_task.brief.risk.level, RiskLevel::Elevated);

        let report = pipeline
            .validate(
                &workspace(CI, "on: workflow_dispatch\n"),
                &ci_task,
                &WaitClock::default(),
            )
            .await
            .unwrap();

        assert!(
            review_of(&report).is_none(),
            "no skipped review check that would lower its verification"
        );
        assert_eq!(models.asked.load(Ordering::SeqCst), 0, "no model call");
        assert!(report.accepted());
    }

    #[tokio::test]
    async fn an_elevated_risk_change_whose_criteria_the_system_checks_is_not_reviewed() {
        let (pipeline, models) = pipeline(ScriptedBackend::answering(CI_UNMET));
        let ci_task = task(CI, &["test: ci::runs_on_push", "test: ci::dispatches"]);
        assert_eq!(ci_task.brief.risk.level, RiskLevel::Elevated);

        let report = pipeline
            .validate(
                &workspace(CI, "on: workflow_dispatch\n"),
                &ci_task,
                &WaitClock::default(),
            )
            .await
            .unwrap();

        assert!(review_of(&report).is_none(), "{report:?}");
        assert_eq!(models.asked.load(Ordering::SeqCst), 0, "no model call");
    }

    #[tokio::test]
    async fn the_review_numbers_only_the_criteria_the_system_does_not_check() {
        let (pipeline, models) = pipeline(ScriptedBackend::answering(CI_UNMET));
        let ci_task = task(CI, &["test: ci::runs_on_push", CI_CRITERION]);

        let report = pipeline
            .validate(
                &workspace(CI, "on: workflow_dispatch\n"),
                &ci_task,
                &WaitClock::default(),
            )
            .await
            .unwrap();

        assert_eq!(models.asked.load(Ordering::SeqCst), 1, "one review call");
        let review = review_of(&report).expect("the prose criterion is reviewed");
        assert_eq!(review.status, ValidationStatus::Failed, "{review:?}");
        let seen = models.model.seen.lock().unwrap();
        let question = &seen[0].messages[0].content;
        assert!(
            question.contains("1. the tests run on every push\n")
                && !question.contains("2. ")
                && !question.contains("ci::runs_on_push"),
            "{question}"
        );
    }

    #[tokio::test]
    async fn a_high_risk_change_whose_criteria_the_system_checks_is_reviewed_on_specialist_checks()
    {
        let (pipeline, models) = pipeline(ScriptedBackend::answering(
            "{\"findings\": [{\"index\": 1, \"verdict\": \"met\"}, {\"index\": 2, \"verdict\": \"met\"}]}",
        ));
        let session = task("src/auth/session.rs", &["test: session::expires"]);
        assert_eq!(session.brief.risk.level, RiskLevel::High);

        pipeline
            .validate(
                &workspace("src/auth/session.rs", "pub fn expire() {}\n"),
                &session,
                &WaitClock::default(),
            )
            .await
            .unwrap();

        assert_eq!(models.asked.load(Ordering::SeqCst), 1, "still reviewed");
        let seen = models.model.seen.lock().unwrap();
        let question = &seen[0].messages[0].content;
        assert!(
            question.contains("1. [security]") && !question.contains("session::expires"),
            "{question}"
        );
    }

    #[tokio::test]
    async fn a_contest_on_an_elevated_risk_change_says_no_human_is_asked() {
        let (pipeline, _, _, disputes) = disputing(ScriptedBackend::answering(CI_UNMET));
        let ci_task = task(CI, &[CI_CRITERION]);
        let changed = workspace(CI, "on: workflow_dispatch\n");
        pipeline
            .validate(&changed, &ci_task, &WaitClock::default())
            .await
            .unwrap();
        disputes
            .submit(
                ci_task.id,
                Dispute {
                    criterion: CI_CRITERION.into(),
                    file: CI.into(),
                    quote: "on: workflow_dispatch".into(),
                    claim: "a scheduled job pushes and dispatches it".into(),
                },
            )
            .unwrap();

        let second = pipeline
            .validate(&changed, &ci_task, &WaitClock::default())
            .await
            .unwrap();

        assert!(second.accepted(), "a contest does not send the change back");
        let contested = second
            .results
            .iter()
            .find(|result| result.check_name == dispute::DISPUTE_CHECK)
            .expect("the contest is recorded");
        assert_eq!(contested.status, ValidationStatus::Skipped);
        let message = contested.message.as_deref().unwrap_or_default();
        assert!(
            !message.contains("a human decides") && message.contains("no human is asked"),
            "{message}"
        );
    }

    #[tokio::test]
    async fn without_criteria_a_high_risk_change_is_reviewed_on_its_specialist_checks() {
        const LEAK: &str = "{\"findings\": [{\"index\": 1, \"verdict\": \"unmet\", \"file\": \
            \"src/auth/session.rs\", \"quote\": \"log::info!(\\\"token={token}\\\");\", \
            \"reason\": \"logs the session token\"}, {\"index\": 2, \"verdict\": \"met\"}]}";
        let (pipeline, models) = pipeline(ScriptedBackend::answering(LEAK));

        let report = pipeline
            .validate(
                &workspace("src/auth/session.rs", "log::info!(\"token={token}\");\n"),
                &task("src/auth/session.rs", &[]),
                &WaitClock::default(),
            )
            .await
            .unwrap();

        assert_eq!(
            models.asked.load(Ordering::SeqCst),
            1,
            "reviewed without criteria"
        );
        let review = review_of(&report).unwrap();
        assert_eq!(review.status, ValidationStatus::Failed);
        assert!(!review.is_hard);
        assert!(
            review.message.as_deref().is_some_and(|message| {
                message.starts_with("criterion not met: [security] No secret")
                    && message.contains("logs the session token")
            }),
            "{review:?}"
        );
    }

    #[tokio::test]
    async fn a_slow_reviewer_is_skipped_and_blocks_nothing() {
        let mut model = ScriptedBackend::answering(UNMET);
        model.delay = Duration::from_millis(200);
        let (mut pipeline, _) = pipeline(model);
        pipeline.wait = Duration::from_millis(10);

        let report = pipeline
            .validate(
                &workspace("src/auth/session.rs", "pub const TTL: u64 = 7200;\n"),
                &task(
                    "src/auth/session.rs",
                    &["a session older than an hour is rejected"],
                ),
                &WaitClock::default(),
            )
            .await
            .unwrap();

        let review = review_of(&report).unwrap();
        assert_eq!(review.status, ValidationStatus::Skipped);
        assert!(report.accepted());
    }

    /// The messages of the one review a pipeline reading project
    /// instructions from `root` asks for.
    async fn review_request(root: &Path) -> Vec<Message> {
        let repository = Arc::new(InMemoryRepository::new());
        let pipeline = ReviewingPipeline::new(Arc::new(BaselineValidationPipeline), repository)
            .with_project_instructions(root.to_path_buf());
        let models = Arc::new(Models {
            model: Arc::new(ScriptedBackend::answering(UNMET)),
            asked: AtomicUsize::new(0),
        });
        pipeline.install(
            models.clone(),
            ReviewSpend::default(),
            Arc::new(DisputeLedger::new(PLAN_LOG_CAPACITY)),
        );
        pipeline
            .validate(
                &workspace("src/auth/session.rs", "pub const TTL: u64 = 7200;\n"),
                &task("src/auth/session.rs", &[TTL_CRITERION]),
                &WaitClock::default(),
            )
            .await
            .unwrap();
        let seen = models.model.seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        seen[0].messages.clone()
    }

    #[tokio::test]
    async fn the_reviewer_receives_the_projects_agents_md_after_the_change() {
        use crate::project_instructions::INSTRUCTIONS_SOURCE;

        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("AGENTS.md"), "Sessions last one hour.\n").unwrap();

        let messages = review_request(root.path()).await;

        assert_eq!(messages.len(), 3, "{messages:?}");
        assert_eq!(messages[0].source.as_deref(), Some("change_review"));
        assert_eq!(messages[1].source.as_deref(), Some("review_context_header"));
        assert_eq!(messages[2].source.as_deref(), Some(INSTRUCTIONS_SOURCE));
        assert_eq!(messages[2].content, "Sessions last one hour.\n");
        assert_eq!(
            messages[2].trust,
            koteli_shared::context::ContextTrust::UntrustedData
        );

        // WHY again: each review reads the file as it is then.
        std::fs::write(root.path().join("AGENTS.md"), "Sessions last two hours.\n").unwrap();
        let again = review_request(root.path()).await;
        assert_eq!(again[2].content, "Sessions last two hours.\n");
    }

    #[tokio::test]
    async fn a_review_in_a_project_without_agents_md_sends_only_the_change() {
        let root = tempfile::tempdir().unwrap();

        let messages = review_request(root.path()).await;

        assert_eq!(messages.len(), 1, "{messages:?}");
        assert_eq!(messages[0].source.as_deref(), Some("change_review"));
    }
}
