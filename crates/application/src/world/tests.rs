use std::collections::BTreeMap;

use koteli_infrastructure::repository::InMemoryRepository;
use koteli_infrastructure::world_store::FileWorldStore;

use super::*;

const SOURCE: &str = "pub fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n\npub struct Point;\n\nimpl std::fmt::Display for Point {\n    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { Ok(()) }\n}\n\nimpl std::fmt::Debug for Point {\n    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { Ok(()) }\n}\n\nmod inner {\n    pub fn deep() {}\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn add_works() {}\n}\n";

#[test]
fn a_rust_file_has_its_file_entity_and_one_per_non_test_definition() {
    let found: BTreeMap<String, Option<(usize, usize)>> =
        entities_of("src/lib.rs", SOURCE.as_bytes())
            .into_iter()
            .map(|entity| (entity.id, entity.span))
            .collect();

    assert_eq!(
        found.keys().map(String::as_str).collect::<Vec<_>>(),
        [
            "file:src/lib.rs",
            "rust:src/lib.rs::Point#struct",
            "rust:src/lib.rs::Point::fmt#method",
            "rust:src/lib.rs::Point::fmt#method~2",
            "rust:src/lib.rs::add#function",
            "rust:src/lib.rs::inner#module",
            "rust:src/lib.rs::inner::deep#function",
        ],
        "test code is left out"
    );
    assert_eq!(found["rust:src/lib.rs::add#function"], Some((1, 3)));
    assert_eq!(
        entities_of("docs/a.md", b"# a").len(),
        1,
        "other languages: the file only"
    );
}

struct World {
    _home: tempfile::TempDir,
    service: WorldService,
    repository: Arc<InMemoryRepository>,
}

fn world() -> World {
    let home = tempfile::tempdir().unwrap();
    let repository = Arc::new(InMemoryRepository::new());
    let store = Arc::new(FileWorldStore::new(home.path().join("runtime")));
    let service = WorldService::new(store.clone(), store, repository.clone());
    World {
        _home: home,
        service,
        repository,
    }
}

async fn commit(world: &World, path: &str, content: &str) -> u64 {
    world
        .repository
        .write_file(Path::new(path), content.as_bytes())
        .await
        .unwrap();
    world
        .service
        .advance(
            CommitId::new(),
            vec![CommittedFile {
                path: path.into(),
                hash: Some(content_hash(content.as_bytes())),
            }],
            None,
        )
        .await
        .unwrap()
}

#[tokio::test]
async fn each_commit_advances_the_world_and_only_changed_blocks_take_its_version() {
    let world = world();
    let before = world.service.status().await.unwrap();
    assert_eq!((before.world_version, before.entities_tracked), (0, 0));

    assert_eq!(
        commit(&world, "src/lib.rs", "pub fn add() {}\npub fn sub() {}\n").await,
        1
    );
    assert_eq!(
        commit(
            &world,
            "src/lib.rs",
            "pub fn add() { 1; }\npub fn sub() {}\n"
        )
        .await,
        2
    );

    let status = world.service.status().await.unwrap();
    assert_eq!(status.world_version, 2);
    assert_eq!(status.entities_tracked, 3);
    assert_eq!(
        status.latest[0].entities,
        ["file:src/lib.rs", "rust:src/lib.rs::add#function"]
    );
    let entities = world.service.entity("src/lib.rs").await.unwrap().entities;
    let versions: Vec<(String, u64, bool)> = entities
        .into_iter()
        .map(|entity| (entity.id, entity.version, entity.changed))
        .collect();
    assert_eq!(
        versions,
        [
            ("file:src/lib.rs".to_owned(), 2, false),
            ("rust:src/lib.rs::add#function".to_owned(), 2, false),
            ("rust:src/lib.rs::sub#function".to_owned(), 1, false),
        ]
    );
}

