//! Agent-owned construction of validated code-worker behavior.

use std::sync::Arc;

use super::CodeWorkerAgent;
use super::clock::{SystemWorkerClock, WorkerClock};
use super::context::{CodeWorkerBuildError, CodeWorkerInput, WorkerContext};

/// Constructs code workers only after their immutable context is complete.
#[derive(Clone)]
pub struct CodeBehaviorFactory {
    clock: Arc<dyn WorkerClock>,
}

impl Default for CodeBehaviorFactory {
    fn default() -> Self {
        Self {
            clock: Arc::new(SystemWorkerClock),
        }
    }
}

impl CodeBehaviorFactory {
    pub fn new(clock: Arc<dyn WorkerClock>) -> Self {
        Self { clock }
    }

    pub async fn create(
        &self,
        input: CodeWorkerInput,
    ) -> Result<CodeWorkerAgent, CodeWorkerBuildError> {
        let context = WorkerContext::build(input, self.clock.clone()).await?;
        Ok(CodeWorkerAgent::from_context(context))
    }
}
