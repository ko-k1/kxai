//! Application-owned composition of interactive chat tools.

mod coding_task;
mod daemon_agent_task;

pub use coding_task::RunAgentTask;
pub use daemon_agent_task::DaemonRunAgentTask;

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use globset::GlobSet;
use koteli_client::DaemonClient;
use koteli_core::repository::{Repository, WorkspaceRepository, WorkspaceTurnTransaction};
use koteli_core::tool::{AgentToolRuntime, Tool, TurnTransaction};
use koteli_infrastructure::process::{
    AgentSandboxConfig, AgentShellMode, OciSandboxRunner, ShellPolicy,
};
use koteli_infrastructure::repository::FilesystemRepository;
use koteli_infrastructure::tools::{
    AgentIgnorePolicy, AgentIgnoreRepository, Bash, EditFile, GrepCode, ReadFile, SearchFiles,
    WebFetch, WebSearch, WorkspaceBash, WriteFile,
};
use koteli_shared::id::{AgentId, TaskId};
use koteli_shared::task::ToolPermissions;
use tokio::sync::Mutex;

use crate::daemon::DaemonApplication;

#[derive(Debug, thiserror::Error)]
pub enum ToolSetupError {
    #[error("failed to open project repository: {0}")]
    Repository(String),
    #[error("failed to load agent access policy: {0}")]
    Ignore(String),
    #[error("failed to activate agent shell sandbox: {0}")]
    Sandbox(String),
}

/// Build a transactional interactive workspace. File tools and the optional
/// shell tool share one overlay and commit only when the agent turn succeeds.
pub fn per_agent_runtime(
    root_dir: &str,
    permissions: ToolPermissions,
    sandbox: Option<&AgentSandboxConfig>,
    web_cache_dir: Option<&Path>,
) -> Result<AgentToolRuntime, ToolSetupError> {
    let mode = if sandbox.is_some() {
        AgentShellMode::Oci
    } else {
        AgentShellMode::TransactionalHost
    };
    per_agent_runtime_with_shell(root_dir, permissions, mode, sandbox, None, web_cache_dir)
}

pub fn per_agent_runtime_with_shell(
    root_dir: &str,
    permissions: ToolPermissions,
    shell_mode: AgentShellMode,
    sandbox: Option<&AgentSandboxConfig>,
    repository: Option<Arc<dyn Repository>>,
    web_cache_dir: Option<&Path>,
) -> Result<AgentToolRuntime, ToolSetupError> {
    let base: Arc<dyn Repository> = if let Some(repo) = repository {
        repo
    } else {
        Arc::new(
            FilesystemRepository::try_create(root_dir.into(), None)
                .map_err(|error| ToolSetupError::Repository(error.to_string()))?,
        )
    };
    let policy = Arc::new(
        AgentIgnorePolicy::load(std::path::Path::new(root_dir))
            .map_err(|error| ToolSetupError::Ignore(error.to_string()))?,
    );
    let filtered: Arc<dyn Repository> = Arc::new(AgentIgnoreRepository::new(base, policy.clone()));
    let workspace = Arc::new(WorkspaceRepository::new(filtered));
    let tool_repository: Arc<dyn Repository> = workspace.clone();
    let writable_paths = if permissions.write {
        vec![std::path::PathBuf::from(".")]
    } else {
        Vec::new()
    };
    let mut tools =
        koteli_agents::code_repository_tools(tool_repository, permissions.read, writable_paths);
    tools.extend(web_tools(permissions.web, web_cache_dir));
    if permissions.bash {
        match shell_mode {
            AgentShellMode::Disabled => {
                return Err(ToolSetupError::Sandbox(
                    "bash permission requires [agent_shell].mode = \"transactional_host\" or \"oci\""
                        .into(),
                ));
            }
            AgentShellMode::Oci => {
                let config = sandbox.ok_or_else(|| {
                    ToolSetupError::Sandbox(
                        "[agent_sandbox].image is required for OCI shell mode".into(),
                    )
                })?;
                let runner = OciSandboxRunner::detect(config)
                    .map_err(|error| ToolSetupError::Sandbox(error.to_string()))?;
                tools.push(Arc::new(WorkspaceBash::new(
                    workspace.clone(),
                    policy.clone(),
                    runner,
                )));
            }
            AgentShellMode::TransactionalHost => tools.push(Arc::new(
                WorkspaceBash::untrusted_host(workspace.clone(), policy.clone()),
            )),
        }
    }
    let workspace_transaction = Arc::new(WorkspaceTurnTransaction::new(
        workspace,
        TaskId::new(),
        AgentId::new(),
    ));
    let transaction = Arc::new(ReloadingTransaction {
        policy,
        inner: workspace_transaction,
    });
    Ok(AgentToolRuntime::new(tools, Some(transaction)))
}

