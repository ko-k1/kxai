use std::sync::Arc;

use async_trait::async_trait;
use kxai_core::agent::{AgentBehavior, BehaviorCreationError, BehaviorFactory};
use kxai_infrastructure::capability::CapabilityEnforcer;
use kxai_infrastructure::llm::Brain;
use kxai_infrastructure::repository::Repository;
use kxai_shared::capability::{Action, Capability, ResourcePattern};
use kxai_shared::id::AgentId;
use kxai_shared::task::{ContextKind, Scope, Task};

use crate::MockWorkerAgent;

pub struct AppBehaviorFactory {
    brain: Arc<dyn Brain>,
    repo: Arc<dyn Repository>,
    model_name: String,
}

impl AppBehaviorFactory {
    pub fn new(brain: Arc<dyn Brain>, repo: Arc<dyn Repository>, model_name: String) -> Self {
        Self { brain, repo, model_name }
    }
}

#[async_trait]
impl BehaviorFactory for AppBehaviorFactory {
    async fn create_behavior(
        &self,
        task: &Task,
        agent_id: AgentId,
    ) -> Result<Box<dyn AgentBehavior>, BehaviorCreationError> {
        let capabilities: Vec<Capability> = task.context_refs
            .iter()
            .filter(|ctx| matches!(ctx.kind, ContextKind::File))
            .map(|ctx| Capability {
                resource: ResourcePattern(ctx.id.clone()),
                actions: match ctx.scope {
                    Scope::ReadWrite => vec![Action::Read, Action::Write],
                    Scope::ReadOnly => vec![Action::Read],
                },
            })
            .collect();

        let agent_repo: Arc<dyn Repository> = if capabilities.is_empty() {
            self.repo.clone()
        } else {
            Arc::new(CapabilityEnforcer::new(
                self.repo.clone(),
                agent_id,
                capabilities,
            ))
        };

        let agent = MockWorkerAgent::new(
            task.clone(),
            agent_id,
            self.brain.clone(),
            agent_repo,
            self.model_name.clone(),
        )
        .map_err(|e| -> BehaviorCreationError { e.into() })?;
        Ok(Box::new(agent))
    }
}
