use super::*;

fn found(id: &str, hash: &str, span: Option<(usize, usize)>) -> FoundEntity {
    FoundEntity {
        id: id.into(),
        kind: if span.is_some() {
            EntityKind::RustSymbol
        } else {
            EntityKind::File
        },
        span,
        hash: hash.into(),
    }
}

#[test]
fn a_changed_block_takes_the_new_version_and_an_unchanged_one_keeps_its_own() {
    let mut table = EntityTable::default();
    let first = advance(
        &mut table,
        "src/lib.rs",
        vec![
            found("file:src/lib.rs", "f1", None),
            found("rust:src/lib.rs::add#function", "a1", Some((1, 1))),
            found("rust:src/lib.rs::sub#function", "s1", Some((3, 3))),
        ],
        1,
    );
    assert_eq!(first.len(), 3, "every entity is new at v1");

    let second = advance(
        &mut table,
        "src/lib.rs",
        vec![
            found("file:src/lib.rs", "f2", None),
            found("rust:src/lib.rs::add#function", "a2", Some((2, 2))),
            found("rust:src/lib.rs::sub#function", "s1", Some((5, 5))),
        ],
        2,
    );

    assert_eq!(second, ["file:src/lib.rs", "rust:src/lib.rs::add#function"]);
    let sub = &table.entities["rust:src/lib.rs::sub#function"];
    assert_eq!(
        (sub.version, sub.span),
        (1, Some((5, 5))),
        "moved, not changed"
    );
    assert_eq!(table.entities["rust:src/lib.rs::add#function"].version, 2);
}

#[test]
fn a_renamed_definition_is_a_new_entity_and_the_old_one_vanishes() {
    let mut table = EntityTable::default();
    advance(
        &mut table,
        "src/lib.rs",
        vec![found("rust:src/lib.rs::add#function", "a", Some((1, 1)))],
        1,
    );
    advance(
        &mut table,
        "src/other.rs",
        vec![found("file:src/other.rs", "o", None)],
        1,
    );

    let changed = advance(
        &mut table,
        "src/lib.rs",
        vec![found("rust:src/lib.rs::plus#function", "a", Some((1, 1)))],
        2,
    );

    assert_eq!(
        changed,
        [
            "rust:src/lib.rs::add#function",
            "rust:src/lib.rs::plus#function"
        ]
    );
    assert!(!table.entities.contains_key("rust:src/lib.rs::add#function"));
    assert!(
        table.entities.contains_key("file:src/other.rs"),
        "other files are untouched"
    );
}

mod evidence {
    use chrono::Utc;
    use koteli_shared::id::TaskId;
    use koteli_shared::task::{Task, TaskState};

    use super::super::*;
    use crate::execution::TaskRecord;
    use crate::runtime::{AttemptOutcome, AttemptTiming, TaskTiming};
    use crate::snapshot_pins::CommittedFile;
    use crate::validation::ValidationResult;

    fn task(state: TaskState) -> Task {
        Task {
            id: TaskId::new(),
            description: "d".into(),
            kind: "implement".into(),
            state,
            priority: 0,
            dependencies: Vec::new(),
            owner: None,
            context_refs: Vec::new(),
            budget: Default::default(),
            created_at: Utc::now(),
            deadline: None,
            agent_profile: None,
            model: None,
            model_profile: None,
            tool_permissions: Default::default(),
            retry_feedback: Vec::new(),
            brief: Default::default(),
            session: None,
            parent: None,
            resumes: None,
        }
    }

    fn attempts(checks: Vec<Vec<ValidationResult>>) -> TaskTiming {
        TaskTiming {
            attempts: checks
                .into_iter()
                .map(|checks| AttemptTiming {
                    agent: None,
                    human_wait: std::time::Duration::ZERO,
                    workflow: None,
                    checks,
                    outcome: AttemptOutcome::Retried,
                    change_checks: None,
                    usage: None,
                    stale: Vec::new(),
                    chat_stale: Vec::new(),
                    world_version: None,
                    assumptions: Vec::new(),
                    steers: Vec::new(),
                    questions: Vec::new(),
                })
                .collect(),
            ..TaskTiming::default()
        }
    }

    fn version(number: u64, files: &[&str], session: Option<&str>) -> WorldVersion {
        WorldVersion {
            format: WORLD_FORMAT_VERSION,
            world_version: number,
            at: Utc::now() - chrono::Duration::seconds(10 - number as i64),
            commit: format!("c{number}"),
            session: session.map(str::to_owned),
            files: files.iter().map(|file| (*file).to_owned()).collect(),
            entities: vec![format!("file:{}", files[0])],
        }
    }

