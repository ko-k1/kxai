pub mod chat;
pub mod graph;
pub mod sidebar;
pub mod tasks;
pub mod thinking;

use koteli_shared::id::TaskId;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    TaskList,
    TaskDetail(TaskId),
    Graph(graph::GraphScope),
    Chat,
    ManualConnect,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ManualConnectField {
    Port,
    FilePath,
}
