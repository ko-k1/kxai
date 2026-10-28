//! Independent review of high-risk changes (ADR-0013, slice AO7a).
//!
//! After every validation check passed, a high-risk change is shown to a
//! reviewer with its own context — the task's words, criteria, and
//! constraints, and each changed file before and after — never the
//! implementer's reasoning. `koteli_core::review` turns the answer into the
//! `Review` check; only a grounded unmet criterion rejects the change.

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use koteli_core::model::{Conversation, Message, SamplingBackend};
use koteli_core::repository::Repository;
use koteli_core::review;
use koteli_core::validation::{
    ValidationPipeline, ValidationReport, ValidationResult, ValidationStatus, WorkspaceView,
};
use koteli_shared::context::truncate_chars;
use koteli_shared::error::SystemError;
use koteli_shared::id::TaskId;
use koteli_shared::task::{RiskLevel, Task};
use tracing::info;

use super::ApplicationBehaviorFactory;
use super::plan_log::PLAN_LOG_CAPACITY;

/// How long the reviewer may take before the review is skipped.
pub const REVIEW_WAIT: Duration = Duration::from_secs(30);

const MAX_ANSWER_TOKENS: u64 = 1024;
const FILE_CHARS: usize = 8_000;

const SYSTEM_PROMPT: &str = "You review a code change against its acceptance criteria. You \
see the task, its numbered acceptance criteria, its constraints, and each changed file after \
and before the change. Decide for each criterion whether the change meets it. Reply with one \
JSON object and nothing else: {\"findings\": [{\"index\": <criterion number>, \"verdict\": \
\"met\" | \"unmet\" | \"unclear\", \"file\": \"<changed file path>\", \"quote\": \"<one line \
copied exactly from that file after the change>\", \"reason\": \"<one sentence>\"}]}. Answer \
every criterion. For unmet, quote the line of the changed file that shows it is not met; when \
you cannot point at such a line, say unclear.";

/// The profile name whose provider and model review changes when it exists.
pub const REVIEWER_PROFILE: &str = "reviewer";

/// The model a review runs on, and how the report names it.
pub struct ReviewModel {
    pub backend: Arc<dyn SamplingBackend>,
    /// `profile reviewer (<model>)` or `the implementer's model (<model>)`.
    pub label: String,
}

/// Where the reviewer's model comes from.
#[async_trait]
pub trait ReviewModels: Send + Sync {
    async fn model_for(&self, task: &Task) -> Result<ReviewModel, String>;
}

#[async_trait]
impl ReviewModels for ApplicationBehaviorFactory {
    /// The `reviewer` profile when one is configured, else the task's own.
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
                    backend: resolved.backend,
                })
                .map_err(|error| format!("the {REVIEWER_PROFILE} profile failed: {error}"));
        }
        self.resolve_chat_backend(task.agent_profile.as_deref())
            .await
            .map(|resolved| ReviewModel {
                label: format!("the implementer's model ({})", resolved.model),
                backend: resolved.backend,
            })
            .map_err(|error| error.to_string())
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

/// A validation pipeline that adds the `Review` check to a high-risk change
/// its inner pipeline accepted.
pub struct ReviewingPipeline {
    inner: Arc<dyn ValidationPipeline>,
    repository: Arc<dyn Repository>,
    /// Installed once the behavior factory exists: it is built after the
    /// workflow that owns this pipeline.
    installed: OnceLock<Installed>,
    wait: Duration,
}

struct Installed {
    models: Arc<dyn ReviewModels>,
    spend: ReviewSpend,
}

impl ReviewingPipeline {
    pub fn new(inner: Arc<dyn ValidationPipeline>, repository: Arc<dyn Repository>) -> Self {
        Self {
            inner,
            repository,
            installed: OnceLock::new(),
            wait: REVIEW_WAIT,
        }
    }

    /// Give the reviewer its models and the log its tokens go to; a second
    /// call is ignored.
    pub fn install(&self, models: Arc<dyn ReviewModels>, spend: ReviewSpend) {
        let _ = self.installed.set(Installed { models, spend });
    }

