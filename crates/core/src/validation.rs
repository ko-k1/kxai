use async_trait::async_trait;
use kxai_shared::error::SystemError;
use kxai_shared::event::FileChange;
use kxai_shared::task::Task;

#[derive(Debug, Clone)]
pub struct ValidationResult {
    pub check_name: String,
    pub passed: bool,
    /// "hard" validations are blocking (must pass), "soft" validations are advisory (warnings)
    pub is_hard: bool,
    pub message: Option<String>,
}

#[async_trait]
pub trait ValidationPipeline: Send + Sync {
    async fn validate(
        &self,
        changes: &[FileChange],
        task: &Task,
    ) -> Result<Vec<ValidationResult>, SystemError>;
}
