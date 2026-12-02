//! `check_change`: a worker compiles its own edits before it finishes.
//!
//! WHY: a compile error found by validation ends the task with no retry; the
//! same error found here costs one more model turn. The tool takes no
//! arguments and runs only the validation's own blocking check, so it
//! executes nothing validation would not execute on the finished change.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use koteli_core::agent::ChangeCheckUse;
use koteli_core::repository::WorkspaceRepository;
use koteli_core::tool::{Tool, ToolDef, ToolResult};
use koteli_core::validation::{ChangeCheck, ValidationResult, ValidationStatus, WorkspaceView};
use koteli_shared::task::Task;
use serde_json::{Value, json};

pub const CHECK_CHANGE_TOOL: &str = "check_change";

/// Checks one attempt may run.
///
/// WHY: each holds the project's only build slot, which validations of other
/// tasks wait for; a worker that keeps checking is guessing, not fixing.
pub const MAX_CHECKS_PER_ATTEMPT: usize = 5;

pub struct CheckChange {
    checker: Arc<dyn ChangeCheck>,
    /// The worker's private overlay: the edits it has made so far.
    workspace: Arc<WorkspaceRepository>,
    task: Task,
    calls: AtomicUsize,
    used: Arc<std::sync::Mutex<ChangeCheckUse>>,
    background: Arc<BackgroundChecks>,
}

/// What a check that ran without waiting found (I-059 S4c).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinishedCheck {
    /// The message for the worker's next turn.
    pub text: String,
    /// Whether it found something to fix (a failed or refused check).
    pub failed: bool,
}

/// The attempt's `check_change` running in the background, at most one.
///
/// INVARIANT: owned by the attempt: dropping it cancels a check still
/// running, and its result is read once, by the worker's next turn or by
/// its final answer.
#[derive(Debug, Default)]
pub struct BackgroundChecks {
    running: std::sync::Mutex<Option<tokio::task::JoinHandle<FinishedCheck>>>,
}

impl BackgroundChecks {
    fn lock(&self) -> std::sync::MutexGuard<'_, Option<tokio::task::JoinHandle<FinishedCheck>>> {
        self.running
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Whether a check started without waiting has not been read yet.
    pub fn pending(&self) -> bool {
        self.lock().is_some()
    }

    /// The finished check's result, without waiting for a running one.
    pub async fn take_finished(&self) -> Option<FinishedCheck> {
        let handle = {
            let mut running = self.lock();
            if !running
                .as_ref()
                .is_some_and(tokio::task::JoinHandle::is_finished)
            {
                return None;
            }
            running.take()?
        };
        Some(joined(handle.await))
    }

    /// The check's result, waiting for it if it still runs.
    pub async fn wait(&self) -> Option<FinishedCheck> {
        let handle = self.lock().take()?;
        Some(joined(handle.await))
    }
}

impl Drop for BackgroundChecks {
    fn drop(&mut self) {
        if let Some(handle) = self.lock().take() {
            handle.abort();
        }
    }
}

fn joined(result: Result<FinishedCheck, tokio::task::JoinError>) -> FinishedCheck {
    result.unwrap_or_else(|error| {
        tracing::warn!(%error, "a background check_change stopped before it answered");
        FinishedCheck {
            text: format!(
                "check_change result, started without waiting: the check stopped: {error}"
            ),
            failed: false,
        }
    })
}

fn count(used: &std::sync::Mutex<ChangeCheckUse>, result: &ValidationResult) {
    let mut used = used
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    used.calls += 1;
    match result.status {
        ValidationStatus::Passed => used.passed += 1,
        // WHY only with a run: a refusal built nothing, so it found no
        // compile error.
        ValidationStatus::Failed if result.run.is_some() => used.failed += 1,
        _ => {}
    }
}

impl CheckChange {
    /// A tool for one attempt of `task`, checking the edits in `workspace`.
    pub fn new(
        checker: Arc<dyn ChangeCheck>,
        workspace: Arc<WorkspaceRepository>,
        task: Task,
    ) -> Self {
        Self {
            checker,
            workspace,
            task,
            calls: AtomicUsize::new(0),
            used: Arc::new(std::sync::Mutex::new(ChangeCheckUse::default())),
            background: Arc::new(BackgroundChecks::default()),
        }
    }