    async fn review(&self, workspace: &WorkspaceView, task: &Task) -> ValidationResult {
        if checks_for(task).is_empty() {
            return review::skipped(
                "no acceptance criteria or specialist checks to review against",
            );
        }
        let Some(installed) = self.installed.get() else {
            return review::skipped("no reviewer model is installed");
        };
        let model = match installed.models.model_for(task).await {
            Ok(model) => model,
            Err(error) => return review::skipped(format!("no reviewer model: {error}")),
        };
        let (mut result, tokens) = self.ask(workspace, task, model.backend.as_ref()).await;
        installed.spend.add(task.id, tokens);
        // WHY not on a failure: its message is the implementer's retry
        // feedback, which needs the finding, not who found it.
        if result.status != ValidationStatus::Failed {
            let message = result.message.take().unwrap_or_default();
            result.message = Some(format!("{message}; reviewed by {}", model.label));
        }
        result
    }

    /// The review's check and the tokens the provider says it spent.
    async fn ask(
        &self,
        workspace: &WorkspaceView,
        task: &Task,
        model: &dyn SamplingBackend,
    ) -> (ValidationResult, u64) {
        let criteria = checks_for(task);
        let conversation = Conversation::new(
            Some(SYSTEM_PROMPT.into()),
            vec![Message::untrusted_user(
                self.question(workspace, task).await,
                "change_review",
            )],
            MAX_ANSWER_TOKENS,
        );
        // WHY no tokens on a timeout or an error: the provider reported
        // none, and an estimate would be charged as if it were spent.
        let response = match tokio::time::timeout(self.wait, model.think(conversation)).await {
            Err(_) => {
                return (
                    review::skipped(format!("no answer within {:?}", self.wait)),
                    0,
                );
            }
            Ok(Err(error)) => {
                return (review::skipped(format!("the reviewer failed: {error}")), 0);
            }
            Ok(Ok(response)) => response,
        };
        let check = match review::parse(&response.content, &criteria) {
            Ok(findings) => review::check(&review::ground(findings, workspace.changes())),
            Err(error) => review::skipped(format!("the reviewer's {error}")),
        };
        (check, response.token_usage)
    }

    /// The task's words and each changed file after and before the change.
    ///
    /// WHY no proposal reasoning: the reviewer judges the change, not the
    /// implementer's account of it.
    async fn question(&self, workspace: &WorkspaceView, task: &Task) -> String {
        let mut question = format!("Task: {}\n\nAcceptance criteria:\n", task.description);
        for (index, criterion) in checks_for(task).iter().enumerate() {
            question.push_str(&format!("{}. {criterion}\n", index + 1));
        }
        if !task.brief.constraints.is_empty() {
            question.push_str("\nConstraints:\n");
            for constraint in &task.brief.constraints {
                question.push_str(&format!("- {constraint}\n"));
            }
        }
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

/// What the review checks: the delegator's acceptance criteria, then the
/// specialist checks for what made the task high-risk, numbered in that
/// order for the reviewer.
fn checks_for(task: &Task) -> Vec<String> {
    let mut checks = task.brief.acceptance_criteria.clone();
    checks.extend(review::specialist_checks(&task.brief.risk));
    checks
}

#[async_trait]
impl ValidationPipeline for ReviewingPipeline {
    async fn validate(
        &self,
        workspace: &WorkspaceView,
        task: &Task,
    ) -> Result<ValidationReport, SystemError> {
        let mut report = self.inner.validate(workspace, task).await?;
        // WHY after the checks: a change they reject costs no model call.
        if task.brief.risk.level != RiskLevel::High || !report.accepted() {
            return Ok(report);
        }
        let result = self.review(workspace, task).await;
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
        Ok(report)
    }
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
            })
        }
    }

    fn factory(profiles: &[(&str, &str)]) -> ApplicationBehaviorFactory {
        let profiles = profiles
            .iter()
            .map(|(name, provider)| {
                let profile = koteli_core::agent::AgentProfile {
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
        let repository = Arc::new(InMemoryRepository::new());
        let pipeline = ReviewingPipeline::new(Arc::new(BaselineValidationPipeline), repository);
        let models = Arc::new(Models {
            model: Arc::new(model),
            asked: AtomicUsize::new(0),
        });
        let spend = ReviewSpend::default();
        pipeline.install(models.clone(), spend.clone());
        (pipeline, models, spend)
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

            pipeline.validate(&changed, &session_task).await.unwrap();
            pipeline.validate(&changed, &session_task).await.unwrap();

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
            .validate(&workspace("src/util.rs", "pub fn f() {}\n"), &util)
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
            )
            .await
            .unwrap();

        assert!(review_of(&report).is_none());
        assert_eq!(models.asked.load(Ordering::SeqCst), 0, "no model call");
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
            )
            .await
            .unwrap();

        let review = review_of(&report).unwrap();
        assert_eq!(review.status, ValidationStatus::Skipped);
        assert!(report.accepted());
    }
}
