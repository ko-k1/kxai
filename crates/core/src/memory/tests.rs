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
        model: None,
        model_profile: None,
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

fn listed(
    kind: MemoryKind,
    status: MemoryStatus,
    path: &str,
    hash: &str,
    minute: i64,
) -> MemoryItem {
    MemoryItem {
        memory_version: MEMORY_VERSION,
        id: format!("i-{minute}"),
        kind,
        status,
        statement: format!("{kind:?} {minute}"),
        provenance: "system".into(),
        files: vec![MemoryFile {
            path: path.into(),
            hash: Some(hash.into()),
        }],
        task: TaskId::new(),
        recorded_at: Utc::now() - chrono::Duration::minutes(minute),
        entities: Vec::new(),
    }
}

#[test]
fn a_worker_is_told_live_items_on_its_files_failures_first() {
    use std::collections::HashMap;
    // newest first, as a store lists them
    let items = vec![
        listed(
            MemoryKind::Decision,
            MemoryStatus::Verified,
            "src/a.rs",
            "h",
            1,
        ),
        listed(
            MemoryKind::Failure,
            MemoryStatus::Unverified,
            "src/b.rs",
            "h",
            2,
        ),
        listed(
            MemoryKind::Failure,
            MemoryStatus::Superseded,
            "src/a.rs",
            "h",
            3,
        ),
        listed(
            MemoryKind::Failure,
            MemoryStatus::Unverified,
            "src/a.rs",
            "old",
            4,
        ),
        listed(
            MemoryKind::Unknown,
            MemoryStatus::Unverified,
            "src/a.rs",
            "h",
            5,
        ),
        listed(
            MemoryKind::Failure,
            MemoryStatus::Unverified,
            "src/a.rs",
            "h",
            6,
        ),
        listed(
            MemoryKind::Failure,
            MemoryStatus::Unverified,
            "src/elsewhere.rs",
            "h",
            7,
        ),
    ];
    let now: HashMap<String, Option<String>> = [
        ("src/a.rs".to_owned(), Some("h".to_owned())),
        ("src/b.rs".to_owned(), Some("h".to_owned())),
    ]
    .into();
    let files = vec!["src/a.rs".to_owned(), "src/b.rs".to_owned()];

    let kept: Vec<&str> = relevant(&items, &files, &[], &now)
        .iter()
        .map(|item| item.id.as_str())
        .collect();

    assert_eq!(
        kept,
        ["i-2", "i-6", "i-5", "i-1"],
        "superseded, stale, and other files are left out"
    );
    assert!(relevant(&items, &["src/none.rs".to_owned()], &[], &now).is_empty());
}

#[test]
fn the_block_is_bounded_and_absent_when_nothing_is_relevant() {
    let many: Vec<MemoryItem> = (0..20)
        .map(|minute| {
            listed(
                MemoryKind::Failure,
                MemoryStatus::Unverified,
                "src/a.rs",
                "h",
                minute,
            )
        })
        .collect();
    let now = [("src/a.rs".to_owned(), Some("h".to_owned()))].into();
    let kept = relevant(&many, &["src/a.rs".to_owned()], &[], &now);
    assert_eq!(kept.len(), MEMORY_CONTEXT_ITEMS);

    let block = render(&kept).unwrap();
    assert!(block.starts_with(MEMORY_PREAMBLE));
    assert_eq!(block.lines().count(), 1 + MEMORY_CONTEXT_ITEMS);
    assert!(block.contains("[failure · unverified · "), "{block}");

    let mut long = many[0].clone();
    long.statement = "x".repeat(900);
    let longs = [long.clone(), long.clone(), long.clone()];
    let refs: Vec<&MemoryItem> = longs.iter().collect();
    let block = render(&refs).unwrap();
    assert!(
        block.len() - MEMORY_PREAMBLE.len() <= MEMORY_CONTEXT_BYTES + 1,
        "{}",
        block.len()
    );
    assert_eq!(render(&[]), None);
}

#[test]
fn a_multi_line_check_message_becomes_one_bounded_line() {
    let mut record = TaskRecord::new(task(TaskState::Failed));
    record.checks = vec![ValidationResult::failed(
        "Tests",
        true,
        format!(
            "---- t stdout ----\n\n  left: 4\n right: 5\n{}",
            "y".repeat(600)
        ),
    )];
    let statement = &items_from(&record, hash)[0].statement;
    assert!(
        statement.starts_with("Tests failed: ---- t stdout ---- | left: 4 | right: 5 | y"),
        "{statement}"
    );
    assert!(!statement.contains('\n'));
    assert!(statement.chars().count() <= 400 + "Tests failed: ".len());
}

