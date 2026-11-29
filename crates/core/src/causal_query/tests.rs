use std::collections::HashMap;

use chrono::Utc;
use koteli_shared::id::TaskId;

use super::*;
use crate::assumption::{Assumption, AssumptionState};
use crate::world::{CausalEdge, CausalKind, Evidence, EvidenceKind, EvidenceOutcome, WorldVersion};

const HELPER: &str = "rust:src/util.rs::helper#function";

fn version(n: u64, commit: &str, session: Option<&str>, entities: &[&str]) -> WorldVersion {
    WorldVersion {
        format: 1,
        world_version: n,
        at: Utc::now(),
        commit: commit.into(),
        session: session.map(Into::into),
        files: vec!["src/util.rs".into()],
        entities: entities.iter().map(|id| (*id).to_owned()).collect(),
    }
}

fn edge(from: &str, kind: CausalKind, to: &str) -> CausalEdge {
    CausalEdge::new(from.into(), kind, to.into(), Utc::now())
}

fn evidence(id: &str, task: TaskId, outcome: EvidenceOutcome, statement: &str) -> Evidence {
    Evidence {
        format: 1,
        id: id.into(),
        kind: EvidenceKind::Check,
        outcome,
        statement: statement.into(),
        provenance: "system".into(),
        task: Some(task),
        source: None,
        attempt: 1,
        world_version: 2,
        about: vec![HELPER.into()],
        at: Utc::now(),
    }
}

fn facts(label: &str, parent: Option<TaskId>, assumptions: Vec<Assumption>) -> TaskFacts {
    TaskFacts {
        label: label.into(),
        state: "Merged".into(),
        parent,
        assumptions,
        steers: Vec::new(),
    }
}

/// `helper` changed outside koteli at v1, then by task `writer` at v2,
/// which was verified, retried once after a failed check, was split off
/// `root`, and whose commit invalidated `reader`'s assumption.
struct World {
    versions: Vec<WorldVersion>,
    edges: Vec<CausalEdge>,
    evidence: Vec<Evidence>,
    tasks: HashMap<TaskId, TaskFacts>,
    writer: TaskId,
    reader: TaskId,
    root: TaskId,
}

fn world() -> World {
    let (writer, reader, root) = (TaskId::new(), TaskId::new(), TaskId::new());
    let assumed = Assumption {
        id: format!("{reader}-a1"),
        entity: HELPER.into(),
        statement: "returns 1".into(),
        world_version: 1,
        entity_version: 1,
        state: AssumptionState::Invalidated {
            invalidated_at: 2,
            by: Some(format!("task {writer}")),
        },
        from_task: None,
        from_step: None,
    };
    World {
        versions: vec![
            version(1, "outside", None, &[HELPER]),
            version(2, "c2", None, &[HELPER, "file:src/util.rs"]),
            version(3, "c3", Some("chat-9"), &["rust:src/other.rs::x#function"]),
        ],
        edges: vec![
            edge("world:2", CausalKind::CausedBy, &format!("task:{writer}")),
            edge(
                &format!("task:{writer}"),
                CausalKind::VerifiedBy,
                &format!("evidence:{writer}-e2"),
            ),
            edge(
                &format!("attempt:{writer}/2"),
                CausalKind::TriggeredBy,
                &format!("evidence:{writer}-e1"),
            ),
            edge(
                &format!("assumption:{reader}-a1"),
                CausalKind::InvalidatedBy,
                "world:2",
            ),
        ],
        evidence: vec![
            evidence(
                &format!("{writer}-e1"),
                writer,
                EvidenceOutcome::Failed,
                "reads_unchanged: src/util.rs changed",
            ),
            evidence(
                &format!("{writer}-e2"),
                writer,
                EvidenceOutcome::Passed,
                "Tests",
            ),
        ],
        tasks: HashMap::from([
            (
                writer,
                facts("make helper return 2", Some(root), Vec::new()),
            ),
            (reader, facts("use helper", None, vec![assumed])),
            (root, facts("rework util", None, Vec::new())),
        ]),
        writer,
        reader,
        root,
    }
}

fn inputs(world: &World) -> WhyInputs<'_> {
    WhyInputs {
        versions: &world.versions,
        edges: &world.edges,
        evidence: &world.evidence,
        tasks: &world.tasks,
    }
}

