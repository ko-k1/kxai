use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use koteli_core::repository::{content_hash, is_reserved_repository_path};
pub use koteli_core::validation::{
    CheckRun, ValidationPipeline, ValidationReport, ValidationResult, ValidationStatus,
    WorkspaceView,
};
use koteli_shared::error::SystemError;
use koteli_shared::event::ChangeType;
use koteli_shared::task::Task;
use tempfile::TempDir;
use tokio::process::Command;

use crate::process::{MAX_PROCESS_STREAM_BYTES, ProcessError, run_bounded_output};
use crate::project_path::is_reparse_point;

const MAX_MATERIALIZED_FILE_BYTES: u64 = 16 * 1024 * 1024;

/// Baseline validator used when no materialized project checkout is available.
///
/// It validates hash binding while reporting unavailable external checks as
/// skipped rather than claiming they passed.
pub struct BaselineValidationPipeline;

#[async_trait]
impl ValidationPipeline for BaselineValidationPipeline {
    async fn validate(
        &self,
        workspace: &WorkspaceView,
        _task: &Task,
    ) -> Result<ValidationReport, SystemError> {
        Ok(ValidationReport {
            results: [
                ValidationResult::skipped("TypeCheck", true, "no materialized project checkout"),
                ValidationResult::skipped("Lint", false, "no materialized project checkout"),
                ValidationResult::skipped("Tests", false, "no materialized project checkout"),
                ValidationResult::skipped("Semantic", false, "semantic validation is unavailable"),
            ]
            .into_iter()
            .collect(),
            validated_hashes: workspace.expected_hashes().clone(),
        })
    }
}

#[derive(Clone)]
pub struct ValidationConfig {
    pub run_ast: bool,
    pub run_typecheck: bool,
    pub run_lint: bool,
    pub run_source_policy: bool,
    pub run_tests: bool,
    pub run_semantic: bool,
    pub timeout: Duration,
}

impl Default for ValidationConfig {
    fn default() -> Self {
        Self {
            run_ast: true,
            run_typecheck: true,
            run_lint: true,
            run_source_policy: true,
            run_tests: true,
            run_semantic: true,
            timeout: Duration::from_secs(120),
        }
    }
}

pub struct CommandValidationPipeline {
    repo_path: PathBuf,
    config: ValidationConfig,
    cargo_available: bool,
}

impl CommandValidationPipeline {
    pub fn new(repo_path: PathBuf, config: ValidationConfig) -> Self {
        let cargo_available = Self::probe_cargo();
        Self {
            repo_path,
            config,
            cargo_available,
        }
    }

