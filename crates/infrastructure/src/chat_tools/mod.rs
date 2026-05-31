mod coding_task;
mod file_ops;
mod grep;
mod run_cmd;
mod search;
mod write_fs;

pub use coding_task::RunCodingTask;
pub use file_ops::ReadFile;
pub use grep::GrepCode;
pub use run_cmd::RunCommand;
pub use search::SearchFiles;
pub use write_fs::WriteFile;

use std::sync::Arc;

use kxai_core::event::EventBus;
use kxai_core::runtime::RuntimeCommand;
use kxai_core::tool::Tool;
use tokio::sync::mpsc;

pub fn builtin_tools(root_dir: &str) -> Vec<Arc<dyn Tool>> {
    vec![
        Arc::new(SearchFiles::new(root_dir)),
        Arc::new(GrepCode::new(root_dir)),
        Arc::new(ReadFile::new(root_dir)),
        Arc::new(WriteFile::new(root_dir)),
        Arc::new(RunCommand::new()),
    ]
}

pub fn per_agent_tools(root_dir: &str, allow_write: bool, _allow_command: bool) -> Vec<Arc<dyn Tool>> {
    let mut tools: Vec<Arc<dyn Tool>> = vec![
        Arc::new(SearchFiles::new(root_dir)),
        Arc::new(GrepCode::new(root_dir)),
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
) -> Vec<Arc<dyn Tool>> {
    vec![
        Arc::new(SearchFiles::new(root_dir)),
        Arc::new(GrepCode::new(root_dir)),
        Arc::new(ReadFile::new(root_dir)),
        Arc::new(WriteFile::new(root_dir)),
        Arc::new(RunCommand::new()),
        Arc::new(RunCodingTask::new(cmd_tx, event_bus)),
    ]
}
