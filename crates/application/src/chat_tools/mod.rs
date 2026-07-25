//! Application-owned composition of interactive chat tools.

mod coding_task;
mod daemon_agent_task;

pub use coding_task::RunAgentTask;
pub use daemon_agent_task::DaemonRunAgentTask;

use std::sync::Arc;

use globset::GlobSet;
use kxai_client::DaemonClient;
use kxai_core::event::EventBus;
use kxai_core::runtime::RuntimeHandle;
use kxai_core::tool::Tool;
use kxai_infrastructure::process::CommandPolicy;
use kxai_infrastructure::tools::{GrepCode, ReadFile, RunCommand, SearchFiles, WriteFile};
use kxai_shared::task::ToolPermissions;
use tokio::sync::Mutex;

/// Build the baseline read-only project tool catalog.
pub fn builtin_tools(root_dir: &str, ignore_set: Option<GlobSet>) -> Vec<Arc<dyn Tool>> {
    vec![
        Arc::new(SearchFiles::with_ignore(root_dir, ignore_set.clone())),
        Arc::new(GrepCode::with_ignore(root_dir, ignore_set)),
        Arc::new(ReadFile::new(root_dir)),
    ]
}

/// Build a project tool catalog constrained by one agent profile's permissions.
pub fn per_agent_tools(
    root_dir: &str,
    permissions: ToolPermissions,
    ignore_set: Option<GlobSet>,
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
        tools.push(Arc::new(WriteFile::new(root_dir)));
    }
    if permissions.execute {
        tools.push(Arc::new(RunCommand::new(
            root_dir,
            CommandPolicy::development_tools(),
        )));
    }
    tools
}

/// Build local chat tools with in-process child-task delegation.
pub fn tools_with_coding(
    root_dir: &str,
    runtime: RuntimeHandle,
    event_bus: Arc<EventBus>,
    ignore_set: Option<GlobSet>,
) -> Vec<Arc<dyn Tool>> {
    vec![
        Arc::new(SearchFiles::with_ignore(root_dir, ignore_set.clone())),
        Arc::new(GrepCode::with_ignore(root_dir, ignore_set)),
        Arc::new(ReadFile::new(root_dir)),
        Arc::new(WriteFile::new(root_dir)),
        Arc::new(RunAgentTask::new(runtime, event_bus)),
    ]
}

/// Build chat tools with child-task delegation through a daemon client.
pub fn tools_with_daemon_agent(
    root_dir: &str,
    permissions: ToolPermissions,
    daemon_client: Arc<Mutex<DaemonClient>>,
    ignore_set: Option<GlobSet>,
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
        tools.push(Arc::new(WriteFile::new(root_dir)));
    }
    if permissions.execute {
        tools.push(Arc::new(RunCommand::new(
            root_dir,
            CommandPolicy::development_tools(),
        )));
    }
    tools
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action_capable_tools_are_destructive_by_default() {
        let tools: Vec<Arc<dyn Tool>> = vec![
            Arc::new(WriteFile::new(".")),
            Arc::new(RunCommand::new(".", CommandPolicy::development_tools())),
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
    fn read_only_profiles_receive_no_write_or_process_tools() {
        let tools = per_agent_tools(
            ".",
            ToolPermissions {
                read: true,
                write: false,
                execute: false,
            },
            None,
        );
        let names: Vec<_> = tools.iter().map(|tool| tool.def().name).collect();

        assert!(!names.iter().any(|name| name == "write_file"));
        assert!(!names.iter().any(|name| name == "run_command"));
    }

    #[test]
    fn no_read_profile_receives_no_file_tools() {
        let tools = per_agent_tools(
            ".",
            ToolPermissions {
                read: false,
                write: false,
                execute: false,
            },
            None,
        );

        assert!(tools.is_empty());
    }
}
