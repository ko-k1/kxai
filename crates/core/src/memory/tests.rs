use chrono::Utc;
use koteli_shared::id::TaskId;
use koteli_shared::task::{
    ContextKind, ContextRef, Scope, Task, TaskBudget, TaskState, ToolPermissions,
};

use super::*;
use crate::execution::{StoredPlan, TaskRecord};
use crate::snapshot_pins::CommittedFile;
use crate::validation::ValidationResult;

fn task(state: TaskState) -> Task {
    Task {
        id: TaskId::new(),
        description: "tighten token checks\nmore detail".into(),
        kind: "implement".into(),
        state,
        priority: 0,
        dependencies: Vec::new(),
        owner: None,
        context_refs: vec![ContextRef {
            kind: ContextKind::File,
            id: "src/auth.rs".into(),
            scope: Scope::ReadWrite,
        }],
        budget: TaskBudget::default(),
        created_at: Utc::now(),
        deadline: None,
        agent_profile: None,
        tool_permissions: ToolPermissions::default(),
        retry_feedback: Vec::new(),
        brief: Default::default(),
        session: None,
        parent: None,
        resumes: None,
    }
}

fn hash(_: &str) -> Option<String> {
    Some("h-now".into())
}

#[test]
fn a_failed_task_teaches_its_failures_with_their_provenance() {
    let mut record = TaskRecord::new(task(TaskState::Failed));
    record.checks = vec![
        ValidationResult::failed("TypeCheck", true, "expected bool, found Option<bool>"),
        ValidationResult::failed(
            "Review",
            false,
            "criterion not met: tests pass — src/auth.rs: `fn x()` (no test)",
        ),
        ValidationResult::passed("Lint", true),
    ];

    let items = items_from(&record, hash);

    assert_eq!(items.len(), 2);
    assert_eq!(items[0].kind, MemoryKind::Failure);
    assert_eq!(items[0].status, MemoryStatus::Unverified);
    assert_eq!(
        items[0].statement,
        "TypeCheck failed: expected bool, found Option<bool>"
    );
    assert_eq!(items[0].provenance, "system");
    assert_eq!(
        items[1].provenance, "model:reviewer",
        "a review carries the model's words"
    );
    assert_eq!(
        items[0].files,
        vec![MemoryFile {
            path: "src/auth.rs".into(),
            hash: Some("h-now".into())
        }]
    );
    assert_eq!(items[0].memory_version, MEMORY_VERSION);
}

#[test]
fn a_merged_task_teaches_a_decision_verified_only_when_verified() {
    for (checks, status) in [
        (
            vec![ValidationResult::passed("Tests", true)],
            MemoryStatus::Verified,
        ),
        (
            vec![ValidationResult::skipped("Tests", true, "no cargo")],
            MemoryStatus::Unverified,
        ),
    ] {
        let mut record =
            TaskRecord::new(task(TaskState::Merged)).with_committed(vec![CommittedFile {
                path: "src/auth.rs".into(),
                hash: Some("h-after".into()),
            }]);
        record.checks = checks;

        let items = items_from(&record, hash);

        assert_eq!(items.len(), 1);
        assert_eq!(items[0].kind, MemoryKind::Decision);
        assert_eq!(items[0].status, status);
        assert!(
            items[0].statement.ends_with("tighten token checks"),
            "{}",
            items[0].statement
        );
        assert_eq!(
            items[0].files[0].hash.as_deref(),
            Some("h-after"),
            "the committed hash"
        );
    }
}

#[test]
fn an_unresolved_plan_item_is_an_unknown_and_a_running_task_teaches_nothing() {
    let mut record = TaskRecord::new(task(TaskState::Failed));
    record.plan = Some(StoredPlan {
        mode: "small-multi-agent".into(),
        runs_as: "coordinator".into(),
        steps: Vec::new(),
        after: Vec::new(),
        reasons: Vec::new(),
        unresolved: vec!["coupling of the targets is unknown".into()],
        complexity: None,
        routed: None,
    });
    let items = items_from(&record, hash);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].kind, MemoryKind::Unknown);
    assert_eq!(
        items[0].statement,
        "unresolved: coupling of the targets is unknown"
    );

    assert!(items_from(&TaskRecord::new(task(TaskState::Running)), hash).is_empty());
}

#[test]
fn a_later_decision_on_the_same_files_supersedes_earlier_items() {
    let mut failed = TaskRecord::new(task(TaskState::Failed));
    failed.checks = vec![ValidationResult::failed("TypeCheck", true, "boom")];
    let mut earlier = items_from(&failed, hash);
    let mut other = earlier[0].clone();
    other.files = vec![MemoryFile {
        path: "src/other.rs".into(),
        hash: None,
    }];
    earlier.push(other);
    let mut merged = TaskRecord::new(task(TaskState::Merged)).with_committed(vec![CommittedFile {
        path: "src/auth.rs".into(),
        hash: Some("h".into()),
    }]);
    merged.checks = vec![ValidationResult::passed("Tests", true)];
    let added = items_from(&merged, hash);

    supersede(&mut earlier, &added);

    assert_eq!(earlier[0].status, MemoryStatus::Superseded);
    assert_eq!(
        earlier[1].status,
        MemoryStatus::Unverified,
        "other files are untouched"
    );
}