    fn probe_cargo() -> bool {
        std::process::Command::new("cargo")
            .arg("--version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    }

    async fn run_command(
        &self,
        workspace_root: &Path,
        name: &str,
        program: &str,
        args: &[&str],
        hard: bool,
    ) -> ValidationResult {
        let mut command = Command::new(program);
        command
            .args(args)
            .current_dir(workspace_root)
            .env("CARGO_TARGET_DIR", workspace_root.join("target"))
            .kill_on_drop(true)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let started = std::time::Instant::now();
        let output = match run_bounded_output(
            command,
            self.config.timeout,
            MAX_PROCESS_STREAM_BYTES,
        )
        .await
        {
            Ok(output) => output,
            Err(error) => {
                // WHY from the variant: whether a check ran out of time is
                // data for retry decisions (S3), never read from its text.
                let timed_out = matches!(error, ProcessError::Timeout(_));
                return ValidationResult::failed(name, hard, error.to_string())
                    .with_run(CheckRun::new(started.elapsed(), timed_out));
            }
        };
        let run = CheckRun::new(started.elapsed(), false);

        if output.status.success() {
            ValidationResult::passed(name, hard).with_run(run)
        } else {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let stdout = String::from_utf8_lossy(&output.stdout);
            let message = if !stderr.trim().is_empty() {
                stderr.lines().take(8).collect::<Vec<_>>().join("\n")
            } else {
                stdout.lines().take(8).collect::<Vec<_>>().join("\n")
            };
            ValidationResult::failed(name, hard, message).with_run(run)
        }
    }

    fn utf8_validation(&self, workspace: &WorkspaceView) -> ValidationResult {
        for change in workspace.changes() {
            if change.change_type != ChangeType::Delete
                && std::str::from_utf8(&change.new_content).is_err()
            {
                return ValidationResult::failed(
                    "UTF-8",
                    true,
                    format!("{} is not valid UTF-8 text", change.path),
                );
            }
        }
        ValidationResult::passed("UTF-8", true)
    }

    fn source_policy_validation(&self, workspace: &WorkspaceView) -> ValidationResult {
        let forbidden = [
            "unsafe {",
            "std::process::Command",
            "OPENAI_API_KEY",
            "ANTHROPIC_API_KEY",
        ];
        for change in workspace.changes() {
            if change.change_type == ChangeType::Delete {
                continue;
            }
            let content = String::from_utf8_lossy(&change.new_content);
            for pattern in forbidden {
                if content.contains(pattern) {
                    return ValidationResult::failed(
                        "SourcePolicy",
                        true,
                        format!("{} contains forbidden pattern '{pattern}'", change.path),
                    );
                }
            }
        }
        ValidationResult::passed("SourcePolicy", true)
    }

    fn semantic_validation(&self, task: &Task, workspace: &WorkspaceView) -> ValidationResult {
        for change in workspace.changes() {
            let path = PathBuf::from(&change.path);
            if !task.can_write_path(&path) {
                return ValidationResult::failed(
                    "Semantic",
                    true,
                    format!("out-of-scope write attempted: {}", change.path),
                );
            }
        }
        ValidationResult::passed("Semantic", true)
    }

    fn unavailable_result(&self, name: &str, hard: bool) -> ValidationResult {
        if hard {
            ValidationResult::failed(
                name,
                true,
                "required cargo executable is not available on PATH",
            )
        } else {
            ValidationResult::skipped(
                name,
                false,
                "optional check skipped because cargo is not available on PATH",
            )
        }
    }

    fn disabled_result(&self, name: &str, hard: bool) -> ValidationResult {
        ValidationResult::skipped(name, hard, "check disabled by validation configuration")
    }

    async fn materialize(
        &self,
        workspace: &WorkspaceView,
    ) -> Result<MaterializedWorkspace, SystemError> {
        let base = self.repo_path.clone();
        let workspace = workspace.clone();
        tokio::task::spawn_blocking(move || MaterializedWorkspace::create(&base, &workspace))
            .await
            .map_err(|error| {
                SystemError::Internal(format!("workspace materialization task failed: {error}"))
            })?
    }
}

#[async_trait]
impl ValidationPipeline for CommandValidationPipeline {
    async fn validate(
        &self,
        workspace: &WorkspaceView,
        task: &Task,
    ) -> Result<ValidationReport, SystemError> {
        let materialized = self.materialize(workspace).await?;
        // WHY Phase-1 generalization: non-Rust work (notes, reports, data)
        // has no Cargo project. Cargo checks skip instead of failing; content
        // checks still run so the change is validated.
        let is_rust = materialized.root().join("Cargo.toml").is_file();

        let mut results = Vec::new();
        results.push(if self.config.run_ast {
            self.utf8_validation(workspace)
        } else {
            self.disabled_result("UTF-8", true)
        });
        results.push(if self.config.run_typecheck {
            if !is_rust {
                ValidationResult::skipped("TypeCheck", false, "no Cargo.toml: not a Rust workspace")
            } else if self.cargo_available {
                self.run_command(
                    materialized.root(),
                    "TypeCheck",
                    "cargo",
                    &["check", "--quiet"],
                    true,
                )
                .await
            } else {
                self.unavailable_result("TypeCheck", true)
            }
        } else {
            self.disabled_result("TypeCheck", true)
        });
        results.push(if self.config.run_lint {
            if !is_rust {
                ValidationResult::skipped("Lint", false, "no Cargo.toml: not a Rust workspace")
            } else if self.cargo_available {
                self.run_command(
                    materialized.root(),
                    "Lint",
                    "cargo",
                    &["clippy", "--quiet", "--no-deps", "--", "-D", "warnings"],
                    false,
                )
                .await
            } else {
                self.unavailable_result("Lint", false)
            }
        } else {
            self.disabled_result("Lint", false)
        });
        results.push(if self.config.run_source_policy {
            self.source_policy_validation(workspace)
        } else {
            self.disabled_result("SourcePolicy", true)
        });
        results.push(if self.config.run_tests {
            if !is_rust {
                ValidationResult::skipped("Tests", false, "no Cargo.toml: not a Rust workspace")
            } else if self.cargo_available {
                self.run_command(
                    materialized.root(),
                    "Tests",
                    "cargo",
                    &["test", "--quiet"],
                    false,
                )
                .await
            } else {
                self.unavailable_result("Tests", false)
            }
        } else {
            self.disabled_result("Tests", false)
        });
        results.push(if self.config.run_semantic {
            self.semantic_validation(task, workspace)
        } else {
            self.disabled_result("Semantic", true)
        });

        Ok(ValidationReport {
            results,
            validated_hashes: materialized.hashes(workspace)?,
        })
    }
}

struct MaterializedWorkspace {
    _directory: TempDir,
    root: PathBuf,
}

impl MaterializedWorkspace {
    fn create(base: &Path, workspace: &WorkspaceView) -> Result<Self, SystemError> {
        let canonical_base = base.canonicalize().map_err(|error| {
            SystemError::Internal(format!(
                "failed to canonicalize repository root {}: {error}",
                base.display()
            ))
        })?;
        let directory = tempfile::Builder::new()
            .prefix("koteli-validation-")
            .tempdir()
            .map_err(|error| {
                SystemError::Internal(format!("failed to create validation workspace: {error}"))
            })?;
        let root = directory.path().join("workspace");
        fs::create_dir(&root).map_err(|error| {
            SystemError::Internal(format!("failed to create validation root: {error}"))
        })?;
        copy_repository_tree(&canonical_base, &canonical_base, &root)?;
        apply_workspace_changes(&root, workspace)?;
        Ok(Self {
            _directory: directory,
            root,
        })
    }

    fn root(&self) -> &Path {
        &self.root
    }

    fn hashes(
        &self,
        workspace: &WorkspaceView,
    ) -> Result<BTreeMap<PathBuf, Option<String>>, SystemError> {
        let mut hashes = BTreeMap::new();
        for path in workspace.expected_hashes().keys() {
            let materialized_path = self.root.join(path);
            let hash = if materialized_path.exists() {
                let content = fs::read(&materialized_path).map_err(|error| {
                    SystemError::Internal(format!(
                        "failed to hash validated file {}: {error}",
                        materialized_path.display()
                    ))
                })?;
                Some(content_hash(&content))
            } else {
                None
            };
            hashes.insert(path.clone(), hash);
        }
        Ok(hashes)
    }
}

fn copy_repository_tree(
    base: &Path,
    current: &Path,
    destination: &Path,
) -> Result<(), SystemError> {
    for entry in fs::read_dir(current).map_err(|error| {
        SystemError::Internal(format!("failed to read {}: {error}", current.display()))
    })? {
        let entry = entry.map_err(|error| {
            SystemError::Internal(format!("failed to read repository entry: {error}"))
        })?;
        let source = entry.path();
        let relative = source.strip_prefix(base).map_err(|error| {
            SystemError::Internal(format!(
                "failed to derive repository-relative path: {error}"
            ))
        })?;
        if should_skip_materialized_path(relative) {
            continue;
        }
        let metadata = fs::symlink_metadata(&source).map_err(|error| {
            SystemError::Internal(format!("failed to inspect {}: {error}", source.display()))
        })?;
        if metadata.file_type().is_symlink() || is_reparse_point(&metadata) {
            return Err(SystemError::Internal(format!(
                "validation workspace refuses symbolic link or reparse point {}",
                source.display()
            )));
        }

        let target = destination.join(entry.file_name());
        if metadata.is_dir() {
            fs::create_dir(&target).map_err(|error| {
                SystemError::Internal(format!("failed to create {}: {error}", target.display()))
            })?;
            copy_repository_tree(base, &source, &target)?;
        } else if metadata.is_file() {
            if metadata.len() > MAX_MATERIALIZED_FILE_BYTES {
                return Err(SystemError::Internal(format!(
                    "repository file {} exceeds materialization limit of {} bytes",
                    source.display(),
                    MAX_MATERIALIZED_FILE_BYTES
                )));
            }
            fs::copy(&source, &target).map_err(|error| {
                SystemError::Internal(format!(
                    "failed to copy {} to {}: {error}",
                    source.display(),
                    target.display()
                ))
            })?;
        }
    }
    Ok(())
}

fn should_skip_materialized_path(relative: &Path) -> bool {
    relative.starts_with(".git")
        || relative.starts_with("target")
        || is_reserved_repository_path(relative)
}

fn apply_workspace_changes(root: &Path, workspace: &WorkspaceView) -> Result<(), SystemError> {
    for change in workspace.changes() {
        let destination = root.join(&change.path);
        match change.change_type {
            ChangeType::Create => {
                if destination.exists() {
                    return Err(SystemError::Internal(format!(
                        "create change targets existing file {}",
                        change.path
                    )));
                }
                write_materialized_file(&destination, &change.new_content)?;
            }
            ChangeType::Modify => {
                if !destination.is_file() {
                    return Err(SystemError::Internal(format!(
                        "modify change targets missing file {}",
                        change.path
                    )));
                }
                verify_original_hash(&destination, change.old_hash.as_deref(), &change.path)?;
                write_materialized_file(&destination, &change.new_content)?;
            }
            ChangeType::Delete => {
                if !destination.is_file() {
                    return Err(SystemError::Internal(format!(
                        "delete change targets missing file {}",
                        change.path
                    )));
                }
                verify_original_hash(&destination, change.old_hash.as_deref(), &change.path)?;
                fs::remove_file(&destination).map_err(|error| {
                    SystemError::Internal(format!(
                        "failed to delete materialized file {}: {error}",
                        destination.display()
                    ))
                })?;
            }
            ChangeType::Rename => unreachable!("workspace view rejects rename changes"),
        }
    }
    Ok(())
}

fn verify_original_hash(
    path: &Path,
    expected: Option<&str>,
    relative: &str,
) -> Result<(), SystemError> {
    let expected = expected.ok_or_else(|| {
        SystemError::Internal(format!(
            "workspace change for {relative} is missing its original content hash"
        ))
    })?;
    let content = fs::read(path).map_err(|error| {
        SystemError::Internal(format!(
            "failed to read original materialized file {}: {error}",
            path.display()
        ))
    })?;
    let actual = content_hash(&content);
    if actual != expected {
        return Err(SystemError::Internal(format!(
            "workspace base hash mismatch for {relative}: expected {expected}, found {actual}"
        )));
    }
    Ok(())
}

fn write_materialized_file(destination: &Path, content: &[u8]) -> Result<(), SystemError> {
    if content.len() as u64 > MAX_MATERIALIZED_FILE_BYTES {
        return Err(SystemError::Internal(format!(
            "workspace file {} exceeds materialization limit of {} bytes",
            destination.display(),
            MAX_MATERIALIZED_FILE_BYTES
        )));
    }
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent).map_err(|error| {
            SystemError::Internal(format!(
                "failed to create materialized directory {}: {error}",
                parent.display()
            ))
        })?;
    }
    fs::write(destination, content).map_err(|error| {
        SystemError::Internal(format!(
            "failed to write materialized file {}: {error}",
            destination.display()
        ))
    })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::time::Duration;