    /// The checks this tool starts without waiting, for the worker to read.
    pub fn background(&self) -> Arc<BackgroundChecks> {
        self.background.clone()
    }

    /// How this attempt used the tool so far.
    pub fn used(&self) -> ChangeCheckUse {
        *self
            .used
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

#[async_trait]
impl Tool for CheckChange {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: CHECK_CHANGE_TOOL.into(),
            description: format!(
                "Compile the project with the edits you have made so far (cargo check) and \
                 return the first errors. Use it after a non-trivial edit, before you finish: \
                 a compile error found after you finish fails the task. Takes no arguments; \
                 at most {MAX_CHECKS_PER_ATTEMPT} calls. Lint and tests still run after you \
                 finish. Pass {{\"wait\": false}} to keep working while it builds: its result \
                 arrives before a later turn."
            ),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "wait": {
                        "type": "boolean",
                        "description": "false: start the check on the edits so far and continue; its result arrives before a later turn (default true)"
                    }
                }
            }),
            is_destructive: false,
        }
    }

    async fn call(&self, args: Value) -> ToolResult {
        let wait = args.get("wait").and_then(Value::as_bool).unwrap_or(true);
        // WHY before the count: a refused second start used no build slot.
        if !wait && self.background.pending() {
            return ToolResult::Text(
                "A check you started without waiting has not reported yet; its result arrives \
                 before a later turn."
                    .into(),
            );
        }
        let changes = match self.workspace.pending_changes() {
            Ok(changes) => changes,
            Err(error) => return ToolResult::Error(format!("check_change error: {error}")),
        };
        if changes.is_empty() {
            return ToolResult::Text("You have not changed any file yet; nothing to check.".into());
        }
        if self.calls.fetch_add(1, Ordering::Relaxed) >= MAX_CHECKS_PER_ATTEMPT {
            return ToolResult::Error(format!(
                "check_change already ran {MAX_CHECKS_PER_ATTEMPT} times in this attempt; \
                 finish, and validation checks the change"
            ));
        }
        let workspace = match WorkspaceView::try_new(changes) {
            Ok(workspace) => workspace,
            Err(error) => return ToolResult::Error(format!("check_change error: {error}")),
        };
        if !wait {
            let (checker, task, used) =
                (self.checker.clone(), self.task.clone(), self.used.clone());
            let handle = tokio::spawn(async move {
                let (text, failed) = match checker.check_change(&workspace, &task).await {
                    Ok(result) => {
                        count(&used, &result);
                        (
                            render(&result),
                            matches!(result.status, ValidationStatus::Failed),
                        )
                    }
                    Err(error) => (format!("check_change error: {error}"), false),
                };
                FinishedCheck {
                    text: format!("check_change result, started without waiting: {text}"),
                    failed,
                }
            });
            *self.background.lock() = Some(handle);
            return ToolResult::Text(
                "Check started on the edits so far; its result arrives before a later turn. \
                 Keep working."
                    .into(),
            );
        }
        match self.checker.check_change(&workspace, &self.task).await {
            Ok(result) => {
                count(&self.used, &result);
                ToolResult::Text(render(&result))
            }
            Err(error) => ToolResult::Error(format!("check_change error: {error}")),
        }
    }
}

