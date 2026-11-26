//! Which definitions a task locks, from its description and its target
//! files (I-056 S2).

use std::collections::BTreeSet;
use std::path::PathBuf;

use koteli_core::scheduler::{DefinitionLocks, Locks};
use koteli_infrastructure::project_path::ProjectPathResolver;
use koteli_shared::task::{ContextKind, Scope, Task};
use tracing::debug;

/// Finds a task's locks in the files of the project at `root`.
pub struct ProjectDefinitionLocks {
    root: PathBuf,
}

impl ProjectDefinitionLocks {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }
}

impl DefinitionLocks for ProjectDefinitionLocks {
    /// For each writable `.rs` target, the definitions whose name or
    /// `Owner::name` the description holds as a whole identifier; a target
    /// naming none, not Rust, or unreadable is left out (locked whole).
    ///
    /// WHY the description: it is all that says, before the worker writes,
    /// which definitions the task means to change; a wrong guess is caught
    /// by the commit's entity check (I-055 S4).
    fn locks(&self, task: &Task) -> Locks {
        let Ok(resolver) = ProjectPathResolver::new(&self.root) else {
            return Locks::new();
        };
        let mut locks = Locks::new();
        for target in task.context_refs.iter().filter(|context| {
            matches!(context.kind, ContextKind::File) && context.scope == Scope::ReadWrite
        }) {
            let path = target.id.replace('\\', "/");
            if !path.ends_with(".rs") {
                continue;
            }
            // WHY the path policy: the target is model-written and must not
            // read outside the project.
            let Ok(file) = resolver.resolve_file(&path) else {
                continue;
            };
            let Ok(content) = std::fs::read(&file) else {
                continue;
            };
            let named: BTreeSet<String> = crate::world::entities_of(&path, &content)
                .into_iter()
                .filter(|entity| {
                    crate::world::entity_names(&entity.id)
                        .iter()
                        .any(|name| crate::world::names_word(&task.description, name))
                })
                .map(|entity| entity.id)
                .collect();
            if !named.is_empty() {
                debug!(task = %task.id, target = %target.id, locks = ?named, "the task locks definitions");
                locks.insert(target.id.clone(), named);
            }
        }
        locks
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(targets: &[&str], description: &str) -> Task {
        let mut task: Task = serde_json::from_value(serde_json::json!({
            "id": koteli_shared::id::TaskId::new(),
            "description": "",
            "kind": "implement",
            "state": "Queued",
            "priority": 0,
            "dependencies": [],
            "owner": null,
            "context_refs": [],
            "budget": serde_json::to_value(koteli_shared::task::TaskBudget::default()).unwrap(),
            "created_at": chrono::Utc::now(),
            "deadline": null,
            "agent_profile": null,
            "tool_permissions": serde_json::to_value(koteli_shared::task::ToolPermissions::default()).unwrap(),
            "retry_feedback": []
        }))
        .unwrap();
        task.description = description.into();
        task.context_refs = targets
            .iter()
            .map(|target| koteli_shared::task::ContextRef {
                kind: ContextKind::File,
                id: (*target).into(),
                scope: Scope::ReadWrite,
            })
            .collect();
        task
    }

    #[test]
    fn a_task_locks_the_definitions_its_description_names_in_its_rust_targets() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("src")).unwrap();
        std::fs::write(
            root.path().join("src/lib.rs"),
            "pub fn first() {}\npub fn last() {}\npub struct Calc;\nimpl Calc {\n    pub fn add(&self) {}\n}\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn first_works() {}\n}\n",
        )
        .unwrap();
        std::fs::write(root.path().join("README.md"), "first").unwrap();
        let finder = ProjectDefinitionLocks::new(root.path().to_path_buf());

        let locks = finder.locks(&task(
            &["src/lib.rs", "README.md"],
            "Make `last` return 2 and call Calc::add from it; first_works stays",
        ));

        assert_eq!(
            locks["src/lib.rs"]
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            [
                "rust:src/lib.rs::Calc#struct",
                "rust:src/lib.rs::Calc::add#method",
                "rust:src/lib.rs::last#function"
            ],
            "test code is not lockable; first is not named"
        );
        assert!(
            !locks.contains_key("README.md"),
            "other files are locked whole"
        );
        assert!(
            finder.locks(&task(&["src/lib.rs"], "tidy up")).is_empty(),
            "none named: whole"
        );
        assert!(finder.locks(&task(&["../outside.rs"], "first")).is_empty());
    }
}
