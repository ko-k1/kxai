use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use kxai_core::validation::{ValidationPipeline, ValidationResult};
use kxai_shared::error::SystemError;
use kxai_shared::event::FileChange;
use kxai_shared::task::Task;
use tokio::process::Command;

pub struct MockValidationPipeline;

#[async_trait]
impl ValidationPipeline for MockValidationPipeline {
    async fn validate(
        &self,
        _changes: &[FileChange],
        _task: &Task,
    ) -> Result<Vec<ValidationResult>, SystemError> {
        Ok(vec![
            ValidationResult {
                check_name: "UTF-8".into(),
                passed: true,
                is_hard: true,
                message: None,
            },
            ValidationResult {
                check_name: "TypeCheck".into(),
                passed: true,
                is_hard: true,
                message: None,
            },
            ValidationResult {
                check_name: "Lint".into(),
                passed: true,
                is_hard: false,
                message: None,
            },
            ValidationResult {
                check_name: "Security".into(),
                passed: true,
                is_hard: true,
                message: None,
            },
            ValidationResult {
                check_name: "Tests".into(),
                passed: true,
                is_hard: false,
                message: None,
            },
            ValidationResult {
                check_name: "Semantic".into(),
                passed: true,
                is_hard: true,
                message: Some("mock semantic validation".into()),
            },
        ])
    }
}

#[derive(Clone)]
pub struct ValidationConfig {
    pub run_ast: bool,
    pub run_typecheck: bool,
    pub run_lint: bool,
    pub run_security: bool,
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
            run_security: true,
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
            .map(|s| s.success())
            .unwrap_or(false)
    }

    async fn run_command(
        &self,
        name: &str,
        program: &str,
        args: &[&str],
        hard: bool,
    ) -> ValidationResult {
        let mut cmd = Command::new(program);
        cmd.args(args)
            .current_dir(&self.repo_path)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let output = match tokio::time::timeout(self.config.timeout, cmd.output()).await {
            Ok(Ok(output)) => output,
            Ok(Err(err)) => {
                return ValidationResult {
                    check_name: name.into(),
                    passed: false,
                    is_hard: hard,
                    message: Some(format!("failed to start command: {err}")),
                };
            }
            Err(_) => {
                return ValidationResult {
                    check_name: name.into(),
                    passed: false,
                    is_hard: hard,
                    message: Some(format!("timed out after {:?}", self.config.timeout)),
                };
            }
        };

        if output.status.success() {
            ValidationResult {
                check_name: name.into(),
                passed: true,
                is_hard: hard,
                message: None,
            }
        } else {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let stdout = String::from_utf8_lossy(&output.stdout);
            let message = if !stderr.trim().is_empty() {
                stderr.lines().take(8).collect::<Vec<_>>().join("\n")
            } else {
                stdout.lines().take(8).collect::<Vec<_>>().join("\n")
            };
            ValidationResult {
                check_name: name.into(),
                passed: false,
                is_hard: hard,
                message: Some(message),
            }
        }
    }

    /// Validates UTF-8 encoding of Rust files. Does not perform syntax or AST checks;
    /// use `cargo check` for full compilation validation.
    fn utf8_validation(&self, changes: &[FileChange]) -> ValidationResult {
        for change in changes {
            if change.path.ends_with(".rs") && std::str::from_utf8(&change.new_content).is_err() {
                return ValidationResult {
                    check_name: "UTF-8".into(),
                    passed: false,
                    is_hard: true,
                    message: Some(format!("{} is not valid UTF-8 Rust source", change.path)),
                };
            }
        }
        ValidationResult {
            check_name: "UTF-8".into(),
            passed: true,
            is_hard: true,
            message: Some("UTF-8 validation passed".into()),
        }
    }

    fn security_validation(&self, changes: &[FileChange]) -> ValidationResult {
        let forbidden = [
            "unsafe {",
            "std::process::Command",
            "OPENAI_API_KEY",
            "ANTHROPIC_API_KEY",
        ];
        for change in changes {
            let content = String::from_utf8_lossy(&change.new_content);
            for pattern in forbidden {
                if content.contains(pattern) {
                    return ValidationResult {
                        check_name: "Security".into(),
                        passed: false,
                        is_hard: true,
                        message: Some(format!(
                            "{} contains forbidden pattern '{}'",
                            change.path, pattern
                        )),
                    };
                }
            }
        }
        ValidationResult {
            check_name: "Security".into(),
            passed: true,
            is_hard: true,
            message: None,
        }
    }

    fn semantic_validation(&self, task: &Task, changes: &[FileChange]) -> ValidationResult {
        let writable = task.writable_paths();
        for change in changes {
            let path = PathBuf::from(&change.path);
            let is_writable = writable.iter().any(|allowed| {
                // Compare path components to handle differences in form (./, ../, separators)
                let change_components: Vec<_> = path.components().collect();
                let allowed_components: Vec<_> = allowed.components().collect();
                change_components == allowed_components
            });
            if !is_writable {
                return ValidationResult {
                    check_name: "Semantic".into(),
                    passed: false,
                    is_hard: true,
                    message: Some(format!("out-of-scope write attempted: {}", change.path)),
                };
            }
            if matches!(change.change_type, kxai_shared::event::ChangeType::Rename) {
                return ValidationResult {
                    check_name: "Semantic".into(),
                    passed: false,
                    is_hard: true,
                    message: Some("rename changes are not supported in Phase 2".into()),
                };
            }
        }
        ValidationResult {
            check_name: "Semantic".into(),
            passed: true,
            is_hard: true,
            message: Some("task-scope semantic checks passed".into()),
        }
    }

    fn skip_result(&self, name: &str, hard: bool) -> ValidationResult {
        ValidationResult {
            check_name: name.into(),
            passed: true,
            is_hard: hard,
            message: Some("cargo not available on PATH, skipping".into()),
        }
    }

    fn supports_rust_workspace(&self) -> bool {
        self.repo_path.join("Cargo.toml").exists()
    }
}