/// F18: the first commit of a file koteli never saw takes only what it
/// changed; definitions already there stay at version 0, with no maker.
#[tokio::test]
async fn a_first_commit_takes_only_the_definitions_it_changed() {
    let world = world();
    let existing = "pub fn helper(x: u32) -> u32 { x + 1 }\n";
    world
        .service
        .before_commit(&[("src/util.rs".into(), Some(Arc::from(existing.as_bytes())))])
        .await;

    let version = commit(
        &world,
        "src/util.rs",
        &format!("{existing}pub fn sub(a: u32, b: u32) -> u32 {{ a - b }}\n"),
    )
    .await;

    let status = world.service.status().await.unwrap();
    assert_eq!(
        status.latest[0].entities,
        ["file:src/util.rs", "rust:src/util.rs::sub#function"],
        "the commit changed the file and added sub, nothing more"
    );
    let versions: Vec<(String, u64)> = world
        .service
        .entity("src/util.rs")
        .await
        .unwrap()
        .entities
        .into_iter()
        .map(|entity| (entity.id, entity.version))
        .collect();
    assert_eq!(
        versions,
        [
            ("file:src/util.rs".to_owned(), version),
            ("rust:src/util.rs::helper#function".to_owned(), 0),
            ("rust:src/util.rs::sub#function".to_owned(), version),
        ]
    );
}

#[tokio::test]
async fn an_edit_not_committed_through_koteli_reads_changed_and_an_id_narrows_the_view() {
    let world = world();
    commit(&world, "src/lib.rs", "pub fn add() {}\n").await;
    world
        .repository
        .write_file(
            Path::new("src/lib.rs"),
            b"pub fn add() { 2; }\npub fn new_one() {}\n",
        )
        .await
        .unwrap();

    let view = world
        .service
        .entity("rust:src/lib.rs::add#function")
        .await
        .unwrap();
    assert_eq!(view.path, "src/lib.rs");
    assert_eq!(view.entities.len(), 1);
    assert!(view.entities[0].changed);
    let all = world.service.entity("src/lib.rs").await.unwrap().entities;
    let new_one = all
        .iter()
        .find(|entity| entity.id.ends_with("new_one#function"))
        .unwrap();
    assert_eq!(
        (new_one.version, new_one.changed),
        (0, true),
        "new in a tracked file"
    );
    assert!(world.service.entity("src/missing.rs").await.is_err());
}

#[tokio::test]
async fn a_deleted_file_takes_its_entities_out_of_the_world() {
    let world = world();
    commit(&world, "src/gone.rs", "pub fn gone() {}\n").await;
    world
        .service
        .advance(
            CommitId::new(),
            vec![CommittedFile {
                path: "src/gone.rs".into(),
                hash: None,
            }],
            None,
        )
        .await
        .unwrap();

    let status = world.service.status().await.unwrap();
    assert_eq!(status.entities_tracked, 0);
    assert_eq!(
        status.latest[0].entities,
        ["file:src/gone.rs", "rust:src/gone.rs::gone#function"]
    );
}

fn merged_record(path: &str, checks: Vec<koteli_core::validation::ValidationResult>) -> TaskRecord {
    use koteli_shared::task::{ContextKind, ContextRef, Scope, Task, TaskState};
    let task = Task {
        id: TaskId::new(),
        description: "d".into(),
        kind: "implement".into(),
        state: TaskState::Merged,
        priority: 0,
        dependencies: Vec::new(),
        owner: None,
        context_refs: vec![ContextRef {
            kind: ContextKind::File,
            id: path.into(),
            scope: Scope::ReadWrite,
        }],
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
    };
    let mut record = TaskRecord::new(task).with_committed(vec![CommittedFile {
        path: path.into(),
        hash: Some("h".into()),
    }]);
    record.checks = checks;
    record
}

