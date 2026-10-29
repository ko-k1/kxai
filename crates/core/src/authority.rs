//! The authority an agent holds, compiled by the system from its plan.
//!
//! The authority protocol of adaptive orchestration (ADR-0013, slice AO4):
//! permission is agent identity × role × task scope × typed capability, not
//! position in the hierarchy. The system compiles each agent's grants and
//! enforces them where the agent acts — the repository checks its file
//! grants, and the runtime admits a child only inside its parent's. No agent
//! widens its own grants.

use std::fmt;

use chrono::{DateTime, Utc};
use koteli_shared::capability::{Action, Capability, ResourcePattern};
use koteli_shared::id::{AgentId, TaskId};
use koteli_shared::task::{ContextKind, Scope, Task};

use crate::execution_plan::ExecutionPlan;
use crate::task_policy::ExecutionShape;

/// What an agent is in its plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Delegates its plan's steps and integrates their results.
    Manager,
    /// Changes its own targets.
    Implementer,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Manager => "manager",
            Self::Implementer => "implementer",
        }
    }
}

/// One typed capability.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Grant {
    /// Read the files the pattern matches.
    Read(ResourcePattern),
    /// Write the files the pattern matches.
    Write(ResourcePattern),
    /// Run shell commands.
    Execute,
    /// Reach the network (`web_search`, `web_fetch`).
    Network,
    /// Start child agents in this role.
    Spawn(Role),
    /// Accept what the system could not decide on its own.
    ///
    /// INVARIANT: [`Authority::compile`] never issues it — only a human
    /// approver holds it, so no agent approves its own or a sibling's work.
    Approve(Approval),
}

/// What an `approve:` grant lets its holder accept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Approval {
    /// Merging a high-risk change the system verified below `VERIFIED`.
    UnverifiedMerge,
}

impl Approval {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::UnverifiedMerge => "unverified-merge",
        }
    }
}

impl fmt::Display for Grant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read(pattern) => write!(f, "read:{}", pattern.0),
            Self::Write(pattern) => write!(f, "write:{}", pattern.0),
            Self::Execute => f.write_str("execute"),
            Self::Network => f.write_str("network"),
            Self::Spawn(role) => write!(f, "spawn:{}", role.as_str()),
            Self::Approve(approval) => write!(f, "approve:{}", approval.as_str()),
        }
    }
}

/// The grants one agent holds for one task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Authority {
    pub agent: AgentId,
    pub task: TaskId,
    pub role: Role,
    pub grants: Vec<Grant>,
    /// When the grants lapse: the task's deadline, if it has one.
    pub expires_at: Option<DateTime<Utc>>,
}

/// Why a child task falls outside its parent's authority.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AuthorityError {
    #[error("agent {0} holds no spawn grant")]
    NoSpawnGrant(AgentId),
    #[error("the authority of agent {agent} expired at {at}")]
    Expired { agent: AgentId, at: DateTime<Utc> },
    #[error("the child needs {grant}, which its parent does not hold")]
    Widens { grant: String },
    #[error("the child would be {depth} tasks deep; at most {max} are allowed")]
    TooDeep { depth: usize, max: usize },
    #[error("agent {agent} reached its sub-agent limit (max_children_per_task = {max})")]
    TooManyChildren { agent: AgentId, max: usize },
}

/// How far the runtime lets agents spawn (Roadmap 4.1), from
/// `[orchestration]` in `koteli.toml`.
///
/// WHY bounds the runtime checks: a spawned child may spawn in turn, so
/// without them a chain of agents could grow until it exhausts the budget
/// that started it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpawnLimits {
    /// The most tasks one chain of parents and children may hold, counting
    /// the task a chat delegated.
    pub max_depth: usize,
    /// The most sub-agents one implementer's attempt may start. A
    /// manager's children are its plan's steps, which the system compiled,
    /// so they are not counted.
    pub max_children: usize,
}

impl SpawnLimits {
    /// The smallest depth that still runs a coordinator's steps.
    pub const MIN_DEPTH: usize = 2;
    pub const MAX_DEPTH: usize = 5;
    pub const MAX_CHILDREN: usize = 16;
}

impl Default for SpawnLimits {
    fn default() -> Self {
        Self {
            max_depth: 3,
            max_children: 4,
        }
    }
}

impl Authority {
    /// The authority of `agent` running `task` under `plan`.
    ///
    /// The task's scope gives the file and tool grants; the plan gives the
    /// role. A manager may spawn implementers for its steps, and so may an
    /// implementer whose step writes a directory.
    ///
    /// WHY a directory: the system cannot split it into files without
    /// knowing which ones the change needs, so the implementer that finds
    /// out may hand some of them to children (Roadmap 4.1). A step of named
    /// files was already split as far as their coupling allows.
    pub fn compile(task: &Task, plan: &ExecutionPlan, agent: AgentId) -> Self {
        let (role, spawn) = match plan.runs_as() {
            ExecutionShape::Coordinator => (Role::Manager, Some(Grant::Spawn(Role::Implementer))),
            ExecutionShape::Worker => {
                let directory = task.tool_permissions.write
                    && plan
                        .steps
                        .iter()
                        .flat_map(|step| &step.writes)
                        .any(|target| is_directory(target));
                (
                    Role::Implementer,
                    directory.then_some(Grant::Spawn(Role::Implementer)),
                )
            }
        };
        let mut grants = scope_grants(task);
        grants.extend(spawn);
        Self {
            agent,
            task: task.id,
            role,
            grants,
            expires_at: task.deadline,
        }
    }

