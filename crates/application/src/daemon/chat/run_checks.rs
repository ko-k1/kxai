//! `run_checks` for a daemon turn: the project's own checks, run through the
//! daemon's validation pipeline on the files with the turn's uncommitted
//! ones (I-085 S3), or, for a turn in place, where its `bash` runs
//! (ADR-0025 Decision 5).

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use koteli_core::repository::WorkspaceRepository;
use koteli_core::tool::{Tool, ToolDef, ToolResult};
use koteli_core::validation::{ProjectCheck, WorkspaceView};
use koteli_shared::task::ToolPermissions;
use serde_json::Value;
use tracing::info;

use crate::chat_tools::coding_task::delegation_granted;
use crate::chat_tools::paths::{root_prefix, to_outer};
use crate::chat_tools::run_checks::{self, RunChecksArgs};

/// The `run_checks` tool for one turn, or `None` when it may not run them.
///
/// Presence is authorization, as for `run_coding_task`: the turn's grant
/// allows delegation, since building and testing runs the project's code
/// (I-085 D2), and the turn is rooted inside the task repository, whose
/// files the checks build.
pub(super) fn turn_tool(
    checker: &Arc<dyn ProjectCheck>,
    permissions: ToolPermissions,
    repository_root: &Path,
    turn_root: &Path,
    overlay: Arc<WorkspaceRepository>,
) -> Option<Arc<dyn Tool>> {
    if !delegation_granted(permissions) {
        return None;
    }
    let prefix = match root_prefix(repository_root, turn_root) {
        Ok(prefix) => prefix,
        Err(reason) => {
            info!("run_checks is not offered: {reason}");
            return None;
        }
    };
    Some(Arc::new(RunChecks {
        checker: checker.clone(),
        prefix,
        overlay,
    }))
}

struct RunChecks {
    checker: Arc<dyn ProjectCheck>,
    /// The turn root inside the task repository, `/`-joined; empty at the
    /// repository root.
    prefix: String,
    /// The turn's uncommitted writes, checked with the files on disk.
    overlay: Arc<WorkspaceRepository>,
}

#[async_trait]
impl Tool for RunChecks {
    fn def(&self) -> ToolDef {
        run_checks::definition()
    }

    async fn call(&self, args: Value) -> ToolResult {
        match self.run(&args).await {
            Ok(report) => ToolResult::Text(report),
            Err(reason) => ToolResult::Error(reason),
        }
    }
}