#[tokio::test]
async fn a_merged_task_s_evidence_and_edges_reach_its_file_s_entities() {
    use koteli_core::validation::ValidationResult;
    let world = world();
    commit(&world, "src/lib.rs", "pub fn add() {}\n").await;
    let record = merged_record("src/lib.rs", vec![ValidationResult::passed("Tests", true)]);

    world.service.record_outcome(&record).await.unwrap();
    world.service.record_outcome(&record).await.unwrap();
    world
        .service
        .record_supersessions(&[("m-decision".into(), "m-old".into())])
        .await
        .unwrap();

    let view = world.service.entity("src/lib.rs").await.unwrap();
    let evidence: Vec<(&str, &str, &str)> = view
        .evidence
        .iter()
        .map(|item| {
            (
                item.kind.as_str(),
                item.outcome.as_str(),
                item.statement.as_str(),
            )
        })
        .collect();
    assert_eq!(
        evidence,
        [
            ("commit", "passed", "committed src/lib.rs"),
            ("check", "passed", "Tests")
        ],
        "newest first, once each"
    );
    assert!(
        view.evidence[1]
            .about
            .contains(&"rust:src/lib.rs::add#function".to_owned())
    );
    let id = record.task.id;
    let edges: Vec<(String, &str, String)> = view
        .causal
        .iter()
        .map(|edge| (edge.from.clone(), edge.kind.as_str(), edge.to.clone()))
        .collect();
    assert_eq!(
        edges,
        [
            (
                format!("task:{id}"),
                "verified_by",
                format!("evidence:{id}-e1")
            ),
            ("world:1".to_owned(), "caused_by", format!("task:{id}")),
        ]
    );
    let all = world.service.evidence.edges().await.unwrap();
    assert!(all.iter().any(|edge| edge.kind == CausalKind::Supersedes
        && edge.from == "memory:m-decision"
        && edge.to == "memory:m-old"));
}

#[tokio::test]
async fn a_second_task_on_the_same_files_claims_its_own_version() {
    use koteli_core::validation::ValidationResult;
    let world = world();
    // WHY both commits first: task A's record is saved after task B's
    // commit, so only claiming keeps A off B's version.
    commit(&world, "src/lib.rs", "pub fn add() {}\n").await;
    commit(&world, "src/lib.rs", "pub fn add() { 1; }\n").await;
    let second = merged_record("src/lib.rs", vec![ValidationResult::passed("Tests", true)]);
    world.service.record_outcome(&second).await.unwrap();
    let first = merged_record("src/lib.rs", vec![ValidationResult::passed("Tests", true)]);
    world.service.record_outcome(&first).await.unwrap();

    let edges = world.service.evidence.edges().await.unwrap();
    let caused: Vec<(String, String)> = edges
        .into_iter()
        .filter(|edge| edge.kind == CausalKind::CausedBy)
        .map(|edge| (edge.from, edge.to))
        .collect();
    assert_eq!(
        caused,
        [
            ("world:2".to_owned(), format!("task:{}", second.task.id)),
            ("world:1".to_owned(), format!("task:{}", first.task.id)),
        ]
    );
}

mod conflicts {
    use koteli_core::world::EntityConflicts;

    use super::*;

    const BASE: &str = "pub fn first() {}\n\npub fn second() {}\n";

    async fn conflicts(world: &World, ours: &str, current: &str) -> Vec<String> {
        world
            .service
            .conflicts(
                "src/lib.rs",
                BASE.as_bytes(),
                ours.as_bytes(),
                current.as_bytes(),
            )
            .await
    }

    #[tokio::test]
    async fn the_same_definition_changed_on_both_sides_conflicts_with_its_version() {
        let world = world();
        let now = "pub fn first() {}\n\npub fn second() { 2; }\n";
        commit(&world, "src/lib.rs", now).await;

        let found = conflicts(&world, "pub fn first() {}\n\npub fn second() { 1; }\n", now).await;

        assert_eq!(
            found,
            ["rust:src/lib.rs::second#function changed at world v1 since src/lib.rs was read"]
        );
        let outside = conflicts(
            &world,
            "pub fn first() {}\n\npub fn second() { 1; }\n",
            "pub fn first() {}\n\npub fn second() { 3; }\n",
        )
        .await;
        assert_eq!(
            outside,
            ["rust:src/lib.rs::second#function changed outside koteli since src/lib.rs was read"]
        );
    }

    #[tokio::test]
    async fn different_definitions_do_not_conflict_but_an_added_one_that_also_came_does() {
        let world = world();
        let none = conflicts(
            &world,
            "pub fn first() { 1; }\n\npub fn second() {}\n",
            "pub fn first() {}\n\npub fn second() { 2; }\n",
        )
        .await;
        assert!(none.is_empty(), "{none:?}");

        let added = conflicts(
            &world,
            "pub fn first() {}\n\npub fn second() {}\n\npub fn third() { 1; }\n",
            "pub fn first() {}\n\npub fn second() {}\n\npub fn third() { 2; }\n",
        )
        .await;
        assert_eq!(added.len(), 1, "{added:?}");
        assert!(added[0].starts_with("rust:src/lib.rs::third#function"));

        let docs = world.service.conflicts("docs/a.md", b"a", b"b", b"c").await;
        assert!(docs.is_empty(), "files themselves are not compared");
    }
}