    /// Whether this authority may start `child`, at `now`.
    ///
    /// The child gets no grant its parent lacks: each of its file and tool
    /// grants must be held by the parent.
    pub fn admits_child(&self, child: &Task, now: DateTime<Utc>) -> Result<(), AuthorityError> {
        if !self.grants.contains(&Grant::Spawn(Role::Implementer)) {
            return Err(AuthorityError::NoSpawnGrant(self.agent));
        }
        if let Some(at) = self.expires_at.filter(|at| *at <= now) {
            return Err(AuthorityError::Expired {
                agent: self.agent,
                at,
            });
        }
        match scope_grants(child)
            .into_iter()
            .find(|grant| !self.covers(grant))
        {
            Some(grant) => Err(AuthorityError::Widens {
                grant: grant.to_string(),
            }),
            None => Ok(()),
        }
    }

    /// The repository capabilities that enforce the file grants.
    pub fn file_capabilities(&self) -> Vec<Capability> {
        self.grants
            .iter()
            .filter_map(|grant| match grant {
                Grant::Read(resource) => Some((resource, Action::Read)),
                Grant::Write(resource) => Some((resource, Action::Write)),
                _ => None,
            })
            .map(|(resource, action)| Capability {
                resource: resource.clone(),
                actions: vec![action],
            })
            .collect()
    }

    fn covers(&self, wanted: &Grant) -> bool {
        self.grants.iter().any(|held| match (held, wanted) {
            (Grant::Read(held), Grant::Read(wanted))
            | (Grant::Write(held), Grant::Write(wanted)) => pattern_covers(held, wanted),
            (held, wanted) => held == wanted,
        })
    }
}

/// WHY no general pattern containment: a literal is covered by any pattern
/// that matches it, but deciding whether one wildcard pattern contains
/// another is not needed by today's plans, so only an equal one or `**`
/// covers it.
fn pattern_covers(held: &ResourcePattern, wanted: &ResourcePattern) -> bool {
    if held == wanted || held.0 == "**" {
        return true;
    }
    !wanted.0.contains('*') && held.matches(&wanted.0)
}

/// The file and tool grants `task`'s scope gives.
fn scope_grants(task: &Task) -> Vec<Grant> {
    let permissions = task.tool_permissions;
    let mut grants = Vec::new();
    // WHY every file: a reading agent explores the repository beyond its
    // targets, as it did before grants were typed.
    if permissions.read {
        grants.push(Grant::Read(ResourcePattern("**".into())));
    }
    if permissions.write {
        grants.extend(
            task.context_refs
                .iter()
                .filter(|context| {
                    matches!(context.kind, ContextKind::File) && context.scope == Scope::ReadWrite
                })
                .map(|context| Grant::Write(resource_pattern(&context.id))),
        );
    }
    if permissions.bash {
        grants.push(Grant::Execute);
    }
    if permissions.web {
        grants.push(Grant::Network);
    }
    grants
}

fn is_directory(target: &str) -> bool {
    target == "." || target.ends_with(['/', '\\'])
}

fn resource_pattern(id: &str) -> ResourcePattern {
    if id == "." {
        ResourcePattern("**".into())
    } else if is_directory(id) {
        ResourcePattern(format!("{id}*"))
    } else {
        ResourcePattern(id.to_string())
    }
}

#[cfg(test)]
mod tests {
    use chrono::Duration;
    use koteli_shared::task::ToolPermissions;

    use super::*;
    use crate::execution_plan::compile;
    use crate::task_policy::Coupling;
    use crate::task_policy::tests::task;

    fn shown(authority: &Authority) -> Vec<String> {
        authority.grants.iter().map(ToString::to_string).collect()
    }

    fn manager(targets: &[&str]) -> Authority {
        let parent = task(targets);
        Authority::compile(
            &parent,
            &compile(&parent, &Coupling::unknown()),
            AgentId::new(),
        )
    }

    #[test]
    fn a_coordinator_manages_and_a_worker_implements() {
        let manager = manager(&["src/a.rs", "src/b.rs"]);
        assert_eq!(manager.role, Role::Manager);
        assert_eq!(
            shown(&manager),
            vec![
                "read:**",
                "write:src/a.rs",
                "write:src/b.rs",
                "network",
                "spawn:implementer"
            ]
        );

        let mut one = task(&["src/"]);
        one.tool_permissions = ToolPermissions {
            read: false,
            bash: true,
            web: false,
            ..ToolPermissions::default()
        };
        let worker = Authority::compile(&one, &compile(&one, &Coupling::unknown()), AgentId::new());
        assert_eq!(worker.role, Role::Implementer);
        assert_eq!(
            shown(&worker),
            vec!["write:src/*", "execute", "spawn:implementer"]
        );
    }

