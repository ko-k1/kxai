//! A default daemon, linked: with `[subagents] run_coding_task` unset it
//! builds no task runtime, keeps no world, and makes no node key until a
//! peer is paired; with it set, the old pipeline runs as before (I-098 S5,
//! [testing strategy]).
//!
//! [testing strategy]: ../../../../docs/quality/testing-strategy.md#linked-tests

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::{READ_DEADLINE, TWO_GROUPS, append_marker, ask, root_task};
use crate::fixture_model::RUN_PROMPT;
use crate::harness::Scenario;

/// The files of a daemon's node identity, under `~/.koteli`.
const NODE_FILES: [&str; 3] = ["node.key", "node.ed25519", "node.json"];

/// What a default daemon keeps under a project's runtime directory; every
/// other entry there is the old pipeline's (task records, checkpoints, the
/// world, the project memory, the usage log, the warm slot).
const KEPT: [&str; 10] = [
    "events",
    "sessions",
    "undo",
    "snapshots",
    "store",
    "daemon.json",
    "code-graph.json",
    "agent-graph.json",
    "model.json",
    "idempotency.jsonl",
];

/// The task runtime's first log line.
const RUNTIME_STARTS: &str = "koteli runtime starting";

fn node_files(home: &Path) -> Vec<&'static str> {
    NODE_FILES
        .into_iter()
        .filter(|name| home.join(".koteli").join(name).exists())
        .collect()
}

/// Each file of the old pipeline under `home`'s runtime directories, with
/// its size and when it last changed.
fn old_pipeline_files(home: &Path) -> BTreeMap<PathBuf, (u64, SystemTime)> {
    fn walk(path: &Path, files: &mut BTreeMap<PathBuf, (u64, SystemTime)>) {
        let metadata = std::fs::symlink_metadata(path).expect("stat");
        if metadata.is_dir() {
            for entry in std::fs::read_dir(path).expect("read dir").flatten() {
                walk(&entry.path(), files);
            }
        } else {
            files.insert(
                path.to_path_buf(),
                (metadata.len(), metadata.modified().expect("mtime")),
            );
        }
    }
    let mut files = BTreeMap::new();
    let Ok(projects) = std::fs::read_dir(home.join(".koteli/runtime")) else {
        return files;
    };
    for project in projects.flatten() {
        for entry in std::fs::read_dir(project.path())
            .expect("read dir")
            .flatten()
        {
            let name = entry.file_name();
            if !KEPT.iter().any(|kept| name == *kept) {
                walk(&entry.path(), &mut files);
            }
        }
    }
    files
}

fn names(files: &BTreeMap<PathBuf, (u64, SystemTime)>) -> Vec<String> {
    files
        .keys()
        .map(|path| path.display().to_string())
        .collect()
}

/// A turn that writes a file with its own tool, and one that runs a command.
fn write_and_run(scenario: &Scenario) {
    let wrote = ask(scenario, "WRITE: src/util.rs");
    assert_eq!(wrote.code, Some(0), "{wrote}");
    let ran = ask(scenario, &format!("{RUN_PROMPT} echo hi > note.txt"));
    assert_eq!(ran.code, Some(0), "{ran}");
}

/// What `status` says of coding tasks (I-101 M2).
fn status_coding_tasks(scenario: &Scenario) -> serde_json::Value {
    let status = scenario.cli(&["--output", "json", "status"], READ_DEADLINE);
    assert_eq!(status.code, Some(0), "{status}");
    status.json()["coding_tasks"].clone()
}

/// I-101 M2: each list of the old pipeline says why a daemon without coding
/// tasks shows none, exits 0, and keeps its JSON.
fn lists_say_why_they_are_empty(scenario: &Scenario) {
    for args in [
        &["task", "list"][..],
        &["task", "stats"],
        &["agent", "list"],
        &["world", "status"],
    ] {
        let listed = scenario.cli(args, READ_DEADLINE);
        assert_eq!(listed.code, Some(0), "{listed}");
        assert!(
            listed
                .stdout
                .starts_with("This daemon runs no coding tasks")
                && listed
                    .stdout
                    .contains("`[subagents] run_coding_task = true`"),
            "{listed}"
        );
    }
    let json = scenario.cli(&["--output", "json", "task", "list"], READ_DEADLINE);
    assert_eq!(json.code, Some(0), "{json}");
    assert_eq!(json.json(), serde_json::json!([]), "{json}");
}

/// The node id `status` shows, if any.
fn status_node(scenario: &Scenario) -> Option<String> {
    let status = scenario.cli(&["--output", "json", "status"], READ_DEADLINE);
    assert_eq!(status.code, Some(0), "{status}");
    status.json()["node_id"].as_str().map(str::to_owned)
}