    use chrono::Utc;
    use koteli_core::repository::content_hash;
    use koteli_core::validation::{ValidationPipeline, ValidationStatus, WorkspaceView};
    use koteli_shared::event::{ChangeType, FileChange};
    use koteli_shared::id::TaskId;
    use koteli_shared::task::{
        ContextKind, ContextRef, Scope, Task, TaskBudget, TaskState, ToolPermissions,
    };

    use super::{BaselineValidationPipeline, CommandValidationPipeline, ValidationConfig};

    fn task() -> Task {
        Task {
            id: TaskId::new(),
            description: "test".into(),
            kind: "implement".into(),
            state: TaskState::Queued,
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
            tool_permissions: ToolPermissions::default(),
            retry_feedback: Vec::new(),
            brief: Default::default(),
            session: None,
            parent: None,
        }
    }

    fn change(content: &[u8]) -> WorkspaceView {
        WorkspaceView::try_new(vec![FileChange {
            path: "src/lib.rs".into(),
            old_hash: Some(content_hash(b"pub fn value() -> u8 { 1 }\n")),
            new_content: content.to_vec(),
            change_type: ChangeType::Modify,
        }])
        .unwrap()
    }

    fn typecheck_only() -> ValidationConfig {
        ValidationConfig {
            run_ast: false,
            run_typecheck: true,
            run_lint: false,
            run_source_policy: false,
            run_tests: false,
            run_semantic: false,
            timeout: Duration::from_secs(30),
        }
    }

