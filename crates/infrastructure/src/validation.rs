use async_trait::async_trait;
use kxai_core::validation::{ValidationPipeline, ValidationResult};
use kxai_shared::error::SystemError;
use kxai_shared::event::FileChange;
use kxai_shared::task::Task;

pub struct MockValidationPipeline;

#[async_trait]
impl ValidationPipeline for MockValidationPipeline {
    async fn validate(&self, _changes: &[FileChange], _task: &Task) -> Result<Vec<ValidationResult>, SystemError> {
        Ok(vec![
            ValidationResult {
                check_name: "AST".into(),
                passed: true,
                message: None,
            },
            ValidationResult {
                check_name: "TypeCheck".into(),
                passed: true,
                message: None,
            },
            ValidationResult {
                check_name: "Lint".into(),
                passed: true,
                message: None,
            },
            ValidationResult {
                check_name: "Security".into(),
                passed: true,
                message: None,
            },
            ValidationResult {
                check_name: "Tests".into(),
                passed: true,
                message: None,
            },
            ValidationResult {
                check_name: "Semantic".into(),
                passed: true,
                message: None,
            },
        ])
    }
}