#[test]
fn attempts_that_failed_alike_but_on_other_threads_are_one_failure() {
    let mut record = TaskRecord::new(task(TaskState::Failed));
    let failure = |thread: u32| {
        ValidationResult::failed(
            "Tests",
            true,
            format!(
                "---- t stdout ----\nthread 't' ({thread}) panicked at src/lib.rs:6:22:\n left: 4"
            ),
        )
    };
    record.checks = vec![failure(263544), failure(263486)];

    let items = items_from(&record, hash);

    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(
        items[0].statement,
        "Tests failed: ---- t stdout ---- | thread 't' panicked at src/lib.rs:6:22: | left: 4"
    );
}

#[test]
fn a_decision_over_more_files_supersedes_an_item_on_some_of_them_only() {
    let item = |paths: &[&str], minute: i64| {
        let mut item = listed(
            MemoryKind::Failure,
            MemoryStatus::Unverified,
            "x",
            "h",
            minute,
        );
        item.files = paths
            .iter()
            .map(|path| MemoryFile {
                path: (*path).into(),
                hash: None,
            })
            .collect();
        item
    };
    let mut decision = item(&["src/a.rs", "src/b.rs"], 0);
    decision.kind = MemoryKind::Decision;
    let mut existing = vec![
        item(&["src/a.rs"], 5),
        item(&["src/a.rs", "src/c.rs"], 5),
        item(&[], 5),
        item(&["src/a.rs"], -5),
    ];

    supersede(&mut existing, &[decision]);

    let statuses: Vec<MemoryStatus> = existing.iter().map(|item| item.status).collect();
    assert_eq!(
        statuses,
        [
            MemoryStatus::Superseded,
            MemoryStatus::Unverified,
            MemoryStatus::Unverified,
            MemoryStatus::Unverified
        ],
        "only an earlier item whose files the decision covers"
    );
}

#[test]
fn a_merged_sub_task_teaches_no_decision_of_its_own_but_its_failures() {
    let mut child = task(TaskState::Merged);
    child.parent = Some(TaskId::new());
    let mut record = TaskRecord::new(child);
    record.checks = vec![
        ValidationResult::passed("Tests", true),
        ValidationResult::failed("Lint", false, "unused import"),
    ];

    let items = items_from(&record, hash);

    let kinds: Vec<MemoryKind> = items.iter().map(|item| item.kind).collect();
    assert_eq!(kinds, [MemoryKind::Failure]);
}

#[test]
fn an_item_about_a_definition_a_task_uses_is_told_whatever_its_file() {
    let mut about_add = listed(
        MemoryKind::Failure,
        MemoryStatus::Unverified,
        "src/math.rs",
        "h",
        1,
    );
    about_add.entities = vec!["rust:src/math.rs::add#function".into()];
    let other = listed(
        MemoryKind::Failure,
        MemoryStatus::Unverified,
        "src/math.rs",
        "h",
        2,
    );
    let items = vec![about_add, other];
    let now = [("src/math.rs".to_owned(), Some("h".to_owned()))].into();

    let kept = relevant(
        &items,
        &["src/app.rs".to_owned()],
        &["rust:src/math.rs::add#function".to_owned()],
        &now,
    );

    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].id, "i-1");
}

#[test]
fn source_locations_are_read_from_compiler_and_panic_lines() {
    let message = "error[E0308]: mismatched types\n  --> src/math.rs:12:5\nthread 't' panicked at \
                   crates/x/src/lib.rs:6:22:\nsee docs/a.md:3 and src/a.rs:abc --> src/math.rs:12:9";
    assert_eq!(
        source_locations(message),
        [
            ("src/math.rs".to_owned(), 12),
            ("crates/x/src/lib.rs".to_owned(), 6)
        ]
    );
}

#[test]
fn an_item_recorded_before_entities_existed_still_reads() {
    let item = listed(
        MemoryKind::Failure,
        MemoryStatus::Unverified,
        "src/a.rs",
        "h",
        1,
    );
    let line = serde_json::to_string(&item).unwrap();
    assert!(
        !line.contains("entities"),
        "an item without them is written as before"
    );
    let read: MemoryItem = serde_json::from_str(&line).unwrap();
    assert!(read.entities.is_empty());
}

#[test]
fn a_compiler_message_s_gutter_lines_are_left_out() {
    let mut record = TaskRecord::new(task(TaskState::Failed));
    record.checks = vec![ValidationResult::failed(
        "TypeCheck",
        true,
        "error[E0308]: mismatched types\n --> src/math.rs:2:5\n  |\n2 |     \"x\"\n  |     ^^^ expected `i32`\n  |     ---",
    )];
    assert_eq!(
        items_from(&record, hash)[0].statement,
        "TypeCheck failed: error[E0308]: mismatched types | --> src/math.rs:2:5 | 2 |     \"x\" | ^^^ expected `i32`"
    );
}
