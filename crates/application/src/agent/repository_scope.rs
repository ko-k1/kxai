//! Per-worker repository overlay, capabilities, and tool catalog composition.

use std::sync::Arc;

use koteli_core::audit::DecisionRecorder;
use koteli_core::authority::{Authority, Grant, Role};
use koteli_core::handoff::{HandoffLedger, HandoffRepository};
use koteli_core::repository::{Repository, WorkspaceRepository};
use koteli_core::tool::Tool;
use koteli_infrastructure::repository::CapabilityEnforcer;
use koteli_shared::task::Task;

pub(crate) struct PreparedCodeRepository {
    pub(crate) repository: Arc<dyn Repository>,
    pub(crate) tools: Vec<Arc<dyn Tool>>,
    /// The worker's private overlay beneath its capability checks, so
    /// read-only views such as the code graph see the worker's own edits.
    pub(crate) workspace: Arc<WorkspaceRepository>,
    /// The files the worker handed to children, when it may spawn them.
    pub(crate) handoff: Option<Arc<HandoffLedger>>,
}

/// The worker's repository, checked against the file grants of the
/// `authority` the system compiled for it and, when it may spawn, against
/// the files it handed off. With `recorder`, both record their refusals
/// for the audit trail, naming `task` and the authority's agent.
pub(crate) fn prepare_code_repository(
    base: Arc<dyn Repository>,
    task: &Task,
    authority: &Authority,
    recorder: Option<DecisionRecorder>,
    signed: Option<(
        koteli_core::authority::SignedGrant,
        koteli_infrastructure::node_identity::NodeIdentity,
    )>,
) -> PreparedCodeRepository {
    let permissions = task.tool_permissions;
    let workspace = Arc::new(WorkspaceRepository::new(base));
    let recorder = recorder.map(|recorder| recorder.for_task(task.id).for_agent(authority.agent));
    let mut enforcer = CapabilityEnforcer::new(
        workspace.clone() as Arc<dyn Repository>,
        authority.agent,
        authority.file_capabilities(),
    );
    if let Some(recorder) = &recorder {
        enforcer = enforcer.with_recorder(recorder.clone());
    }
    if let Some((grant, node)) = signed {
        enforcer = enforcer.with_signed_grant(grant, node, task.id);
    }
    let mut repository: Arc<dyn Repository> = Arc::new(enforcer);
    let handoff = authority
        .grants
        .contains(&Grant::Spawn(Role::Implementer))
        .then(|| Arc::new(HandoffLedger::default()));
    if let Some(ledger) = &handoff {
        let mut handing_off = HandoffRepository::new(repository, authority.agent, ledger.clone());
        if let Some(recorder) = &recorder {
            handing_off = handing_off.with_recorder(recorder.clone());
        }
        repository = Arc::new(handing_off);
    }
    let writable_paths = if permissions.write {
        task.writable_paths()
    } else {
        Vec::new()
    };
    let tools = koteli_agents::code_repository_tools_recorded(
        repository.clone(),
        permissions.read,
        writable_paths,
        recorder,
    );
    PreparedCodeRepository {
        repository,
        tools,
        workspace,
        handoff,
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use koteli_core::execution_plan;
    use koteli_core::repository::Repository;
    use koteli_core::task_policy::Coupling;
    use koteli_infrastructure::repository::InMemoryRepository;
    use koteli_shared::id::AgentId;
    use koteli_shared::id::TaskId;
    use koteli_shared::task::{
        ContextKind, ContextRef, Scope, TaskBudget, TaskState, ToolPermissions,
    };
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
            model: None,
            model_profile: None,
            tool_permissions: permissions,
            retry_feedback: Vec::new(),
            brief: Default::default(),
            session: None,
            parent: None,
            resumes: None,
        }
    }

    #[tokio::test]
    async fn capability_and_tool_catalog_preserve_task_permissions() {
        let base = Arc::new(InMemoryRepository::new());
        base.write_file(Path::new("src/lib.rs"), b"old")
            .await
            .unwrap();
        let task = task(ToolPermissions {
            read: false,
            write: true,
            bash: false,
            web: true,
        });
        let plan = execution_plan::compile(&task, &Coupling::unknown());
        let prepared = prepare_code_repository(
            base,
            &task,
            &Authority::compile(&task, &plan, AgentId::new()),
            None,
            None,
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
        assert!(prepared.handoff.is_none());
    }

    #[tokio::test]
    async fn a_worker_that_may_spawn_cannot_write_what_it_handed_off() {
        let mut task = task(ToolPermissions::default());
        task.context_refs[0].id = "src/".into();
        let plan = execution_plan::compile(&task, &Coupling::unknown());
        let prepared = prepare_code_repository(
            Arc::new(InMemoryRepository::new()),
            &task,
            &Authority::compile(&task, &plan, AgentId::new()),
            None,
            None,
        );
        let ledger = prepared.handoff.expect("a directory worker may spawn");

        ledger.hand_off(&["src/a.rs".into()]).unwrap();

        assert!(
            prepared
                .repository
                .write_file(Path::new("src/a.rs"), b"a")
                .await
                .is_err()
        );
        prepared
            .repository
            .write_file(Path::new("src/b.rs"), b"b")
            .await
            .unwrap();
    }
}
