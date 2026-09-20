use std::sync::Arc;

use async_trait::async_trait;
use koteli_core::repository::{Repository, enforce_task_scope};
use koteli_core::validation::{ValidationPipeline, WorkspaceView};
pub use koteli_core::workflow::{WorkflowDriver, WorkflowResult};
use koteli_shared::error::SystemError;
use koteli_shared::event::{ChangeProposal, FileChange};
use koteli_shared::id::{AgentId, ProposalId, SnapshotId};
use koteli_shared::task::Task;

use crate::repository::CapabilityEnforcer;

/// Transactional validation-and-commit workflow adapter.
pub struct TransactionalWorkflowDriver {
    repo: Arc<dyn Repository>,
    validation: Arc<dyn ValidationPipeline>,
    capabilities: Vec<koteli_shared::capability::Capability>,
}

impl TransactionalWorkflowDriver {
    pub fn new(repo: Arc<dyn Repository>, validation: Arc<dyn ValidationPipeline>) -> Self {
        Self {
            repo,
            validation,
            capabilities: vec![],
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
        }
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

#[async_trait]
impl WorkflowDriver for TransactionalWorkflowDriver {
    async fn complete_task(
        &self,
        task: &Task,
        agent_id: AgentId,
        based_on_snapshot: SnapshotId,
        changes: Vec<FileChange>,
        reasoning: String,
    ) -> Result<WorkflowResult, SystemError> {
        let workspace = WorkspaceView::try_new(changes).map_err(SystemError::Repository)?;
        enforce_task_scope(task, workspace.changes(), agent_id).map_err(SystemError::Repository)?;
        let report = self.validation.validate(&workspace, task).await?;
        if !report.hashes_match(&workspace) {
            return Err(SystemError::Internal(
                "validated workspace hashes do not match the proposed commit bytes".into(),
            ));
        }
        if !report.accepted() {
            let is_fatal = report
                .results
                .iter()
                .any(|result| result.is_failed() && result.is_hard);
            return Ok(WorkflowResult::ValidationFailed {
                results: report.results,
                is_fatal,
            });
        }

        let changes = workspace.changes().to_vec();
        let proposal_id = ProposalId::new();
        let proposal = ChangeProposal {
            id: proposal_id,
            task_id: task.id,
            agent_id,
            based_on_snapshot,
            changes: changes.clone(),
            reasoning,
        };
        let repo = self.repo_for_agent(agent_id);
        repo.propose_change(proposal)
            .await
            .map_err(SystemError::Repository)?;

        let commit_id = repo
            .commit(proposal_id)
            .await
            .map_err(SystemError::Repository)?;

        Ok(WorkflowResult::Committed(commit_id))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::time::Duration;

    use async_trait::async_trait;
    use chrono::Utc;
    use koteli_core::repository::{Repository, content_hash};
    use koteli_core::validation::ValidationPipeline;
    use koteli_core::validation::{ValidationReport, ValidationResult, WorkspaceView};
    use koteli_shared::error::SystemError;
    use koteli_shared::event::{ChangeType, FileChange};
    use koteli_shared::id::{AgentId, SnapshotId, TaskId};
    use koteli_shared::task::{
        ContextKind, ContextRef, Scope, Task, TaskBudget, TaskState, ToolPermissions,
    };

    use crate::repository::{FilesystemRepository, InMemoryRepository};
    use crate::validation::{
        BaselineValidationPipeline, CommandValidationPipeline, ValidationConfig,
    };

    use super::{TransactionalWorkflowDriver, WorkflowDriver, WorkflowResult};

    struct HashMismatchValidation;

    #[async_trait]
    impl ValidationPipeline for HashMismatchValidation {
        async fn validate(
            &self,
            _workspace: &WorkspaceView,
            _task: &Task,
        ) -> Result<ValidationReport, SystemError> {
            Ok(ValidationReport {
                results: vec![ValidationResult::passed("test", true)],
                validated_hashes: BTreeMap::new(),
            })
        }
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
            tool_permissions: ToolPermissions::default(),
            retry_feedback: Vec::new(),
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
                }],
                "reason".into(),
            )
            .await
            .unwrap();
        assert!(matches!(result, WorkflowResult::Committed(_)));
        assert_eq!(
            repo.read_file(Path::new("src/lib.rs")).await.unwrap(),
            b"content"
        );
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
                }],
                "reason".into(),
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
                }],
                "validated overlay".into(),
            )
            .await
            .unwrap();

        assert!(matches!(result, WorkflowResult::Committed(_)));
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
                }],
                "broken overlay".into(),
            )
            .await
            .unwrap();

        assert!(matches!(result, WorkflowResult::ValidationFailed { .. }));
        assert_eq!(
            repo.read_file(Path::new("src/lib.rs")).await.unwrap(),
            b"pub fn value() -> u8 { 1 }\n"
        );
    }
}
