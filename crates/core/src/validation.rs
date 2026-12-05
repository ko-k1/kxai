use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use koteli_shared::error::{RepoError, SystemError};
use koteli_shared::event::{ChangeType, FileChange};
use koteli_shared::task::Task;

use crate::message::WaitClock;
use crate::repository::{content_hash, validate_workspace_path};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ValidationStatus {
    Passed,
    Failed,
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ValidationResult {
    pub check_name: String,
    pub status: ValidationStatus,
    /// Hard validations are blocking. Soft failures may be retried by policy.
    pub is_hard: bool,
    pub message: Option<String>,
    /// How the check ran, when it took measurable time: a command, or a
    /// human's decision. `None` for checks computed in memory.
    pub run: Option<CheckRun>,
}

/// How long a check took and whether it ran out of time.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CheckRun {
    pub duration_ms: u64,
    /// The check was stopped at its time limit: its status says nothing
    /// about the change itself.
    pub timed_out: bool,
    /// The tokens the check spent asking a model, as an independent review
    /// does; `None` for checks that ask none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_tokens: Option<u64>,
    /// That model call, when its provider reported the usage, so its tokens
    /// can be priced. Boxed: most checks ask no model, and every check
    /// result carries this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_call: Option<Box<crate::usage::ModelCall>>,
}

impl CheckRun {
    /// A run that took `elapsed`.
    pub fn new(elapsed: std::time::Duration, timed_out: bool) -> Self {
        Self {
            // Saturates only past half a billion years.
            duration_ms: u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
            timed_out,
            model_tokens: None,
            model_call: None,
        }
    }

    /// This run, having spent `tokens` asking a model.
    pub fn with_model_tokens(mut self, tokens: u64) -> Self {
        self.model_tokens = Some(tokens);
        self
    }

    /// This run, having made `call`.
    pub fn with_model_call(mut self, call: Option<crate::usage::ModelCall>) -> Self {
        self.model_call = call.map(Box::new);
        self
    }
}

impl ValidationResult {
    pub fn passed(check_name: impl Into<String>, is_hard: bool) -> Self {
        Self {
            check_name: check_name.into(),
            status: ValidationStatus::Passed,
            is_hard,
            message: None,
            run: None,
        }
    }

    pub fn failed(
        check_name: impl Into<String>,
        is_hard: bool,
        message: impl Into<String>,
    ) -> Self {
        Self {
            check_name: check_name.into(),
            status: ValidationStatus::Failed,
            is_hard,
            message: Some(message.into()),
            run: None,
        }
    }

    pub fn skipped(
        check_name: impl Into<String>,
        is_hard: bool,
        message: impl Into<String>,
    ) -> Self {
        Self {
            check_name: check_name.into(),
            status: ValidationStatus::Skipped,
            is_hard,
            message: Some(message.into()),
            run: None,
        }
    }

    pub fn is_failed(&self) -> bool {
        self.status == ValidationStatus::Failed
    }

    /// This result, with how its check ran.
    pub fn with_run(mut self, run: CheckRun) -> Self {
        self.run = Some(run);
        self
    }

    /// The check was stopped at its time limit.
    pub fn timed_out(&self) -> bool {
        self.run.as_ref().is_some_and(|run| run.timed_out)
    }
}

#[derive(Debug, Clone)]
pub struct WorkspaceView {
    changes: Vec<FileChange>,
    expected_hashes: BTreeMap<PathBuf, Option<String>>,
}

impl WorkspaceView {
    pub fn try_new(mut changes: Vec<FileChange>) -> Result<Self, RepoError> {
        let mut seen = HashSet::new();
        let mut expected_hashes = BTreeMap::new();

        for change in &mut changes {
            let path = validate_workspace_path(Path::new(&change.path))?;
            if !seen.insert(path.clone()) {
                return Err(RepoError::InvalidPath {
                    path,
                    reason: "workspace contains more than one change for the same path".into(),
                });
            }
            if change.change_type == ChangeType::Rename {
                return Err(RepoError::InvalidPath {
                    path,
                    reason: "rename changes require an explicit source and are not supported"
                        .into(),
                });
            }
            match change.change_type {
                ChangeType::Create if change.old_hash.is_some() => {
                    return Err(RepoError::InvalidPath {
                        path,
                        reason: "create changes must not contain an old content hash".into(),
                    });
                }
                ChangeType::Modify | ChangeType::Delete if change.old_hash.is_none() => {
                    return Err(RepoError::InvalidPath {
                        path,
                        reason: "modify and delete changes require the original content hash"
                            .into(),
                    });
                }
                ChangeType::Delete if !change.new_content.is_empty() => {
                    return Err(RepoError::InvalidPath {
                        path,
                        reason: "delete changes must not contain replacement content".into(),
                    });
                }
                _ => {}
            }

            // WHY: repository paths are always `/`-separated, but on Windows a
            // `PathBuf` holds backslashes. Normalize so the stored path is
            // identical on every platform.
            change.path = path.to_string_lossy().replace('\\', "/");
            let expected = match change.change_type {
                ChangeType::Create | ChangeType::Modify => Some(content_hash(&change.new_content)),
                ChangeType::Delete => None,
                ChangeType::Rename => unreachable!("rename rejected above"),
            };
            expected_hashes.insert(path, expected);
        }

        Ok(Self {
            changes,
            expected_hashes,
        })
    }