    fn rust_project() -> tempfile::TempDir {
        let project = tempfile::tempdir().unwrap();
        fs::create_dir(project.path().join("src")).unwrap();
        fs::write(
            project.path().join("Cargo.toml"),
            "[package]\nname = \"validation-fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        )
        .unwrap();
        fs::write(
            project.path().join("src/lib.rs"),
            b"pub fn value() -> u8 { 1 }\n",
        )
        .unwrap();
        project
    }

    #[test]
    fn semantic_validation_rejects_out_of_scope_change() {
        let pipeline =
            CommandValidationPipeline::new(PathBuf::from("."), ValidationConfig::default());
        let workspace = change(b"pub fn value() {}");
        let mut out_of_scope = task();
        out_of_scope.context_refs[0].id = "src/other.rs".into();

        let result = pipeline.semantic_validation(&out_of_scope, &workspace);

        assert_eq!(result.status, ValidationStatus::Failed);
    }

    #[test]
    fn source_policy_check_has_honest_name_and_rejects_forbidden_pattern() {
        let pipeline =
            CommandValidationPipeline::new(PathBuf::from("."), ValidationConfig::default());
        let workspace = change(b"unsafe { let x = 1; }");

        let result = pipeline.source_policy_validation(&workspace);

        assert_eq!(result.check_name, "SourcePolicy");
        assert_eq!(result.status, ValidationStatus::Failed);
    }

    #[test]
    fn unavailable_required_checks_fail_while_optional_checks_skip() {
        let pipeline =
            CommandValidationPipeline::new(PathBuf::from("."), ValidationConfig::default());

        let required = pipeline.unavailable_result("TypeCheck", true);
        let optional = pipeline.unavailable_result("Tests", false);

        assert_eq!(required.status, ValidationStatus::Failed);
        assert_eq!(optional.status, ValidationStatus::Skipped);
    }

    #[tokio::test]
    async fn baseline_pipeline_skips_unavailable_checks_and_binds_exact_hashes() {
        let workspace = change(b"pub fn value() -> u8 { 2 }\n");

        let report = BaselineValidationPipeline
            .validate(&workspace, &task())
            .await
            .unwrap();

        assert_eq!(report.results.len(), 4);
        assert!(
            report
                .results
                .iter()
                .all(|result| result.status == ValidationStatus::Skipped)
        );
        assert!(report.hashes_match(&workspace));
    }

    #[tokio::test]
    async fn non_rust_workspace_skips_cargo_checks_instead_of_failing() {
        use koteli_core::validation::ValidationStatus;
        let project = tempfile::tempdir().unwrap();
        fs::write(project.path().join("notes.md"), b"# notes\n").unwrap();
        let pipeline = CommandValidationPipeline::new(
            project.path().to_path_buf(),
            ValidationConfig::default(),
        );
        let workspace = WorkspaceView::try_new(vec![FileChange {
            path: "notes.md".into(),
            old_hash: Some(content_hash(b"# notes\n")),
            new_content: b"# updated\n".to_vec(),
            change_type: ChangeType::Modify,
        }])
        .unwrap();
        let mut md_task = task();
        md_task.context_refs[0].id = "notes.md".into();

        let report = pipeline.validate(&workspace, &md_task).await.unwrap();

        assert!(
            report.accepted(),
            "non-Rust notes must validate: {report:?}"
        );
        assert!(
            report
                .results
                .iter()
                .filter(|r| r.check_name == "TypeCheck")
                .all(|r| r.status == ValidationStatus::Skipped),
            "{report:?}"
        );
        assert!(
            report
                .results
                .iter()
                .filter(|r| r.check_name == "Lint")
                .all(|r| r.status == ValidationStatus::Skipped),
            "{report:?}"
        );
        assert!(
            report
                .results
                .iter()
                .filter(|r| r.check_name == "Tests")
                .all(|r| r.status == ValidationStatus::Skipped),
            "{report:?}"
        );
    }

    #[tokio::test]
    async fn non_rust_workspace_rejects_invalid_utf8() {
        let project = tempfile::tempdir().unwrap();
        fs::write(project.path().join("notes.md"), b"# notes\n").unwrap();
        let pipeline = CommandValidationPipeline::new(
            project.path().to_path_buf(),
            ValidationConfig::default(),
        );
        let workspace = WorkspaceView::try_new(vec![FileChange {
            path: "notes.md".into(),
            old_hash: Some(content_hash(b"# notes\n")),
            new_content: vec![0xff, 0xfe, 0x41],
            change_type: ChangeType::Modify,
        }])
        .unwrap();
        let mut md_task = task();
        md_task.context_refs[0].id = "notes.md".into();

        let report = pipeline.validate(&workspace, &md_task).await.unwrap();

        assert!(!report.accepted(), "{report:?}");
        assert!(
            report
                .results
                .iter()
                .any(|r| r.check_name == "UTF-8" && r.is_failed())
        );
    }

    #[tokio::test]
    async fn broken_overlay_fails_typecheck_without_changing_base_tree() {
        let project = rust_project();
        let original = fs::read(project.path().join("src/lib.rs")).unwrap();
        let pipeline =
            CommandValidationPipeline::new(project.path().to_path_buf(), typecheck_only());
        let workspace = change(b"pub fn broken( {\n");

        let report = pipeline.validate(&workspace, &task()).await.unwrap();

        assert!(report.results.iter().any(|result| {
            result.check_name == "TypeCheck" && result.status == ValidationStatus::Failed
        }));
        assert_eq!(
            fs::read(project.path().join("src/lib.rs")).unwrap(),
            original
        );
    }

    #[tokio::test]
    async fn valid_overlay_passes_and_reports_exact_validated_hashes() {
        let project = rust_project();
        let pipeline =
            CommandValidationPipeline::new(project.path().to_path_buf(), typecheck_only());
        let workspace = change(b"pub fn value() -> u8 { 2 }\n");

        let report = pipeline.validate(&workspace, &task()).await.unwrap();

        assert!(report.results.iter().all(|result| {
            result.check_name != "TypeCheck" || result.status == ValidationStatus::Passed
        }));
        assert!(report.hashes_match(&workspace));
        let typecheck = report
            .results
            .iter()
            .find(|result| result.check_name == "TypeCheck")
            .unwrap();
        assert!(typecheck.run.is_some(), "{typecheck:?}");
        assert!(!typecheck.timed_out());
        // Checks computed in memory take no measurable time.
        assert!(
            report
                .results
                .iter()
                .filter(|result| result.check_name != "TypeCheck")
                .all(|result| result.run.is_none())
        );
    }

    #[tokio::test]
    async fn a_check_stopped_at_its_limit_is_marked_timed_out() {
        let project = rust_project();
        let config = ValidationConfig {
            timeout: Duration::from_millis(1),
            ..typecheck_only()
        };
        let pipeline = CommandValidationPipeline::new(project.path().to_path_buf(), config);
        let workspace = change(b"pub fn value() -> u8 { 2 }\n");

        let report = pipeline.validate(&workspace, &task()).await.unwrap();

        let typecheck = report
            .results
            .iter()
            .find(|result| result.check_name == "TypeCheck")
            .unwrap();
        assert_eq!(typecheck.status, ValidationStatus::Failed);
        assert!(typecheck.timed_out(), "{typecheck:?}");
    }

    #[tokio::test]
    async fn stale_overlay_hash_is_rejected_before_validation_commands() {
        let project = rust_project();
        let pipeline =
            CommandValidationPipeline::new(project.path().to_path_buf(), typecheck_only());
        let workspace = change(b"pub fn value() -> u8 { 2 }\n");
        fs::write(
            project.path().join("src/lib.rs"),
            b"pub fn value() -> u8 { 3 }\n",
        )
        .unwrap();

        let error = pipeline.validate(&workspace, &task()).await.unwrap_err();

        assert!(error.to_string().contains("base hash mismatch"));
        assert_eq!(
            fs::read(project.path().join("src/lib.rs")).unwrap(),
            b"pub fn value() -> u8 { 3 }\n"
        );
    }
}