#[tokio::test]
async fn the_clock_follows_commits_and_is_loaded_again_after_a_restart() {
    use koteli_core::world::WorldClock;
    let world = world();
    assert_eq!(world.service.version(), 0);
    commit(&world, "src/lib.rs", "pub fn a() {}\n").await;
    commit(&world, "src/lib.rs", "pub fn a() { 1; }\n").await;
    assert_eq!(world.service.version(), 2);

    let store = Arc::new(FileWorldStore::new(world._home.path().join("runtime")));
    let restarted = WorldService::new(store.clone(), store, world.repository.clone());
    assert_eq!(restarted.version(), 0, "before it is loaded");
    assert_eq!(restarted.load_version().await.unwrap(), 2);
    assert_eq!(restarted.version(), 2);
}

#[tokio::test]
async fn an_edit_made_outside_koteli_advances_the_world_with_only_what_it_changed() {
    let world = world();
    commit(&world, "src/lib.rs", "pub fn add() {}\npub fn sub() {}\n").await;
    let tracked_at = commit(&world, "src/other.rs", "pub fn mul() {}\n").await;
    // By hand: `add` changes, `sub` stays, `div` appears; `notes.md` was
    // never committed.
    for (path, content) in [
        (
            "src/lib.rs",
            "pub fn add() { let _ = 1; }\npub fn sub() {}\npub fn div() {}\n",
        ),
        ("notes.md", "# notes\n"),
    ] {
        world
            .repository
            .write_file(Path::new(path), content.as_bytes())
            .await
            .unwrap();
    }

    let observed = world
        .service
        .observe(&[
            "src/lib.rs".into(),
            "src/other.rs".into(),
            "notes.md".into(),
        ])
        .await
        .unwrap();

    assert_eq!(observed, Some(tracked_at + 1));
    let last = world.service.store.last().await.unwrap().unwrap();
    assert_eq!(last.commit, OUTSIDE_COMMIT);
    assert_eq!(last.session, None);
    assert_eq!(last.files, ["src/lib.rs"]);
    assert!(
        last.entities.iter().any(|id| id.contains("::add#")),
        "{:?}",
        last.entities
    );
    assert!(
        last.entities.iter().any(|id| id.contains("::div#")),
        "{:?}",
        last.entities
    );
    assert!(
        !last.entities.iter().any(|id| id.contains("::sub#")),
        "{:?}",
        last.entities
    );
    let table = world.service.store.entities().await.unwrap();
    assert!(
        table
            .entities
            .values()
            .all(|entity| entity.path != "notes.md"),
        "untracked stays untracked"
    );
    assert_eq!(
        world.service.observe_all().await.unwrap(),
        None,
        "nothing changed since"
    );
}

#[tokio::test]
async fn a_tracked_file_deleted_outside_koteli_takes_its_entities_with_it() {
    let home = tempfile::tempdir().unwrap();
    let store = Arc::new(FileWorldStore::new(home.path().join("runtime")));
    let repository = Arc::new(InMemoryRepository::new());
    let first = World {
        _home: home,
        service: WorldService::new(store.clone(), store.clone(), repository.clone()),
        repository,
    };
    commit(&first, "src/lib.rs", "pub fn add() {}\n").await;
    // The same world over a project where the file is gone.
    let gone = WorldService::new(store.clone(), store, Arc::new(InMemoryRepository::new()));

    let observed = gone.observe_all().await.unwrap();

    assert!(observed.is_some());
    let table = gone.store.entities().await.unwrap();
    assert!(
        table
            .entities
            .values()
            .all(|entity| entity.path != "src/lib.rs")
    );
}

