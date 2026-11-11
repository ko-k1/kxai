//! Sub-task changes staged for the task that started them.
//!
//! I-012 inside the authority protocol (ADR-0013, AO4): a sub-task an
//! implementer started with `spawn_subtask` does not commit to the project.
//! The workflow validates its change as any other, then stages it here; the
//! parent takes it into its own work, and the parent's one commit lands
//! both. A parent that fails therefore lands nothing of its sub-tasks.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use koteli_shared::event::FileChange;
use koteli_shared::id::TaskId;

/// The check a staged sub-task records: its change passed every check and
/// waits in its parent's work instead of the project.
pub const STAGED_CHECK: &str = "Staged";

/// Which tasks stage their accepted change for a parent, and what they
/// staged.
#[derive(Debug, Default)]
pub struct StagingRegistry {
    tasks: Mutex<HashMap<TaskId, Option<Vec<FileChange>>>>,
}

impl StagingRegistry {
    /// `child`'s accepted change goes to its parent, not the project.
    ///
    /// WHY before the child is submitted: a child that finished before it
    /// was expected would commit to the project.
    pub fn expect(&self, child: TaskId) {
        self.tasks().entry(child).or_insert(None);
    }

    /// Whether `task`'s accepted change is staged rather than committed.
    pub fn expects(&self, task: TaskId) -> bool {
        self.tasks().contains_key(&task)
    }

    /// Stage `changes` for `task`'s parent; `false` when `task` is not
    /// expected, so its change commits as before.
    pub fn stage(&self, task: TaskId, changes: Vec<FileChange>) -> bool {
        match self.tasks().get_mut(&task) {
            Some(slot) => {
                *slot = Some(changes);
                true
            }
            None => false,
        }
    }

    /// What `child` staged, once; the child is no longer expected after.
    pub fn take(&self, child: TaskId) -> Option<Vec<FileChange>> {
        self.tasks().remove(&child).flatten()
    }

    /// Stop expecting `child`, dropping anything it staged.
    pub fn forget(&self, child: TaskId) {
        self.tasks().remove(&child);
    }

    fn tasks(&self) -> MutexGuard<'_, HashMap<TaskId, Option<Vec<FileChange>>>> {
        // WHY recover: the map holds plain data and every update is one
        // statement, so a panic elsewhere never leaves it half written.
        self.tasks.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use koteli_shared::event::ChangeType;

    use super::*;

    fn change(path: &str) -> FileChange {
        FileChange {
            path: path.into(),
            old_hash: None,
            new_content: b"staged\n".to_vec(),
            change_type: ChangeType::Create,
        }
    }

    #[test]
    fn an_expected_task_stages_and_is_taken_once() {
        let registry = StagingRegistry::default();
        let child = TaskId::new();
        registry.expect(child);

        assert!(registry.expects(child));
        assert!(registry.stage(child, vec![change("src/a.rs")]));
        let taken = registry.take(child).expect("staged changes");
        assert_eq!(taken[0].path, "src/a.rs");
        assert!(registry.take(child).is_none());
        assert!(!registry.expects(child));
    }

    #[test]
    fn a_task_nobody_expects_does_not_stage() {
        let registry = StagingRegistry::default();
        let task = TaskId::new();

        assert!(!registry.expects(task));
        assert!(!registry.stage(task, vec![change("src/a.rs")]));
        assert!(registry.take(task).is_none());
    }

    #[test]
    fn an_expected_task_that_staged_nothing_yet_takes_none() {
        let registry = StagingRegistry::default();
        let child = TaskId::new();
        registry.expect(child);

        assert!(registry.take(child).is_none());
    }

    #[test]
    fn a_forgotten_task_commits_again() {
        let registry = StagingRegistry::default();
        let child = TaskId::new();
        registry.expect(child);
        registry.forget(child);

        assert!(!registry.stage(child, vec![change("src/a.rs")]));
    }

    #[test]
    fn a_retried_child_restages_over_its_earlier_change() {
        let registry = StagingRegistry::default();
        let child = TaskId::new();
        registry.expect(child);
        registry.expect(child);
        assert!(registry.stage(child, vec![change("src/a.rs")]));
        assert!(registry.stage(child, vec![change("src/b.rs")]));

        assert_eq!(registry.take(child).unwrap()[0].path, "src/b.rs");
    }
}
