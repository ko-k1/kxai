use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use koteli_shared::error::{RepoError, SystemError};
use koteli_shared::event::{ChangeType, FileChange};
use koteli_shared::task::Task;

use crate::repository::{content_hash, validate_workspace_path};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValidationStatus {
    Passed,
    Failed,
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationResult {
    pub check_name: String,
    pub status: ValidationStatus,
    /// Hard validations are blocking. Soft failures may be retried by policy.
    pub is_hard: bool,
    pub message: Option<String>,
}

impl ValidationResult {
    pub fn passed(check_name: impl Into<String>, is_hard: bool) -> Self {
        Self {
            check_name: check_name.into(),
            status: ValidationStatus::Passed,
            is_hard,
            message: None,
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
        }
    }

    pub fn is_failed(&self) -> bool {
        self.status == ValidationStatus::Failed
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

            change.path = path.to_string_lossy().to_string();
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
    async fn validate(
        &self,
        workspace: &WorkspaceView,
        task: &Task,
    ) -> Result<ValidationReport, SystemError>;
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
