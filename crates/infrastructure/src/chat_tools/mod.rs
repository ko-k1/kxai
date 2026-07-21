mod coding_task;
mod daemon_agent_task;
mod file_ops;
mod grep;
mod run_cmd;
mod search;
mod write_fs;

pub use coding_task::RunAgentTask;
pub use daemon_agent_task::DaemonRunAgentTask;
pub use file_ops::ReadFile;
pub use grep::GrepCode;
pub use run_cmd::RunCommand;
pub use search::{SearchFiles, visit_repository};
pub use write_fs::WriteFile;

use std::path::Path;
use std::sync::Arc;

use globset::{Glob, GlobSet, GlobSetBuilder};
use kxai_client::DaemonClient;
use kxai_core::event::EventBus;
use kxai_core::runtime::RuntimeCommand;
use kxai_core::tool::Tool;
use tokio::sync::Mutex;
use tokio::sync::mpsc;

pub fn load_agentignore(koteli_dir: &Path) -> Option<GlobSet> {
    let path = koteli_dir.join(".agentignore");
    let contents = std::fs::read_to_string(path).ok()?;
    let mut builder = GlobSetBuilder::new();
    for line in contents.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Ok(glob) = Glob::new(line) {
            builder.add(glob);
        }
    }
    builder.build().ok()
}

pub fn builtin_tools(root_dir: &str, ignore_set: Option<GlobSet>) -> Vec<Arc<dyn Tool>> {
    vec![
        Arc::new(SearchFiles::with_ignore(root_dir, ignore_set.clone())),
        Arc::new(GrepCode::with_ignore(root_dir, ignore_set)),
        Arc::new(ReadFile::new(root_dir)),
        Arc::new(WriteFile::new(root_dir)),
        Arc::new(RunCommand::new()),
    ]
}

pub fn per_agent_tools(
    root_dir: &str,
    allow_write: bool,
    _allow_command: bool,
    ignore_set: Option<GlobSet>,
) -> Vec<Arc<dyn Tool>> {
    let mut tools: Vec<Arc<dyn Tool>> = vec![
        Arc::new(SearchFiles::with_ignore(root_dir, ignore_set.clone())),
        Arc::new(GrepCode::with_ignore(root_dir, ignore_set)),
        Arc::new(ReadFile::new(root_dir)),
        Arc::new(RunCommand::new()),
    ];
    if allow_write {
        tools.push(Arc::new(WriteFile::new(root_dir)));
    }
    tools
}

pub fn tools_with_coding(
    root_dir: &str,
    cmd_tx: mpsc::Sender<RuntimeCommand>,
    event_bus: Arc<EventBus>,
    ignore_set: Option<GlobSet>,
) -> Vec<Arc<dyn Tool>> {
    vec![
        Arc::new(SearchFiles::with_ignore(root_dir, ignore_set.clone())),
        Arc::new(GrepCode::with_ignore(root_dir, ignore_set)),
        Arc::new(ReadFile::new(root_dir)),
        Arc::new(WriteFile::new(root_dir)),
        Arc::new(RunCommand::new()),
        Arc::new(RunAgentTask::new(cmd_tx, event_bus)),
    ]
}

pub fn tools_with_daemon_agent(
    root_dir: &str,
    allow_write: bool,
    daemon_client: Arc<Mutex<DaemonClient>>,
    ignore_set: Option<GlobSet>,
) -> Vec<Arc<dyn Tool>> {
    let mut tools: Vec<Arc<dyn Tool>> = vec![
        Arc::new(SearchFiles::with_ignore(root_dir, ignore_set.clone())),
        Arc::new(GrepCode::with_ignore(root_dir, ignore_set)),
        Arc::new(ReadFile::new(root_dir)),
        Arc::new(RunCommand::new()),
        Arc::new(DaemonRunAgentTask::new(daemon_client)),
    ];
    if allow_write {
        tools.push(Arc::new(WriteFile::new(root_dir)));
    }
    tools
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action_capable_tools_are_destructive_by_default() {
        let (tx, _rx) = mpsc::channel(1);
        let tools: Vec<Arc<dyn Tool>> = vec![
            Arc::new(WriteFile::new(".")),
            Arc::new(RunCommand::new()),
            Arc::new(RunAgentTask::new(tx, Arc::new(EventBus::new()))),
        ];

        for definition in tools.iter().map(|tool| tool.def()) {
            assert!(
                definition.is_destructive,
                "{} must require confirmation",
                definition.name
            );
        }
    }
}