struct ReloadingTransaction {
    policy: Arc<AgentIgnorePolicy>,
    inner: Arc<WorkspaceTurnTransaction>,
}

#[async_trait]
impl TurnTransaction for ReloadingTransaction {
    async fn begin(&self) -> Result<(), String> {
        self.policy.reload().map_err(|error| error.to_string())?;
        self.inner.begin().await
    }

    async fn commit(&self) -> Result<(), String> {
        self.inner.commit().await
    }

    async fn rollback(&self) -> Result<(), String> {
        self.inner.rollback().await
    }
}

/// Build the baseline read-only project tool catalog.
pub fn builtin_tools(
    root_dir: &str,
    ignore_set: Option<GlobSet>,
    web_cache_dir: Option<&Path>,
) -> Vec<Arc<dyn Tool>> {
    let mut tools: Vec<Arc<dyn Tool>> = vec![
        Arc::new(SearchFiles::with_ignore(root_dir, ignore_set.clone())),
        Arc::new(GrepCode::with_ignore(root_dir, ignore_set)),
        Arc::new(ReadFile::new(root_dir)),
    ];
    tools.extend(web_tools(true, web_cache_dir));
    tools
}

/// Read-only web access, enabled only when the profile grants network egress.
///
/// `web_fetch` caches responses in `cache_dir`, so paging through a long page
/// and re-reading it later cost one request. The directory belongs to whoever
/// composed the tools — the daemon's project store, or a client's own session
/// store — and `None` disables the cache rather than guessing a location: a
/// client must never bring a project `.koteli` into being by reading a page.
fn web_tools(enabled: bool, cache_dir: Option<&Path>) -> Vec<Arc<dyn Tool>> {
    if !enabled {
        return Vec::new();
    }
    let fetch = match cache_dir {
        Some(dir) => WebFetch::with_cache(dir),
        None => WebFetch::new(),
    };
    vec![Arc::new(WebSearch::new()) as Arc<dyn Tool>, Arc::new(fetch)]
}

/// Build a project tool catalog constrained by one agent profile's permissions.
pub fn per_agent_tools(
    root_dir: &str,
    permissions: ToolPermissions,
    ignore_set: Option<GlobSet>,
    web_cache_dir: Option<&Path>,
) -> Vec<Arc<dyn Tool>> {
    let mut tools: Vec<Arc<dyn Tool>> = Vec::new();
    if permissions.read {
        tools.extend([
            Arc::new(SearchFiles::with_ignore(root_dir, ignore_set.clone())) as Arc<dyn Tool>,
            Arc::new(GrepCode::with_ignore(root_dir, ignore_set)),
            Arc::new(ReadFile::new(root_dir)),
        ]);
    }
    if permissions.write {
        tools.push(Arc::new(EditFile::new(root_dir)));
        tools.push(Arc::new(WriteFile::new(root_dir)));
    }
    if permissions.bash {
        tools.push(Arc::new(Bash::new(
            root_dir,
            ShellPolicy::development_tools(),
        )));
    }
    tools.extend(web_tools(permissions.web, web_cache_dir));
    tools
}

/// Build local chat tools with in-process child-task delegation.
pub fn tools_with_coding(
    root_dir: &str,
    application: Arc<DaemonApplication>,
    ignore_set: Option<GlobSet>,
    web_cache_dir: Option<&Path>,
) -> Vec<Arc<dyn Tool>> {
    let mut tools: Vec<Arc<dyn Tool>> = vec![
        Arc::new(SearchFiles::with_ignore(root_dir, ignore_set.clone())),
        Arc::new(GrepCode::with_ignore(root_dir, ignore_set)),
        Arc::new(ReadFile::new(root_dir)),
        Arc::new(EditFile::new(root_dir)),
        Arc::new(WriteFile::new(root_dir)),
        Arc::new(RunAgentTask::new(application)),
    ];
    tools.extend(web_tools(true, web_cache_dir));
    tools
}

