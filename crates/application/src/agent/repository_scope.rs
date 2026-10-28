//! Per-worker repository overlay, capabilities, and tool catalog composition.

use std::sync::Arc;

use koteli_core::repository::{Repository, WorkspaceRepository};
use koteli_core::tool::Tool;
use koteli_infrastructure::repository::CapabilityEnforcer;
use koteli_shared::capability::{Action, Capability, ResourcePattern};
use koteli_shared::id::AgentId;
use koteli_shared::task::{ContextKind, Scope, Task};

pub(crate) struct PreparedCodeRepository {
    pub(crate) repository: Arc<dyn Repository>,
    pub(crate) tools: Vec<Arc<dyn Tool>>,
    /// The worker's private overlay beneath its capability checks, so
    /// read-only views such as the code graph see the worker's own edits.
    pub(crate) workspace: Arc<WorkspaceRepository>,
}

pub(crate) fn prepare_code_repository(
    base: Arc<dyn Repository>,
    task: &Task,
    agent_id: AgentId,
) -> PreparedCodeRepository {
    let permissions = task.tool_permissions;
    let mut capabilities: Vec<Capability> = task
        .context_refs
        .iter()
        .filter(|context| matches!(context.kind, ContextKind::File))
        .filter_map(|context| {
            let mut actions = Vec::new();
            if permissions.read {
                actions.push(Action::Read);
            }
            if permissions.write && context.scope == Scope::ReadWrite {
                actions.push(Action::Write);
            }
            (!actions.is_empty()).then(|| Capability {
                resource: resource_pattern(&context.id),
                actions,
            })
        })
        .collect();

    if permissions.read {
        capabilities.push(Capability {
            resource: ResourcePattern("**".into()),
            actions: vec![Action::Read],
        });
    }

    let workspace = Arc::new(WorkspaceRepository::new(base));
    let repository: Arc<dyn Repository> = Arc::new(CapabilityEnforcer::new(
        workspace.clone() as Arc<dyn Repository>,
        agent_id,
        capabilities,
    ));
    let writable_paths = if permissions.write {
        task.writable_paths()
    } else {
        Vec::new()
    };
    let tools =
        koteli_agents::code_repository_tools(repository.clone(), permissions.read, writable_paths);
    PreparedCodeRepository {
        repository,
        tools,
        workspace,
    }
}

fn resource_pattern(id: &str) -> ResourcePattern {
    if id == "." {
        ResourcePattern("**".into())
    } else if id.ends_with(['/', '\\']) {
        ResourcePattern(format!("{id}*"))
    } else {
        ResourcePattern(id.to_string())
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use koteli_core::repository::Repository;
    use koteli_infrastructure::repository::InMemoryRepository;
    use koteli_shared::id::TaskId;
    use koteli_shared::task::{ContextRef, TaskBudget, TaskState, ToolPermissions};
    use std::path::Path;

    use super::*;

    fn task(permissions: ToolPermissions) -> Task {
        Task {
            id: TaskId::new(),
            description: "write without read".into(),
            kind: "implement".into(),
            state: TaskState::Running,
            priority: 0,
            dependencies: Vec::new(),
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
            tool_permissions: permissions,
            retry_feedback: Vec::new(),
            brief: Default::default(),
            session: None,
            parent: None,
        }
    }

    #[tokio::test]
    async fn capability_and_tool_catalog_preserve_task_permissions() {
        let base = Arc::new(InMemoryRepository::new());
        base.write_file(Path::new("src/lib.rs"), b"old")
            .await
            .unwrap();
        let prepared = prepare_code_repository(
            base,
            &task(ToolPermissions {
                read: false,
                write: true,
                bash: false,
                web: true,
            }),
            AgentId::new(),
        );

        assert!(
            prepared
                .repository
                .read_file(Path::new("src/lib.rs"))
                .await
                .is_err()
        );
        prepared
            .repository
            .write_file(Path::new("src/lib.rs"), b"new")
            .await
            .unwrap();
        let tool_names: Vec<_> = prepared.tools.iter().map(|tool| tool.def().name).collect();
        assert_eq!(tool_names, vec!["edit_file", "write_file"]);
    }
}