    #[test]
    fn only_an_implementer_of_a_directory_may_spawn() {
        for (targets, spawns) in [
            (&["src/"][..], true),
            (&["."], true),
            (&["src/a.rs"], false),
        ] {
            let one = task(targets);
            let worker =
                Authority::compile(&one, &compile(&one, &Coupling::unknown()), AgentId::new());
            assert_eq!(
                worker.grants.contains(&Grant::Spawn(Role::Implementer)),
                spawns,
                "{targets:?}"
            );
        }

        let mut read_only = task(&["src/"]);
        read_only.tool_permissions.write = false;
        let reader = Authority::compile(
            &read_only,
            &compile(&read_only, &Coupling::unknown()),
            AgentId::new(),
        );
        assert!(!reader.grants.contains(&Grant::Spawn(Role::Implementer)));
    }

    #[test]
    fn a_directory_implementer_admits_a_file_inside_it_only() {
        let one = task(&["src/"]);
        let worker = Authority::compile(&one, &compile(&one, &Coupling::unknown()), AgentId::new());

        assert_eq!(
            worker.admits_child(&task(&["src/a.rs"]), Utc::now()),
            Ok(())
        );
        assert_eq!(
            worker.admits_child(&task(&["docs/a.md"]), Utc::now()),
            Err(AuthorityError::Widens {
                grant: "write:docs/a.md".into()
            })
        );
    }

    #[test]
    fn no_compiled_authority_may_approve() {
        let mut one = task(&["src/auth/session.rs"]);
        one.tool_permissions = ToolPermissions {
            bash: true,
            web: true,
            ..ToolPermissions::default()
        };
        let worker = Authority::compile(&one, &compile(&one, &Coupling::unknown()), AgentId::new());
        for authority in [manager(&["src/a.rs", "src/b.rs"]), worker] {
            assert!(
                !authority
                    .grants
                    .iter()
                    .any(|grant| matches!(grant, Grant::Approve(_))),
                "{:?}",
                shown(&authority)
            );
        }
        assert_eq!(
            Grant::Approve(Approval::UnverifiedMerge).to_string(),
            "approve:unverified-merge"
        );
    }

    #[test]
    fn file_capabilities_enforce_the_file_grants_only() {
        let capabilities = manager(&["src/a.rs", "src/b.rs"]).file_capabilities();

        assert_eq!(
            capabilities,
            vec![
                Capability {
                    resource: ResourcePattern("**".into()),
                    actions: vec![Action::Read],
                },
                Capability {
                    resource: ResourcePattern("src/a.rs".into()),
                    actions: vec![Action::Write],
                },
                Capability {
                    resource: ResourcePattern("src/b.rs".into()),
                    actions: vec![Action::Write],
                },
            ]
        );
    }

    #[test]
    fn a_child_inside_its_parent_grants_is_admitted() {
        let manager = manager(&["src/a.rs", "src/b.rs", "docs/"]);

        for targets in [
            &["src/a.rs"][..],
            &["src/b.rs", "docs/notes.md"],
            &["docs/"],
        ] {
            assert_eq!(
                manager.admits_child(&task(targets), Utc::now()),
                Ok(()),
                "{targets:?}"
            );
        }
    }

    #[test]
    fn a_child_wider_than_its_parent_is_refused() {
        let manager = manager(&["src/a.rs", "src/b.rs"]);
        let mut shell = task(&["src/a.rs"]);
        shell.tool_permissions.bash = true;

        for (child, grant) in [
            (task(&["src/c.rs"]), "write:src/c.rs"),
            (task(&["src/"]), "write:src/*"),
            (shell, "execute"),
        ] {
            assert_eq!(
                manager.admits_child(&child, Utc::now()),
                Err(AuthorityError::Widens {
                    grant: grant.into()
                })
            );
        }
    }

    #[test]
    fn no_spawn_grant_or_an_expired_one_admits_no_child() {
        let one = task(&["src/a.rs"]);
        let worker = Authority::compile(&one, &compile(&one, &Coupling::unknown()), AgentId::new());
        assert_eq!(
            worker.admits_child(&one, Utc::now()),
            Err(AuthorityError::NoSpawnGrant(worker.agent))
        );

        let mut manager = manager(&["src/a.rs", "src/b.rs"]);
        let at = Utc::now() - Duration::seconds(1);
        manager.expires_at = Some(at);
        assert_eq!(
            manager.admits_child(&one, Utc::now()),
            Err(AuthorityError::Expired {
                agent: manager.agent,
                at
            })
        );
    }
}