impl RunChecks {
    /// WHY a failed check is `Ok`: the call did what was asked, and what it
    /// found is the answer (I-085 D2). Only a call that could not run the
    /// checks is an error.
    async fn run(&self, args: &Value) -> Result<String, String> {
        let args = RunChecksArgs::parse(args)?;
        // WHY the turn's writes: a turn that edited a file and then asks
        // whether the project builds means with its edit.
        let staged: Vec<_> = self
            .overlay
            .pending_changes()
            .map_err(|error| format!("could not read this turn's changes: {error}"))?
            .into_iter()
            .map(|mut change| {
                change.path = to_outer(&self.prefix, &change.path);
                change
            })
            .collect();
        let count = staged.len();
        let staged = WorkspaceView::try_new(staged)
            .map_err(|error| format!("could not check this turn's changes: {error}"))?;
        // WHY the turn root when none is named: a turn rooted in a crate
        // below a root with no manifest means that crate.
        let directory = match (&args.directory, self.prefix.is_empty()) {
            (Some(directory), _) => Some(to_outer(&self.prefix, directory)),
            (None, false) => Some(self.prefix.clone()),
            (None, true) => None,
        };
        let checks = self
            .checker
            .check_project(&staged, directory.as_deref())
            .await
            .map_err(|error| format!("the project's checks could not run: {error}"))?;
        Ok(run_checks::report(
            &checks,
            args.directory.as_deref(),
            count,
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use koteli_core::repository::content_hash;
    use koteli_core::validation::{ProjectCheckRun, ProjectChecks, ValidationResult};
    use koteli_infrastructure::repository::WorkingTreeRepository;
    use koteli_shared::error::SystemError;
    use koteli_shared::event::{ChangeType, FileChange};
    use serde_json::json;

    use super::*;

    /// Answers with `result` for every check and records what it was asked.
    struct Recorder {
        result: ValidationResult,
        asked: Mutex<Vec<(Vec<String>, Option<String>)>>,
    }

    impl Recorder {
        fn new(result: ValidationResult) -> Arc<Self> {
            Arc::new(Self {
                result,
                asked: Mutex::new(Vec::new()),
            })
        }
    }

    #[async_trait]
    impl ProjectCheck for Recorder {
        async fn check_project(
            &self,
            staged: &WorkspaceView,
            directory: Option<&str>,
        ) -> Result<ProjectChecks, SystemError> {
            self.asked.lock().unwrap().push((
                staged
                    .changes()
                    .iter()
                    .map(|change| change.path.clone())
                    .collect(),
                directory.map(str::to_owned),
            ));
            Ok(ProjectChecks {
                manifest: Some("Cargo.toml".into()),
                checks: vec![ProjectCheckRun {
                    command: Some("cargo check --workspace --quiet".into()),
                    result: self.result.clone(),
                }],
            })
        }
    }

    fn grant(write: bool, bash: bool) -> ToolPermissions {
        ToolPermissions {
            read: true,
            write,
            bash,
            web: true,
        }
    }

    fn overlay(root: &Path) -> Arc<WorkspaceRepository> {
        Arc::new(WorkspaceRepository::new(Arc::new(
            WorkingTreeRepository::new(root.to_path_buf()),
        )))
    }

    #[test]
    fn only_a_turn_that_may_delegate_inside_the_repository_is_offered_it() {
        let base = tempfile::tempdir().unwrap();
        let repository = base.path().join("repository");
        std::fs::create_dir_all(repository.join("sub")).unwrap();
        std::fs::create_dir_all(base.path().join("elsewhere")).unwrap();
        let checker: Arc<dyn ProjectCheck> = Recorder::new(ValidationResult::passed("x", true));
        let offered = |root: &Path, permissions| {
            turn_tool(&checker, permissions, &repository, root, overlay(root)).is_some()
        };

        assert!(offered(&repository, grant(true, true)));
        assert!(offered(&repository.join("sub"), grant(true, true)));
        assert!(!offered(&repository, grant(true, false)), "checks run code");
        assert!(!offered(&repository, grant(false, true)));
        assert!(!offered(&base.path().join("elsewhere"), grant(true, true)));
    }

    #[tokio::test]
    async fn a_failed_check_is_the_answer_with_the_turns_files_checked() {
        let base = tempfile::tempdir().unwrap();
        let repository = base.path().join("repository");
        let turn_root = repository.join("tool");
        std::fs::create_dir_all(turn_root.join("src")).unwrap();
        std::fs::write(turn_root.join("src/lib.rs"), "old\n").unwrap();
        let recorder = Recorder::new(ValidationResult::failed(
            "TypeCheck",
            true,
            "error[E0308]: mismatched types",
        ));
        let checker: Arc<dyn ProjectCheck> = recorder.clone();
        let turn_overlay = overlay(&turn_root);
        turn_overlay
            .stage(&[FileChange {
                path: "src/lib.rs".into(),
                old_hash: Some(content_hash(b"old\n")),
                new_content: b"new\n".to_vec(),
                change_type: ChangeType::Modify,
            }])
            .unwrap();
        let tool = turn_tool(
            &checker,
            grant(true, true),
            &repository,
            &turn_root,
            turn_overlay,
        )
        .unwrap();

        let result = tool.call(json!({})).await;
        let ToolResult::Text(text) = result else {
            panic!("a failed check is not an error: {result:?}");
        };
        assert!(
            text.contains("- `TypeCheck` failed: `cargo check"),
            "{text}"
        );
        assert!(text.contains("error[E0308]"), "{text}");
        assert!(
            text.contains("Result: 1 of 1 checks failed (TypeCheck)."),
            "{text}"
        );
        assert!(
            text.contains("Checked with 1 file this turn changed"),
            "{text}"
        );

        let result = tool.call(json!({ "directory": "inner" })).await;
        assert!(matches!(result, ToolResult::Text(_)), "{result:?}");
        assert_eq!(
            *recorder.asked.lock().unwrap(),
            [
                (vec!["tool/src/lib.rs".to_owned()], Some("tool".to_owned())),
                (
                    vec!["tool/src/lib.rs".to_owned()],
                    Some("tool/inner".to_owned())
                ),
            ],
            "the repository names the turn's paths"
        );
    }

    #[tokio::test]
    async fn arguments_outside_the_root_reach_no_check() {
        let root = tempfile::tempdir().unwrap();
        let recorder = Recorder::new(ValidationResult::passed("TypeCheck", true));
        let checker: Arc<dyn ProjectCheck> = recorder.clone();
        let tool = turn_tool(
            &checker,
            grant(true, true),
            root.path(),
            root.path(),
            overlay(root.path()),
        )
        .unwrap();

        let result = tool.call(json!({ "directory": "../elsewhere" })).await;
        assert!(matches!(result, ToolResult::Error(_)), "{result:?}");
        assert!(recorder.asked.lock().unwrap().is_empty());

        let result = tool.call(json!({})).await;
        assert!(matches!(result, ToolResult::Text(_)), "{result:?}");
        assert_eq!(
            *recorder.asked.lock().unwrap(),
            [(Vec::<String>::new(), None)]
        );
    }
}