    #[test]
    fn a_retried_merged_task_gives_its_checks_its_commit_and_every_edge_kind() {
        let mut record =
            TaskRecord::new(task(TaskState::Merged)).with_committed(vec![CommittedFile {
                path: "src/lib.rs".into(),
                hash: Some("h".into()),
            }]);
        record.timing = Some(attempts(vec![
            vec![ValidationResult::failed(
                "Tests",
                true,
                "add_works\n left: 4",
            )],
            vec![
                ValidationResult::passed("Tests", true),
                ValidationResult::skipped("Lint", false, "no clippy"),
                ValidationResult::failed("Review", false, "criterion unmet"),
            ],
        ]));
        let made = version(3, &["src/lib.rs"], None);

        let (evidence, edges) = evidence_from(&record, &["file:src/lib.rs".into()], 3, Some(&made));

        let shown: Vec<(EvidenceKind, EvidenceOutcome, &str, usize)> = evidence
            .iter()
            .map(|item| {
                (
                    item.kind,
                    item.outcome,
                    item.statement.as_str(),
                    item.attempt,
                )
            })
            .collect();
        assert_eq!(
            shown,
            [
                (
                    EvidenceKind::Check,
                    EvidenceOutcome::Failed,
                    "Tests: add_works | left: 4",
                    1
                ),
                (EvidenceKind::Check, EvidenceOutcome::Passed, "Tests", 2),
                (
                    EvidenceKind::Check,
                    EvidenceOutcome::Skipped,
                    "Lint: no clippy",
                    2
                ),
                (
                    EvidenceKind::Review,
                    EvidenceOutcome::Failed,
                    "Review: criterion unmet",
                    2
                ),
                (
                    EvidenceKind::Commit,
                    EvidenceOutcome::Passed,
                    "committed src/lib.rs",
                    0
                ),
            ]
        );
        assert_eq!(evidence[3].provenance, "model:reviewer");
        let id = record.task.id;
        let kinds: Vec<(String, CausalKind, String)> = edges
            .iter()
            .map(|edge| (edge.from.clone(), edge.kind, edge.to.clone()))
            .collect();
        assert_eq!(
            kinds,
            [
                (
                    format!("attempt:{id}/2"),
                    CausalKind::TriggeredBy,
                    format!("evidence:{id}-e1")
                ),
                (
                    format!("task:{id}"),
                    CausalKind::VerifiedBy,
                    format!("evidence:{id}-e2")
                ),
                (
                    "world:3".to_owned(),
                    CausalKind::CausedBy,
                    format!("task:{id}")
                ),
            ]
        );
    }

    #[test]
    fn a_failed_or_sub_task_has_no_commit_and_a_running_one_gives_nothing() {
        let mut failed = TaskRecord::new(task(TaskState::Failed));
        failed.checks = vec![ValidationResult::failed("Tests", true, "boom")];
        let (evidence, edges) = evidence_from(&failed, &[], 1, None);
        assert_eq!(evidence.len(), 1);
        assert!(edges.is_empty(), "no retry, no merge");

        let mut child = task(TaskState::Merged);
        child.parent = Some(TaskId::new());
        let mut merged_child = TaskRecord::new(child);
        merged_child.checks = vec![ValidationResult::passed("Tests", true)];
        let (evidence, edges) = evidence_from(&merged_child, &[], 1, None);
        assert!(
            evidence
                .iter()
                .all(|item| item.kind != EvidenceKind::Commit)
        );
        assert!(edges.is_empty());

        assert_eq!(
            evidence_from(&TaskRecord::new(task(TaskState::Running)), &[], 1, None).0,
            []
        );
    }

