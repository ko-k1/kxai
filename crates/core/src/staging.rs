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
    /// Expected tasks whose hard checks run as information: later steps
    /// change the files that use theirs (I-051 S4b).
    deferred: Mutex<std::collections::HashSet<TaskId>>,
    /// Tasks that lead an area of a split task (I-052 S4).
    leads: Mutex<std::collections::HashSet<TaskId>>,
    /// Dependencies a child inherits from the Domain Lead that started it,
    /// whose staged changes it builds on as well as its own's (I-052 S4).
    inherited: Mutex<HashMap<TaskId, Vec<TaskId>>>,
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
        self.deferred_set().remove(&child);
        self.tasks().remove(&child).flatten()
    }

    /// Stop expecting `child`, dropping anything it staged.
    pub fn forget(&self, child: TaskId) {
        self.tasks().remove(&child);
        self.deferred_set().remove(&child);
    }

    /// Run `child`'s hard checks as information: a later step of its split
    /// task changes the files that use what it changes, and the split task's
    /// combined change is validated before it lands.
    pub fn defer(&self, child: TaskId) {
        self.deferred_set().insert(child);
    }

    /// Whether `task`'s hard checks run as information.
    pub fn defers(&self, task: TaskId) -> bool {
        self.deferred_set().contains(&task)
    }

    /// What `child` staged, without taking it: the base a step that waits
    /// for it builds on.
    pub fn peek(&self, child: TaskId) -> Option<Vec<FileChange>> {
        self.tasks().get(&child).cloned().flatten()
    }

    /// `child` leads an area of its split task: it plans and coordinates its
    /// area's steps (I-052 S4).
    pub fn lead(&self, child: TaskId) {
        self.leads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(child);
    }

    /// Whether `task` leads an area.
    pub fn leads(&self, task: TaskId) -> bool {
        self.leads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&task)
    }

    /// `child` also builds on what `dependencies` staged: its Domain Lead's
    /// own dependencies, in another area (I-052 S4).
    pub fn inherit(&self, child: TaskId, dependencies: Vec<TaskId>) {
        if !dependencies.is_empty() {
            self.inherited
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(child, dependencies);
        }
    }

    /// What `task` builds on: the staged changes of its `dependencies` and of
    /// those it inherits.
    pub fn staged_for(&self, task: TaskId, dependencies: &[TaskId]) -> Vec<FileChange> {
        let inherited = self
            .inherited
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&task)
            .cloned()
            .unwrap_or_default();
        let all: Vec<TaskId> = dependencies.iter().copied().chain(inherited).collect();
        self.staged_by(&all)
    }

    /// What the tasks in `dependencies` staged, together: the changes a step
    /// that waits for them builds on (I-051 S4b). Empty when none staged.
    pub fn staged_by(&self, dependencies: &[TaskId]) -> Vec<FileChange> {
        dependencies
            .iter()
            .filter_map(|task| self.peek(*task))
            .flatten()
            .collect()
    }

    fn deferred_set(&self) -> MutexGuard<'_, std::collections::HashSet<TaskId>> {
        self.deferred.lock().unwrap_or_else(PoisonError::into_inner)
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

    #[test]
    fn a_child_builds_on_what_its_domain_leads_dependencies_staged() {
        let registry = StagingRegistry::default();
        let other_area = TaskId::new();
        let sibling = TaskId::new();
        let child = TaskId::new();
        for (task, path) in [
            (other_area, "crates/a/src/defs.rs"),
            (sibling, "crates/b/src/x.rs"),
        ] {
            registry.expect(task);
            registry.stage(
                task,
                vec![FileChange {
                    path: path.into(),
                    old_hash: None,
                    new_content: b"staged".to_vec(),
                    change_type: koteli_shared::event::ChangeType::Modify,
                }],
            );
        }

        let alone: Vec<String> = registry
            .staged_for(child, &[sibling])
            .into_iter()
            .map(|c| c.path)
            .collect();
        registry.inherit(child, vec![other_area]);
        let inherited: Vec<String> = registry
            .staged_for(child, &[sibling])
            .into_iter()
            .map(|c| c.path)
            .collect();

        assert_eq!(alone, ["crates/b/src/x.rs"]);
        assert_eq!(inherited, ["crates/b/src/x.rs", "crates/a/src/defs.rs"]);
        registry.lead(child);
        assert!(registry.leads(child));
        assert!(!registry.leads(sibling));
    }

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