#[test]
fn each_version_is_attributed_to_its_chat_turn_its_task_or_an_outside_edit() {
    let version = |n: u64, commit: &str, session: Option<&str>| WorldVersion {
        format: WORLD_FORMAT_VERSION,
        world_version: n,
        at: Utc::now(),
        commit: commit.into(),
        session: session.map(str::to_owned),
        files: Vec::new(),
        entities: Vec::new(),
    };
    let versions = vec![
        version(1, "c1", None),
        version(2, "c2", Some("chat-1")),
        version(3, OUTSIDE_COMMIT, None),
        version(4, "c4", None),
    ];
    let edges = vec![koteli_core::world::CausalEdge::new(
        "world:1".into(),
        koteli_core::world::CausalKind::CausedBy,
        "task:task-9".into(),
        Utc::now(),
    )];

    let by = changed_by(&versions, &edges);

    assert_eq!(by.get(&1).map(String::as_str), Some("task-9"));
    assert_eq!(by.get(&2).map(String::as_str), Some("chat chat-1"));
    assert_eq!(by.get(&3).map(String::as_str), Some("outside koteli"));
    assert_eq!(by.get(&4), None, "a commit with no edge is not attributed");
    assert_eq!(by.get(&0), None);
}

#[tokio::test]
async fn a_record_s_commit_id_names_its_own_version_where_the_files_would_name_another() {
    let world = world();
    commit(&world, "src/lib.rs", "pub fn a() {}\n").await;
    commit(&world, "src/lib.rs", "pub fn a() { 1; }\n").await;
    let versions = world.service.store.latest(usize::MAX).await.unwrap();
    let first = versions
        .iter()
        .find(|version| version.world_version == 1)
        .unwrap()
        .commit
        .clone();
    // The first task's record is saved after both commits: by files it
    // matches the newer version, by its commit id the one it made.
    let record = merged_record("src/lib.rs", Vec::new()).with_commit(Some(first));
    let id = record.task.id;

    world.service.record_outcome(&record).await.unwrap();

    let edges = world.service.evidence.edges().await.unwrap();
    let caused: Vec<(String, String)> = edges
        .iter()
        .filter(|edge| edge.kind == CausalKind::CausedBy)
        .map(|edge| (edge.from.clone(), edge.to.clone()))
        .collect();
    assert_eq!(caused, [("world:1".to_owned(), format!("task:{id}"))]);
}

#[tokio::test]
async fn a_task_s_changes_are_its_version_s_definitions_and_whether_they_moved_on() {
    use koteli_core::world::{CausalEdge, CausalKind};
    let world = world();
    commit(&world, "src/lib.rs", "pub fn add() {}\npub fn sub() {}\n").await;
    commit(
        &world,
        "src/lib.rs",
        "pub fn add() { 1; }\npub fn sub() {}\n",
    )
    .await;
    world
        .service
        .evidence
        .record_evidence(
            Vec::new(),
            vec![CausalEdge::new(
                "world:1".into(),
                CausalKind::CausedBy,
                "task:task-9".into(),
                Utc::now(),
            )],
        )
        .await
        .unwrap();

    let changes = world.service.changes_by_task().await.unwrap();

    let mut ours = changes["task-9"].clone();
    ours.sort_by(|a, b| a.entity.cmp(&b.entity));
    assert_eq!(ours.len(), 2, "{ours:?}");
    assert!(ours[0].entity.ends_with("::add#function"));
    assert_eq!(
        (ours[0].version, ours[0].now),
        (1, Some(2)),
        "add moved on at v2"
    );
    assert!(ours[1].entity.ends_with("::sub#function"));
    assert_eq!((ours[1].version, ours[1].now), (1, None), "sub did not");
}