    #[test]
    fn a_task_is_matched_to_the_newest_unclaimed_task_version_of_its_files() {
        let versions = vec![
            version(1, &["src/lib.rs"], None),
            version(2, &["src/lib.rs"], None),
            version(3, &["src/lib.rs"], Some("chat-1")),
            version(4, &["src/other.rs"], None),
        ];
        let files = vec!["src/lib.rs".to_owned()];
        let now = Utc::now();

        assert_eq!(
            version_of_commit(&versions, &files, now, &[])
                .unwrap()
                .world_version,
            2
        );
        assert_eq!(
            version_of_commit(&versions, &files, now, &[2])
                .unwrap()
                .world_version,
            1
        );
        assert!(version_of_commit(&versions, &files, now, &[1, 2]).is_none());
        assert!(
            version_of_commit(&versions, &files, now - chrono::Duration::hours(1), &[]).is_none(),
            "not before the record"
        );
    }
}
#[test]
fn a_rename_or_move_is_a_block_equal_but_for_its_name_and_nothing_else_is() {
    use super::{EntityKind, EntityRecord, EntityTable, renames, short_name};
    use crate::repository::content_hash;
    use std::collections::BTreeMap;
    let record = |kind, path: &str, block: &str| EntityRecord {
        kind,
        path: path.into(),
        span: None,
        hash: content_hash(block.as_bytes()),
        version: 1,
    };
    let table = |entries: &[(&str, EntityRecord)]| EntityTable {
        format: 1,
        entities: entries
            .iter()
            .map(|(id, record)| ((*id).to_owned(), record.clone()))
            .collect(),
    };
    let rust = EntityKind::RustSymbol;
    let helper = "pub fn helper(n: u32) -> u32 {\n    if n == 0 { 0 } else { helper(n - 1) + helper_x() }\n}";
    let before = table(&[
        (
            "rust:src/a.rs::helper#function",
            record(rust, "src/a.rs", helper),
        ),
        (
            "rust:src/a.rs::moved#function",
            record(rust, "src/a.rs", "fn moved() {}"),
        ),
        (
            "rust:src/a.rs::edited#function",
            record(rust, "src/a.rs", "fn edited() { 1 }"),
        ),
        (
            "file:docs/old.md",
            record(EntityKind::File, "docs/old.md", "# Doc\n"),
        ),
    ]);
    // `helper` renamed to `assist` (recursive calls too, not `helper_x`);
    // `moved` moved to b.rs unchanged; `edited` renamed and its body changed;
    // `docs/old.md` moved unchanged.
    let assist = "pub fn assist(n: u32) -> u32 {\n    if n == 0 { 0 } else { assist(n - 1) + helper_x() }\n}";
    let after = table(&[
        (
            "rust:src/a.rs::assist#function",
            record(rust, "src/a.rs", assist),
        ),
        (
            "rust:src/b.rs::moved#function",
            record(rust, "src/b.rs", "fn moved() {}"),
        ),
        (
            "rust:src/a.rs::changed#function",
            record(rust, "src/a.rs", "fn changed() { 2 }"),
        ),
        (
            "file:docs/new.md",
            record(EntityKind::File, "docs/new.md", "# Doc\n"),
        ),
    ]);
    let blocks: BTreeMap<String, String> = [
        ("rust:src/a.rs::assist#function", assist),
        ("rust:src/b.rs::moved#function", "fn moved() {}"),
        ("rust:src/a.rs::changed#function", "fn changed() { 2 }"),
    ]
    .into_iter()
    .map(|(id, block)| (id.to_owned(), block.to_owned()))
    .collect();

    assert_eq!(
        renames(&before, &after, &blocks),
        [
            ("file:docs/old.md".to_owned(), "file:docs/new.md".to_owned()),
            (
                "rust:src/a.rs::helper#function".to_owned(),
                "rust:src/a.rs::assist#function".to_owned()
            ),
            (
                "rust:src/a.rs::moved#function".to_owned(),
                "rust:src/b.rs::moved#function".to_owned()
            ),
        ]
    );

    // Two copies of one body: neither is told from the other.
    let tie_after = table(&[
        (
            "rust:src/b.rs::moved#function",
            record(rust, "src/b.rs", "fn moved() {}"),
        ),
        (
            "rust:src/c.rs::moved#function",
            record(rust, "src/c.rs", "fn moved() {}"),
        ),
    ]);
    let tie_blocks: BTreeMap<String, String> = [
        ("rust:src/b.rs::moved#function", "fn moved() {}"),
        ("rust:src/c.rs::moved#function", "fn moved() {}"),
    ]
    .into_iter()
    .map(|(id, block)| (id.to_owned(), block.to_owned()))
    .collect();
    assert!(renames(&before, &tie_after, &tie_blocks).is_empty());

    // A different kind never continues another.
    let other_kind = table(&[(
        "rust:src/b.rs::moved#struct",
        record(rust, "src/b.rs", "fn moved() {}"),
    )]);
    let other_blocks: BTreeMap<String, String> = [(
        "rust:src/b.rs::moved#struct".to_owned(),
        "fn moved() {}".to_owned(),
    )]
    .into();
    assert!(renames(&before, &other_kind, &other_blocks).is_empty());

    assert_eq!(
        short_name("rust:src/a.rs::Owner::fmt#method~2"),
        Some("fmt")
    );
    assert_eq!(short_name("file:src/a.rs"), None);
}