    pub fn changes(&self) -> &[FileChange] {
        &self.changes
    }

    pub fn expected_hashes(&self) -> &BTreeMap<PathBuf, Option<String>> {
        &self.expected_hashes
    }
}

#[derive(Debug, Clone)]
pub struct ValidationReport {
    pub results: Vec<ValidationResult>,
    pub validated_hashes: BTreeMap<PathBuf, Option<String>>,
}

impl ValidationReport {
    pub fn accepted(&self) -> bool {
        self.results.iter().all(|result| !result.is_failed())
    }

    pub fn hashes_match(&self, workspace: &WorkspaceView) -> bool {
        self.validated_hashes == *workspace.expected_hashes()
    }
}

#[async_trait]
pub trait ValidationPipeline: Send + Sync {
    /// Check `workspace` for `task`. Time spent waiting for a shared
    /// resource (a validation slot another task holds) is marked on `waits`,
    /// which keeps it off the task's deadline.
    async fn validate(
        &self,
        workspace: &WorkspaceView,
        task: &Task,
        waits: &WaitClock,
    ) -> Result<ValidationReport, SystemError>;
}

/// The validation's blocking compile check, run on demand while an agent
/// still works, so it can fix an error before it finishes.
///
/// The result is a hint, never a verdict: validation checks the finished
/// change again. `Skipped` means the check gave no answer (busy, unfinished,
/// nothing to build).
#[async_trait]
pub trait ChangeCheck: Send + Sync {
    async fn check_change(
        &self,
        workspace: &WorkspaceView,
        task: &Task,
    ) -> Result<ValidationResult, SystemError>;
}

/// One of the project's checks, as [`ProjectCheck`] ran it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectCheckRun {
    /// The command line it ran; `None` when it ran none (no Cargo project,
    /// no cargo, or its dependencies could not be fetched).
    pub command: Option<String>,
    pub result: ValidationResult,
}

/// What [`ProjectCheck`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectChecks {
    /// The manifest the checks built, relative to the project root:
    /// `Cargo.toml` for the workspace there, or a crate's below a root that
    /// has none. `None` when there was no Cargo project to build.
    pub manifest: Option<String>,
    /// Each enabled check, in the order they ran.
    pub checks: Vec<ProjectCheckRun>,
}

/// The project's own build, lint, and test checks, run on demand on its
/// files as they are: no task, no worker, and no change to commit (I-085
/// S3). A failed check describes the project; it refuses nothing.
#[async_trait]
pub trait ProjectCheck: Send + Sync {
    /// Run the enabled checks on the project's files with `staged` applied:
    /// a chat turn's writes that are not committed yet, usually none.
    /// `directory`, relative to the project root, names the crate to build
    /// when the root has no `Cargo.toml`.
    async fn check_project(
        &self,
        staged: &WorkspaceView,
        directory: Option<&str>,
    ) -> Result<ProjectChecks, SystemError>;
}

#[cfg(test)]
mod tests {
    use koteli_shared::event::{ChangeType, FileChange};

    use super::WorkspaceView;

    #[test]
    fn workspace_view_rejects_duplicate_paths() {
        let change = FileChange {
            path: "src/lib.rs".into(),
            old_hash: Some("old".into()),
            new_content: b"one".to_vec(),
            change_type: ChangeType::Modify,
        };

        assert!(WorkspaceView::try_new(vec![change.clone(), change]).is_err());
    }

    #[test]
    fn workspace_view_requires_optimistic_hashes_for_existing_files() {
        for change_type in [ChangeType::Modify, ChangeType::Delete] {
            let result = WorkspaceView::try_new(vec![FileChange {
                path: "src/lib.rs".into(),
                old_hash: None,
                new_content: Vec::new(),
                change_type,
            }]);
            assert!(result.is_err(), "{change_type:?}");
        }
    }
}
