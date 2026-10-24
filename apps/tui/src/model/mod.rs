pub mod chat;
pub mod graph;
pub mod submit;
pub mod tasks;
pub mod thinking;

use koteli_shared::id::TaskId;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    TaskList,
    TaskDetail(TaskId),
    Graph(graph::GraphScope),
    Submit,
    Chat,
    ManualConnect,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FocusField {
    Description,
    Targets,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ManualConnectField {
    Port,
    FilePath,
}