#[test]
fn a_change_no_task_made_is_kept_with_its_source_and_no_task() {
    use super::{EvidenceOutcome, WorldVersion, change_evidence};
    let version = |session: Option<&str>, commit: &str| WorldVersion {
        format: 1,
        world_version: 4,
        at: chrono::Utc::now(),
        commit: commit.into(),
        session: session.map(Into::into),
        files: vec!["src/a.rs".into()],
        entities: vec!["rust:src/a.rs::f#function".into()],
    };
    let chat = change_evidence(&version(Some("chat-1"), "c4"));
    assert_eq!(chat.id, "v4-change");
    assert_eq!(chat.source.as_deref(), Some("chat:chat-1"));
    assert_eq!(chat.outcome, EvidenceOutcome::Passed);
    assert_eq!(chat.about, ["rust:src/a.rs::f#function"]);
    let outside = change_evidence(&version(None, "outside"));
    assert_eq!(outside.source.as_deref(), Some("outside"));
    assert_eq!(outside.outcome, EvidenceOutcome::Skipped);

    let json = serde_json::to_value(&chat).unwrap();
    assert!(json.get("task").is_none(), "{json}");
    assert_eq!(json["source"], "chat:chat-1");
    let back: super::Evidence = serde_json::from_value(json).unwrap();
    assert_eq!(back, chat);
    // A task's item reads as before, with no source.
    let mut task_item = chat.clone();
    task_item.task = Some(koteli_shared::id::TaskId::new());
    task_item.source = None;
    let json = serde_json::to_value(&task_item).unwrap();
    assert!(json.get("source").is_none(), "{json}");
    assert!(json["task"].is_string(), "{json}");
}

#[test]
fn a_chat_turns_kept_checks_are_items_about_the_entities_of_the_files_they_ran_on() {
    use super::{EvidenceKind, EvidenceOutcome, WorldVersion, chat_check_evidence};
    use crate::turn_checks::KeptCheck;
    let version = |session: Option<&str>| WorldVersion {
        format: 1,
        world_version: 7,
        at: chrono::Utc::now(),
        commit: "c7".into(),
        session: session.map(Into::into),
        files: vec!["src/a.rs".into(), "src/b.rs".into()],
        entities: vec![
            "file:src/a.rs".into(),
            "rust:src/a.rs::helper#function".into(),
            "rust:src/ab.rs::other#function".into(),
            "rust:src/b.rs::g#function".into(),
        ],
    };
    let kept = |exit_code: i32, files: &[&str]| KeptCheck {
        check: "Tests".into(),
        command: "cargo test --quiet".into(),
        exit_code,
        files: files.iter().map(|file| (*file).to_owned()).collect(),
    };
    let items = chat_check_evidence(
        &version(Some("chat-1")),
        &[
            kept(0, &["src/a.rs"]),
            kept(101, &["src/b.rs"]),
            kept(0, &["src/c.rs"]),
        ],
    );
    assert_eq!(items.len(), 2, "{items:?}");
    assert_eq!(items[0].id, "v7-check-1");
    assert_eq!(items[0].kind, EvidenceKind::Check);
    assert_eq!(items[0].outcome, EvidenceOutcome::Passed);
    assert_eq!(items[0].provenance, "system");
    assert_eq!(items[0].source.as_deref(), Some("chat:chat-1"));
    assert_eq!(items[0].task, None);
    assert_eq!(
        items[0].about,
        ["file:src/a.rs", "rust:src/a.rs::helper#function"]
    );
    assert_eq!(
        items[0].statement,
        "Tests passed (chat chat-1): cargo test --quiet"
    );
    assert_eq!(items[1].id, "v7-check-2");
    assert_eq!(items[1].outcome, EvidenceOutcome::Failed);
    assert_eq!(
        items[1].statement,
        "Tests failed (exit code 101) (chat chat-1): cargo test --quiet"
    );
    assert!(chat_check_evidence(&version(None), &[kept(0, &["src/a.rs"])]).is_empty());
}