#[tokio::test]
async fn a_renamed_definition_continues_its_old_id_in_the_entity_view_and_why() {
    let world = world();
    commit(
        &world,
        "src/util.rs",
        "pub fn helper() -> u32 {\n    1\n}\n",
    )
    .await;
    commit(
        &world,
        "src/util.rs",
        "pub fn assist() -> u32 {\n    1\n}\n",
    )
    .await;

    let edges = world.service.evidence.edges().await.unwrap();
    let renamed: Vec<(&str, &str)> = edges
        .iter()
        .filter(|edge| edge.kind == koteli_core::world::CausalKind::RenamedTo)
        .map(|edge| (edge.from.as_str(), edge.to.as_str()))
        .collect();
    assert_eq!(
        renamed,
        [(
            "entity:rust:src/util.rs::helper#function",
            "entity:rust:src/util.rs::assist#function"
        )]
    );

    let entity = world.service.entity("src/util.rs").await.unwrap();
    let assist = entity
        .entities
        .iter()
        .find(|summary| summary.id == "rust:src/util.rs::assist#function")
        .unwrap();
    assert_eq!(
        assist.renamed_from.as_deref(),
        Some("rust:src/util.rs::helper#function")
    );

    let why = world
        .service
        .why("src/util.rs::assist", Some(1), &Default::default())
        .await
        .unwrap();
    let shape: Vec<(String, Option<String>)> = why
        .nodes
        .iter()
        .map(|node| (node.id.clone(), node.via.clone()))
        .collect();
    assert_eq!(
        shape,
        [
            ("entity:src/util.rs::assist#function".to_owned(), None),
            (
                "entity:rust:src/util.rs::helper#function".to_owned(),
                Some("renamed_from".to_owned())
            ),
            ("world:2".to_owned(), Some("changed_in".to_owned())),
            ("world:1".to_owned(), Some("changed_in".to_owned())),
        ]
    );

    // A rename that also changes the body is a deletion and an addition.
    commit(&world, "src/util.rs", "pub fn other() -> u32 {\n    2\n}\n").await;
    let later = world.service.evidence.edges().await.unwrap();
    assert_eq!(
        later
            .iter()
            .filter(|edge| edge.kind == koteli_core::world::CausalKind::RenamedTo)
            .count(),
        1
    );
}

#[tokio::test]
async fn a_rename_chain_is_followed_forward_for_assumptions_and_back_for_memory() {
    use koteli_core::assumption::AssumptionWorld;
    let world = world();
    commit(
        &world,
        "src/util.rs",
        "pub fn helper() -> u32 {\n    1\n}\n",
    )
    .await;
    commit(
        &world,
        "src/util.rs",
        "pub fn assist() -> u32 {\n    1\n}\n",
    )
    .await;
    commit(&world, "src/util.rs", "pub fn aid() -> u32 {\n    1\n}\n").await;

    assert_eq!(
        world
            .service
            .renamed("rust:src/util.rs::helper#function")
            .await
            .as_deref(),
        Some("rust:src/util.rs::aid#function"),
        "followed to the newest name"
    );
    assert_eq!(
        world
            .service
            .renamed("rust:src/util.rs::aid#function")
            .await,
        None
    );
    let mut former = world
        .service
        .with_former(vec!["rust:src/util.rs::aid#function".into()])
        .await;
    former.sort();
    assert_eq!(
        former,
        [
            "rust:src/util.rs::aid#function",
            "rust:src/util.rs::assist#function",
            "rust:src/util.rs::helper#function",
        ]
    );
}

#[tokio::test]
async fn a_chat_turn_s_validation_run_is_a_check_the_views_read() {
    let world = world();
    commit(
        &world,
        "src/util.rs",
        "pub fn helper() -> u32 {\n    1\n}\n",
    )
    .await;
    let content = "pub fn helper() -> u32 {\n    2\n}\n";
    world
        .repository
        .write_file(Path::new("src/util.rs"), content.as_bytes())
        .await
        .unwrap();
    // The turn's commit, with its run of the project's tests on what it wrote.
    WorldObserver::committed(
        &world.service,
        CommitId::new(),
        vec![CommittedFile {
            path: "src/util.rs".into(),
            hash: Some(content_hash(content.as_bytes())),
        }],
        Some("chat-9".into()),
        vec![koteli_core::turn_checks::KeptCheck {
            check: "Tests".into(),
            command: "cargo test --quiet".into(),
            exit_code: 0,
            files: vec!["src/util.rs".into()],
        }],
    )
    .await;

    let evidence = world.service.evidence.evidence().await.unwrap();
    let check = evidence
        .iter()
        .find(|item| item.kind == koteli_core::world::EvidenceKind::Check)
        .expect("the turn's check item");
    assert_eq!(check.source.as_deref(), Some("chat:chat-9"));
    assert_eq!(check.world_version, 2);
    assert!(
        check
            .about
            .contains(&"rust:src/util.rs::helper#function".to_owned()),
        "{check:?}"
    );

    let table = world.service.store.entities().await.unwrap();
    let by = world.service.changed_by().await.unwrap();
    let facts =
        crate::world_facts::world_facts(&table, &evidence, &by, &["src/util.rs".into()], "");
    let text = facts.text.unwrap();
    assert!(
        text.contains("check passed — Tests passed (chat chat-9): cargo test --quiet"),
        "{text}"
    );

    let why = world
        .service
        .why("src/util.rs::helper", Some(3), &Default::default())
        .await
        .unwrap();
    let shape: Vec<(String, Option<String>)> = why
        .nodes
        .iter()
        .map(|node| (node.id.clone(), node.via.clone()))
        .collect();
    assert!(
        shape.contains(&("evidence:v2-check-1".into(), Some("verified_by".into()))),
        "{shape:?}"
    );
}