fn helper() -> WhyTarget {
    WhyTarget::Entities {
        label: "src/util.rs::helper#function".into(),
        ids: vec![HELPER.into()],
    }
}

/// Each node as `<depth> <via> <id>`.
fn shape(graph: &WhyGraph) -> Vec<String> {
    graph
        .nodes
        .iter()
        .map(|node| format!("{} {} {}", node.depth, node.via.unwrap_or("-"), node.id))
        .collect()
}

#[test]
fn a_definition_is_explained_by_its_versions_their_makers_and_what_they_did() {
    let world = world();
    let (w, r, root) = (world.writer, world.reader, world.root);

    let graph = why(&helper(), 3, &inputs(&world));

    assert_eq!(
        shape(&graph),
        [
            "0 - entity:src/util.rs::helper#function".to_owned(),
            "1 changed_in world:2".into(),
            format!("2 caused_by task:{w}"),
            format!("3 verified_by evidence:{w}-e2"),
            format!("3 retried_in attempt:{w}/2"),
            format!("3 split_from task:{root}"),
            format!("2 invalidated_by assumption:{r}-a1"),
            "1 changed_in world:1".into(),
            "2 made_by outside".into(),
        ]
    );
    let label = |id: &str| {
        graph
            .nodes
            .iter()
            .find(|node| node.id == id)
            .map(|node| node.label.clone())
            .unwrap()
    };
    assert_eq!(
        label(&format!("task:{w}")),
        format!("task {w} (Merged): make helper return 2")
    );
    assert_eq!(label(&format!("evidence:{w}-e2")), "passed: Tests");
    assert_eq!(
        label(&format!("assumption:{r}-a1")),
        format!("assumption of task {r} about src/util.rs::helper#function: \"returns 1\"")
    );
    assert!(
        graph.edges.contains(&(
            format!("assumption:{r}-a1"),
            "invalidated_by",
            "world:2".into()
        )),
        "kept in the direction it is stored"
    );
    assert!(graph.cut.is_empty(), "{:?}", graph.cut);

    // One step deeper reaches what triggered the retry.
    let deeper = why(&helper(), 4, &inputs(&world));
    assert!(
        shape(&deeper).contains(&format!("4 triggered_by evidence:{w}-e1")),
        "{:?}",
        shape(&deeper)
    );
}

#[test]
fn a_humans_interruption_shows_under_the_task_it_steered() {
    let mut world = world();
    let w = world.writer;
    let steer = format!("steer:{w}/1/1");
    world.edges.push(edge(
        &format!("attempt:{w}/1"),
        CausalKind::InterruptedBy,
        &steer,
    ));
    world.tasks.get_mut(&w).unwrap().steers = vec![(
        steer.clone(),
        "attempt 1: a human asked: \"use seconds\"".into(),
    )];

    let graph = why(&helper(), 3, &inputs(&world));

    assert!(
        shape(&graph).contains(&format!("3 interrupted_by {steer}")),
        "{:?}",
        shape(&graph)
    );
    let node = graph.nodes.iter().find(|node| node.id == steer).unwrap();
    assert_eq!(node.kind, "steer");
    assert_eq!(node.label, "attempt 1: a human asked: \"use seconds\"");
    assert!(
        graph
            .edges
            .contains(&(format!("attempt:{w}/1"), "interrupted_by", steer.clone()))
    );
    // One with no record kept still shows, saying so.
    world.tasks.get_mut(&w).unwrap().steers.clear();
    let bare = why(&helper(), 3, &inputs(&world));
    let node = bare.nodes.iter().find(|node| node.id == steer).unwrap();
    assert_eq!(node.label, format!("{steer} (no record kept)"));
}

#[test]
fn a_task_is_explained_by_its_evidence_and_a_chat_turn_names_its_session() {
    let world = world();
    let w = world.writer;
    let graph = why(&WhyTarget::Task(w), 2, &inputs(&world));
    assert_eq!(graph.nodes[0].id, format!("task:{w}"));
    assert!(shape(&graph).contains(&format!("1 verified_by evidence:{w}-e2")));
    assert!(shape(&graph).contains(&format!("2 triggered_by evidence:{w}-e1")));

    let other = WhyTarget::Entities {
        label: "src/other.rs::x#function".into(),
        ids: vec!["rust:src/other.rs::x#function".into()],
    };
    let chat = why(&other, 3, &inputs(&world));
    assert_eq!(
        shape(&chat)[1..],
        [
            "1 changed_in world:3".to_owned(),
            "2 made_by chat:chat-9".into()
        ]
    );
}