fn render(result: &ValidationResult) -> String {
    let message = result.message.as_deref().unwrap_or_default();
    let took = result
        .run
        .as_ref()
        .map(|run| format!(", {:.1} s", run.duration_ms as f64 / 1000.0))
        .unwrap_or_default();
    match result.status {
        ValidationStatus::Passed => format!(
            "The project builds with your changes (cargo check{took}). Lint and tests run \
             after you finish."
        ),
        ValidationStatus::Failed if result.run.is_none() => format!(
            "{} refused your change, so nothing was built: {message}",
            result.check_name
        ),
        ValidationStatus::Failed => {
            format!("cargo check failed{took}:\n{message}\nFix these errors, then check again.")
        }
        ValidationStatus::Skipped => format!("No verdict: {message}."),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Mutex;

    use koteli_core::repository::Repository;
    use koteli_core::validation::CheckRun;
    use koteli_shared::error::SystemError;

    use super::*;
    use crate::test_support::TestRepository;

    /// The paths and contents of one check's changes.
    type Checked = Vec<(String, Vec<u8>)>;

    /// Answers `result` and keeps what it was asked to check.
    struct Recorder {
        result: ValidationResult,
        seen: Mutex<Vec<Checked>>,
    }

    #[async_trait]
    impl ChangeCheck for Recorder {
        async fn check_change(
            &self,
            workspace: &WorkspaceView,
            _task: &Task,
        ) -> Result<ValidationResult, SystemError> {
            self.seen.lock().unwrap().push(
                workspace
                    .changes()
                    .iter()
                    .map(|change| (change.path.clone(), change.new_content.clone()))
                    .collect(),
            );
            Ok(self.result.clone())
        }
    }

    async fn setup(
        result: ValidationResult,
    ) -> (CheckChange, Arc<Recorder>, Arc<WorkspaceRepository>) {
        let base = Arc::new(TestRepository::new());
        base.write_file(Path::new("src/lib.rs"), b"old")
            .await
            .unwrap();
        let workspace = Arc::new(WorkspaceRepository::new(base));
        let recorder = Arc::new(Recorder {
            result,
            seen: Mutex::new(Vec::new()),
        });
        let tool = CheckChange::new(recorder.clone(), workspace.clone(), task());
        (tool, recorder, workspace)
    }

    fn task() -> Task {
        use koteli_shared::id::TaskId;
        use koteli_shared::task::{ContextKind, ContextRef, Scope, TaskBudget, TaskState};
        Task {
            id: TaskId::new(),
            description: "check".into(),
            kind: "implement".into(),
            state: TaskState::Running,
            priority: 0,
            dependencies: Vec::new(),
            owner: None,
            context_refs: vec![ContextRef {
                kind: ContextKind::File,
                id: "src/lib.rs".into(),
                scope: Scope::ReadWrite,
            }],
            budget: TaskBudget::default(),
            created_at: chrono::Utc::now(),
            deadline: None,
            agent_profile: None,
            model: None,
            model_profile: None,
            tool_permissions: Default::default(),
            retry_feedback: Vec::new(),
            brief: Default::default(),
            session: None,
            parent: None,
            resumes: None,
        }
    }

    fn text(result: ToolResult) -> String {
        match result {
            ToolResult::Text(text) => text,
            ToolResult::Error(error) => panic!("tool error: {error}"),
        }
    }

    /// Answers `result` once released, and says when its run was dropped.
    struct Gated {
        result: ValidationResult,
        release: tokio::sync::Notify,
        dropped: Arc<std::sync::atomic::AtomicBool>,
    }

    struct SetOnDrop(Arc<std::sync::atomic::AtomicBool>);

    impl Drop for SetOnDrop {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    #[async_trait]
    impl ChangeCheck for Gated {
        async fn check_change(
            &self,
            _workspace: &WorkspaceView,
            _task: &Task,
        ) -> Result<ValidationResult, SystemError> {
            let _guard = SetOnDrop(self.dropped.clone());
            self.release.notified().await;
            Ok(self.result.clone())
        }
    }

    async fn gated() -> (CheckChange, Arc<Gated>) {
        let base = Arc::new(TestRepository::new());
        base.write_file(Path::new("src/lib.rs"), b"old")
            .await
            .unwrap();
        let workspace = Arc::new(WorkspaceRepository::new(base));
        workspace
            .write_file(Path::new("src/lib.rs"), b"new")
            .await
            .unwrap();
        let checker = Arc::new(Gated {
            result: ValidationResult::failed("TypeCheck", true, "src/lib.rs:1:1: error: boom")
                .with_run(CheckRun {
                    duration_ms: 10,
                    timed_out: false,
                    model_tokens: None,
                    model_call: None,
                }),
            release: tokio::sync::Notify::new(),
            dropped: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        });
        let tool = CheckChange::new(checker.clone(), workspace, task());
        (tool, checker)
    }

    #[tokio::test]
    async fn a_check_started_without_waiting_answers_at_once_and_reports_later() {
        let (tool, checker) = gated().await;
        let background = tool.background();

        let started = text(tool.call(json!({ "wait": false })).await);
        let again = text(tool.call(json!({ "wait": false })).await);

        assert!(started.starts_with("Check started"), "{started}");
        assert!(again.contains("has not reported yet"), "{again}");
        assert_eq!(background.take_finished().await, None, "still building");
        checker.release.notify_one();
        let mut finished = None;
        for _ in 0..200 {
            finished = background.take_finished().await;
            if finished.is_some() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        let finished = finished.expect("the check's result, read without waiting");
        assert!(finished.failed);
        assert!(
            finished
                .text
                .starts_with("check_change result, started without waiting: cargo check failed"),
            "{}",
            finished.text
        );
        assert!(finished.text.contains("error: boom"));
        assert_eq!(background.wait().await, None, "read once");
        assert_eq!(
            tool.used().calls,
            1,
            "the refused second start built nothing"
        );
        assert_eq!(tool.used().failed, 1);
    }

    #[tokio::test]
    async fn a_background_check_ends_with_its_attempt() {
        let (tool, checker) = gated().await;
        let _ = text(tool.call(json!({ "wait": false })).await);
        tokio::task::yield_now().await;

        drop(tool);

        for _ in 0..100 {
            if checker.dropped.load(Ordering::SeqCst) {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        panic!("the check kept running after its attempt ended");
    }

    #[tokio::test]
    async fn it_checks_the_overlays_edits_not_the_base() {
        let failed = ValidationResult::failed("TypeCheck", true, "src/lib.rs:1:1: error: boom")
            .with_run(CheckRun {
                duration_ms: 1500,
                timed_out: false,
                model_tokens: None,
                model_call: None,
            });
        let (tool, recorder, workspace) = setup(failed).await;
        workspace
            .write_file(Path::new("src/lib.rs"), b"new")
            .await
            .unwrap();

        let answer = text(tool.call(json!({})).await);

        assert!(answer.contains("cargo check failed, 1.5 s"), "{answer}");
        assert!(answer.contains("src/lib.rs:1:1: error: boom"), "{answer}");
        assert_eq!(
            *recorder.seen.lock().unwrap(),
            vec![vec![("src/lib.rs".to_string(), b"new".to_vec())]]
        );
    }

    #[tokio::test]
    async fn an_untouched_overlay_has_nothing_to_check_and_costs_no_call() {
        let (tool, recorder, workspace) = setup(ValidationResult::passed("TypeCheck", true)).await;

        let answer = text(tool.call(json!({})).await);

        assert!(answer.contains("nothing to check"), "{answer}");
        assert!(recorder.seen.lock().unwrap().is_empty());
        workspace
            .write_file(Path::new("src/lib.rs"), b"new")
            .await
            .unwrap();
        for _ in 0..MAX_CHECKS_PER_ATTEMPT {
            assert!(text(tool.call(json!({})).await).contains("builds"));
        }
    }

    #[tokio::test]
    async fn the_call_after_the_bound_is_refused_without_checking() {
        let (tool, recorder, workspace) = setup(ValidationResult::passed("TypeCheck", true)).await;
        workspace
            .write_file(Path::new("src/lib.rs"), b"new")
            .await
            .unwrap();
        for _ in 0..MAX_CHECKS_PER_ATTEMPT {
            text(tool.call(json!({})).await);
        }

        assert!(matches!(tool.call(json!({})).await, ToolResult::Error(_)));
        assert_eq!(recorder.seen.lock().unwrap().len(), MAX_CHECKS_PER_ATTEMPT);
    }

    #[tokio::test]
    async fn each_check_is_counted_by_what_it_found() {
        let failed = ValidationResult::failed("TypeCheck", true, "error").with_run(CheckRun {
            duration_ms: 10,
            timed_out: false,
            model_tokens: None,
            model_call: None,
        });
        let (tool, _, workspace) = setup(failed).await;
        assert_eq!(tool.used(), ChangeCheckUse::default());
        workspace
            .write_file(Path::new("src/lib.rs"), b"new")
            .await
            .unwrap();

        text(tool.call(json!({})).await);
        text(tool.call(json!({})).await);

        assert_eq!(
            tool.used(),
            ChangeCheckUse {
                calls: 2,
                passed: 0,
                failed: 2
            }
        );
    }

    #[test]
    fn refusals_and_missing_verdicts_read_differently_from_compile_errors() {
        let refused = render(&ValidationResult::failed(
            "SourcePolicy",
            true,
            "src/lib.rs contains forbidden pattern 'unsafe {'",
        ));
        assert!(refused.starts_with("SourcePolicy refused your change, so nothing was built"));
        let busy = render(&ValidationResult::skipped(
            "TypeCheck",
            true,
            "the build slot stayed busy",
        ));
        assert_eq!(busy, "No verdict: the build slot stayed busy.");
    }
}