#[tokio::test]
async fn a_chat_turn_s_commit_and_an_outside_edit_leave_evidence_the_views_read() {
    let world = world();
    commit(
        &world,
        "src/util.rs",
        "pub fn helper() -> u32 {\n    1\n}\n",
    )
    .await;
    // A chat turn changes helper.
    let content = "pub fn helper() -> u32 {\n    2\n}\n";
    world
        .repository
        .write_file(Path::new("src/util.rs"), content.as_bytes())
        .await
        .unwrap();
    world
        .service
        .advance(
            CommitId::new(),
            vec![CommittedFile {
                path: "src/util.rs".into(),
                hash: Some(content_hash(content.as_bytes())),
            }],
            Some("chat-9".into()),
        )
        .await
        .unwrap();

    let evidence = world.service.evidence.evidence().await.unwrap();
    let chat = evidence
        .iter()
        .find(|item| item.source.as_deref() == Some("chat:chat-9"))
        .expect("a chat turn's commit item");
    assert_eq!(chat.task, None);
    assert_eq!(chat.world_version, 2);
    assert_eq!(chat.statement, "committed src/util.rs (chat chat-9)");
    assert!(
        chat.about
            .contains(&"rust:src/util.rs::helper#function".to_owned())
    );

    // The Semantic World section reads it instead of UNKNOWN.
    let table = world.service.store.entities().await.unwrap();
    let by = world.service.changed_by().await.unwrap();
    let facts =
        crate::world_facts::world_facts(&table, &evidence, &by, &["src/util.rs".into()], "");
    let text = facts.text.unwrap();
    assert!(
        text.contains("commit passed — committed src/util.rs (chat chat-9) (chat:chat-9, v2)"),
        "{text}"
    );
    assert!(!text.contains("UNKNOWN"), "{text}");

    // world entity names its source; world why lists it under the chat turn.
    let entity = world.service.entity("src/util.rs").await.unwrap();
    let summary = entity
        .evidence
        .iter()
        .find(|item| item.source.is_some())
        .unwrap();
    assert_eq!(summary.task_id, "");
    assert_eq!(summary.source.as_deref(), Some("chat:chat-9"));
    let why = world
        .service
        .why("src/util.rs::helper", Some(3), &Default::default())
        .await
        .unwrap();
    let shape: Vec<(String, Option<String>)> = why
        .nodes
        .iter()
        .map(|node| (node.id.clone(), node.via.clone()))
        .collect();
    assert!(
        shape.contains(&("evidence:v2-change".into(), Some("recorded_as".into()))),
        "{shape:?}"
    );

    // An edit outside koteli leaves an item that says nothing checked it.
    world
        .repository
        .write_file(
            Path::new("src/util.rs"),
            b"pub fn helper() -> u32 {\n    3\n}\n",
        )
        .await
        .unwrap();
    world
        .service
        .observe(&["src/util.rs".into()])
        .await
        .unwrap();
    let outside = world
        .service
        .evidence
        .evidence()
        .await
        .unwrap()
        .into_iter()
        .find(|item| item.source.as_deref() == Some("outside"))
        .expect("an outside edit's item");
    assert_eq!(
        outside.outcome,
        koteli_core::world::EvidenceOutcome::Skipped
    );
    assert_eq!(
        outside.statement,
        "changed src/util.rs outside koteli; no check koteli ran covers it"
    );

    // A task's own commit leaves no change item here: its record does.
    commit(
        &world,
        "src/util.rs",
        "pub fn helper() -> u32 {\n    4\n}\n",
    )
    .await;
    let all = world.service.evidence.evidence().await.unwrap();
    assert_eq!(all.iter().filter(|item| item.source.is_some()).count(), 2);
}