#[test]
fn the_bounds_cut_depth_versions_and_nodes_and_say_so() {
    let world = world();
    let shallow = why(&helper(), 1, &inputs(&world));
    assert_eq!(
        shape(&shallow),
        [
            "0 - entity:src/util.rs::helper#function",
            "1 changed_in world:2",
            "1 changed_in world:1",
        ]
    );
    assert_eq!(
        why(&helper(), 0, &inputs(&world)).nodes.len(),
        3,
        "depth 1 at least"
    );

    let many: Vec<WorldVersion> = (1..=12)
        .map(|n| version(n, "outside", None, &[HELPER]))
        .collect();
    let crowded = World {
        versions: many,
        ..world
    };
    let graph = why(&helper(), 1, &inputs(&crowded));
    assert_eq!(graph.nodes.len(), 1 + MAX_VERSIONS);
    assert_eq!(graph.nodes[1].id, "world:12", "newest first");
    assert_eq!(
        graph.cut,
        ["4 older versions of src/util.rs::helper#function"]
    );

    // Nodes past the bound are counted.
    let wide: Vec<WorldVersion> = (1..=8).map(|n| version(n, "c", None, &[HELPER])).collect();
    let mut edges = Vec::new();
    let mut tasks = HashMap::new();
    for n in 1..=8 {
        let task = TaskId::new();
        tasks.insert(task, facts("t", None, Vec::new()));
        edges.push(edge(
            &format!("world:{n}"),
            CausalKind::CausedBy,
            &format!("task:{task}"),
        ));
        for e in 0..10 {
            edges.push(edge(
                &format!("task:{task}"),
                CausalKind::VerifiedBy,
                &format!("evidence:{task}-e{e}"),
            ));
        }
    }
    let bounded = why(
        &helper(),
        3,
        &WhyInputs {
            versions: &wide,
            edges: &edges,
            evidence: &[],
            tasks: &tasks,
        },
    );
    assert_eq!(bounded.nodes.len(), MAX_NODES);
    assert!(
        bounded
            .cut
            .iter()
            .any(|line| line.contains("more nodes past the 60-node bound")),
        "{:?}",
        bounded.cut
    );
}

/// The walk's cost on large stores (I-079 unknown): run with
/// `cargo test -p koteli-core --lib causal_query -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement, not a check"]
fn the_walk_stays_cheap_on_large_stores() {
    for count in [crate::world::CAUSAL_KEPT, 100_000] {
        let versions: Vec<WorldVersion> = (1..=crate::world::WORLD_VERSIONS_KEPT as u64)
            .map(|n| {
                version(
                    n,
                    "c",
                    None,
                    if n % 50 == 0 { &[HELPER] } else { &["file:x"] },
                )
            })
            .collect();
        let tasks: HashMap<TaskId, TaskFacts> = (0..500)
            .map(|_| (TaskId::new(), facts("t", None, Vec::new())))
            .collect();
        let ids: Vec<TaskId> = tasks.keys().copied().collect();
        let edges: Vec<CausalEdge> = (0..count)
            .map(|n| {
                let task = ids[n % ids.len()];
                match n % 3 {
                    0 => edge(
                        &format!("world:{}", n % 2000 + 1),
                        CausalKind::CausedBy,
                        &format!("task:{task}"),
                    ),
                    1 => edge(
                        &format!("task:{task}"),
                        CausalKind::VerifiedBy,
                        &format!("evidence:{n}"),
                    ),
                    _ => edge(
                        &format!("attempt:{task}/2"),
                        CausalKind::TriggeredBy,
                        &format!("evidence:{n}"),
                    ),
                }
            })
            .collect();
        let started = std::time::Instant::now();
        let graph = why(
            &helper(),
            MAX_DEPTH,
            &WhyInputs {
                versions: &versions,
                edges: &edges,
                evidence: &[],
                tasks: &tasks,
            },
        );
        println!(
            "{count} edges, {} versions: {:?} for {} nodes",
            versions.len(),
            started.elapsed(),
            graph.nodes.len()
        );
    }
}