#[test]
fn a_default_daemon_runs_no_task_runtime_keeps_no_world_and_makes_no_node_key() {
    let scenario = Scenario::start(append_marker);
    write_and_run(&scenario);

    let home = scenario.home();
    assert_eq!(
        node_files(&home),
        Vec::<&str>::new(),
        "a default daemon made a node key"
    );
    assert_eq!(status_node(&scenario), None, "status shows a node");
    let log = scenario.daemon_log();
    assert!(
        !log.contains(RUNTIME_STARTS),
        "a default daemon started the task runtime\n{log}"
    );
    let kept = old_pipeline_files(&home);
    assert!(
        kept.is_empty(),
        "a default daemon wrote the old pipeline's files: {:?}",
        names(&kept)
    );
    let entity = scenario.cli(&["world", "entity", "src/util.rs"], READ_DEADLINE);
    assert!(
        entity.code != Some(0) && entity.stderr.contains("run_coding_task = true"),
        "a default daemon answered from a world\n{entity}"
    );
    assert_eq!(status_coding_tasks(&scenario), false);
    lists_say_why_they_are_empty(&scenario);
}

/// I-105 S1: whoever opens `~/.koteli/kotelid.log` reads text, not codes.
#[test]
fn a_daemons_log_has_no_colour_codes_away_from_a_terminal() {
    let scenario = Scenario::start(append_marker);

    let log = scenario.daemon_log();

    assert!(log.contains("daemon TCP listening on"), "{log}");
    assert!(!log.contains('\x1b'), "{log:?}");
}

#[test]
fn pairing_a_peer_makes_the_node_key_it_prints() {
    let mut scenario = Scenario::start(append_marker);
    let home = scenario.home();
    assert_eq!(
        node_files(&home),
        Vec::<&str>::new(),
        "a node key was made before any pairing"
    );

    let paired = scenario.cli(&["pair", "--peer", "--name", "alpha"], READ_DEADLINE);
    assert_eq!(paired.code, Some(0), "{paired}");
    assert_eq!(
        node_files(&home),
        NODE_FILES.to_vec(),
        "pairing made no node key"
    );
    let node = status_node(&scenario).expect("status shows the node after pairing");
    assert!(
        paired.stdout.contains(&node),
        "pairing printed another node than status shows\n{paired}"
    );

    scenario.restart_daemon_gracefully();
    assert_eq!(
        status_node(&scenario).as_deref(),
        Some(node.as_str()),
        "the restarted daemon did not load the node it made"
    );
}

#[test]
fn a_daemon_that_ran_coding_tasks_leaves_their_records_untouched_once_off() {
    let mut scenario = Scenario::delegating(append_marker);
    let home = scenario.home();
    // With `run_coding_task = true` the old pipeline runs as before.
    assert_eq!(
        node_files(&home),
        NODE_FILES.to_vec(),
        "no node key at start"
    );
    let delegated = ask(&scenario, TWO_GROUPS);
    assert_eq!(
        delegated.code,
        Some(0),
        "{delegated}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    let task = root_task(&scenario)["id"]
        .as_str()
        .expect("task id")
        .to_owned();
    let node = status_node(&scenario).expect("a node at start");
    assert!(scenario.daemon_log().contains(RUNTIME_STARTS));
    assert_eq!(status_coding_tasks(&scenario), true);

    let mut before = BTreeMap::new();
    scenario.restart_daemon_gracefully_with(|home| {
        before = old_pipeline_files(home);
        std::fs::write(home.join(".koteli/koteli.toml"), "").expect("koteli.toml");
    });
    for kept in ["world.jsonl", "entities.json", "tasks"] {
        assert!(
            names(&before).iter().any(|name| name.contains(kept)),
            "the delegating daemon kept no {kept}: {:?}",
            names(&before)
        );
    }
    write_and_run(&scenario);

    assert_eq!(
        old_pipeline_files(&home),
        before,
        "a default daemon changed the old pipeline's files"
    );
    // WHY absent: the log holds only the restarted daemon's lines.
    let log = scenario.daemon_log();
    assert!(
        !log.contains(RUNTIME_STARTS),
        "the default daemon started the task runtime\n{log}"
    );
    assert_eq!(
        status_node(&scenario).as_deref(),
        Some(node.as_str()),
        "the default daemon did not load the node it had"
    );
    let tasks = scenario.cli(&["task", "list"], READ_DEADLINE);
    assert!(
        !tasks.stdout.contains(&task),
        "a default daemon read the old task records\n{tasks}"
    );
    let entity = scenario.cli(&["world", "entity", "src/util.rs"], READ_DEADLINE);
    assert!(
        entity.code != Some(0) && entity.stderr.contains("run_coding_task = true"),
        "a default daemon answered from the world\n{entity}"
    );
    assert_eq!(status_coding_tasks(&scenario), false);
    lists_say_why_they_are_empty(&scenario);
}
