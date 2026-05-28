pub mod chat;
pub mod tasks;
pub mod submit;

use kxai_shared::id::TaskId;

#[derive(Clone, PartialEq)]
pub enum Mode {
    TaskList,
    TaskDetail(TaskId),
    Submit,
    Chat,
}

#[derive(Clone, Copy, PartialEq)]
pub enum FocusField {
    Description,
    Targets,
}