/// Build chat tools with child-task delegation through a daemon client.
pub fn tools_with_daemon_agent(
    root_dir: &str,
    permissions: ToolPermissions,
    daemon_client: Arc<Mutex<DaemonClient>>,
    ignore_set: Option<GlobSet>,
    web_cache_dir: Option<&Path>,
) -> Vec<Arc<dyn Tool>> {
    let mut tools: Vec<Arc<dyn Tool>> = Vec::new();
    if permissions.read {
        tools.extend([
            Arc::new(SearchFiles::with_ignore(root_dir, ignore_set.clone())) as Arc<dyn Tool>,
            Arc::new(GrepCode::with_ignore(root_dir, ignore_set)),
            Arc::new(ReadFile::new(root_dir)),
        ]);
    }
    if permissions.write {
        tools.push(Arc::new(DaemonRunAgentTask::new(daemon_client)));
        tools.push(Arc::new(EditFile::new(root_dir)));
        tools.push(Arc::new(WriteFile::new(root_dir)));
    }
    if permissions.bash {
        tools.push(Arc::new(Bash::new(
            root_dir,
            ShellPolicy::development_tools(),
        )));
    }
    tools.extend(web_tools(permissions.web, web_cache_dir));
    tools
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action_capable_tools_are_destructive_by_default() {
        let tools: Vec<Arc<dyn Tool>> = vec![
            Arc::new(EditFile::new(".")),
            Arc::new(WriteFile::new(".")),
            Arc::new(Bash::new(".", ShellPolicy::development_tools())),
        ];

        let definitions = tools
            .iter()
            .map(|tool| tool.def())
            .chain(std::iter::once(RunAgentTask::definition()));
        for definition in definitions {
            assert!(
                definition.is_destructive,
                "{} must require confirmation",
                definition.name
            );
        }
    }

    #[test]
    fn read_only_profiles_receive_no_write_or_bash_tools() {
        let tools = per_agent_tools(
            ".",
            ToolPermissions {
                read: true,
                write: false,
                bash: false,
                web: true,
            },
            None,
            None,
        );
        let names: Vec<_> = tools.iter().map(|tool| tool.def().name).collect();

        assert!(!names.iter().any(|name| name == "write_file"));
        assert!(!names.iter().any(|name| name == "edit_file"));
        assert!(!names.iter().any(|name| name == "bash"));
    }

    #[test]
    fn no_read_profile_receives_no_file_tools() {
        let tools = per_agent_tools(
            ".",
            ToolPermissions {
                read: false,
                write: false,
                bash: false,
                web: false,
            },
            None,
            None,
        );

        assert!(tools.is_empty());
    }

    #[test]
    fn web_tools_follow_the_web_permission() {
        let granted = per_agent_tools(
            ".",
            ToolPermissions {
                read: true,
                write: false,
                bash: false,
                web: true,
            },
            None,
            None,
        );
        let denied = per_agent_tools(
            ".",
            ToolPermissions {
                read: true,
                write: false,
                bash: false,
                web: false,
            },
            None,
            None,
        );
        let names =
            |tools: &[Arc<dyn Tool>]| tools.iter().map(|tool| tool.def().name).collect::<Vec<_>>();

        assert!(names(&granted).contains(&"web_search".to_string()));
        assert!(names(&granted).contains(&"web_fetch".to_string()));
        assert!(!names(&denied).iter().any(|name| name.starts_with("web_")));
    }

    #[test]
    fn web_tools_are_read_only_and_need_no_confirmation() {
        for tool in web_tools(true, None) {
            let def = tool.def();

            assert!(!def.is_destructive, "{} must not be destructive", def.name);
            assert!(!tool.requires_confirmation(&serde_json::json!({})));
        }
    }

    #[test]
    fn transactional_host_shell_marks_risky_confirmations_with_warning() {
        let root = tempfile::tempdir().unwrap();
        let runtime = per_agent_runtime_with_shell(
            &root.path().to_string_lossy(),
            ToolPermissions {
                read: true,
                write: true,
                bash: true,
                web: true,
            },
            AgentShellMode::TransactionalHost,
            None,
            None,
            None,
        )
        .unwrap();
        let bash = runtime
            .iter()
            .find(|tool| tool.def().name == "bash")
            .unwrap()
            .def();

        assert!(bash.is_destructive);
        assert!(bash.description.contains("UNTRUSTED HOST COMMAND"));
        assert!(
            bash.description
                .contains("cannot be detected or rolled back")
        );
        let bash_tool = runtime
            .iter()
            .find(|tool| tool.def().name == "bash")
            .unwrap();
        assert!(!bash_tool.requires_confirmation(&serde_json::json!({
            "command": "cargo test --workspace"
        })));
        assert!(bash_tool.requires_confirmation(&serde_json::json!({
            "command": "rm -rf src"
        })));
    }
}
