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