#[async_trait]
impl ValidationPipeline for CommandValidationPipeline {
    async fn validate(
        &self,
        changes: &[FileChange],
        task: &Task,
    ) -> Result<Vec<ValidationResult>, SystemError> {
        if !self.supports_rust_workspace() {
            return Ok(vec![ValidationResult {
                check_name: "UTF-8".into(),
                passed: false,
                is_hard: true,
                message: Some("only Rust workspaces with Cargo.toml are supported".into()),
            }]);
        }

        let mut results = Vec::new();

        if self.config.run_ast {
            results.push(self.utf8_validation(changes));
        }
        if self.config.run_typecheck {
            if self.cargo_available {
                results.push(
                    self.run_command("TypeCheck", "cargo", &["check", "--quiet"], true)
                        .await,
                );
            } else {
                results.push(self.skip_result("TypeCheck", true));
            }
        }
        if self.config.run_lint {
            if self.cargo_available {
                results.push(
                    self.run_command(
                        "Lint",
                        "cargo",
                        &["clippy", "--quiet", "--no-deps", "--", "-D", "warnings"],
                        false,
                    )
                    .await,
                );
            } else {
                results.push(self.skip_result("Lint", false));
            }
        }
        if self.config.run_security {
            results.push(self.security_validation(changes));
        }
        if self.config.run_tests {
            if self.cargo_available {
                results.push(
                    self.run_command("Tests", "cargo", &["test", "--quiet"], false)
                        .await,
                );
            } else {
                results.push(self.skip_result("Tests", false));
            }
        }
        if self.config.run_semantic {
            results.push(self.semantic_validation(task, changes));
        }

        Ok(results)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use chrono::Utc;
    use kxai_shared::event::{ChangeType, FileChange};
    use kxai_shared::id::TaskId;
    use kxai_shared::task::{
        ContextKind, ContextRef, Scope, Task, TaskBudget, TaskKind, TaskState, ToolPermissions,
    };

    use super::CommandValidationPipeline;

    fn task() -> Task {
        Task {
            id: TaskId::new(),
            description: "test".into(),
            kind: TaskKind::Implement,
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
        }
    }

    #[test]
    fn semantic_validation_rejects_out_of_scope_change() {
        let pipeline =
            CommandValidationPipeline::new(PathBuf::from("."), super::ValidationConfig::default());
        let result = pipeline.semantic_validation(
            &task(),
            &[FileChange {
                path: "src/other.rs".into(),
                old_hash: None,
                new_content: b"fn main() {}".to_vec(),
                change_type: ChangeType::Modify,
            }],
        );
        assert!(!result.passed);
    }

    #[test]
    fn security_validation_rejects_forbidden_pattern() {
        let pipeline =
            CommandValidationPipeline::new(PathBuf::from("."), super::ValidationConfig::default());
        let result = pipeline.security_validation(&[FileChange {
            path: "src/lib.rs".into(),
            old_hash: None,
            new_content: b"unsafe { let x = 1; }".to_vec(),
            change_type: ChangeType::Modify,
        }]);
        assert!(!result.passed);
    }
}
