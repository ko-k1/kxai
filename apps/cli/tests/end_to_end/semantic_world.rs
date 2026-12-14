//! Semantic World, linked: each way a file changes (a task's merge, a chat
//! turn's own write, an edit outside koteli) is recorded by the real daemon
//! and read back through `world status`, `world entity`, and `world why`;
//! a rejected change records nothing ([testing strategy]).
//!
//! [testing strategy]: ../../../../docs/quality/testing-strategy.md#linked-tests

use serde_json::Value;

use super::{ASK_DEADLINE, ASK_TIMEOUT_SECS, MARKER, READ_DEADLINE};
use super::{TWO_GROUPS, all_tasks, append_marker, ask, break_helper, root_task, step_changing};
use crate::fixture_model::CHAT_WRITE;
use crate::harness::{Scenario, UTIL_RS};

/// `world status` as JSON.
fn world_status(scenario: &Scenario) -> Value {
    let run = scenario.cli(&["--output", "json", "world", "status"], READ_DEADLINE);
    assert_eq!(run.code, Some(0), "world status failed\n{run}");
    run.json()
}

/// The newest world versions `world status` lists.
fn latest(status: &Value) -> Vec<Value> {
    status["latest"]
        .as_array()
        .unwrap_or_else(|| panic!("world status lists no versions array: {status:#}"))
        .clone()
}

fn delegate(scenario: &Scenario) -> String {
    let run = ask(scenario, TWO_GROUPS);
    assert_eq!(
        run.code,
        Some(0),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    let task = root_task(scenario);
    task["id"].as_str().expect("task id").to_owned()
}

#[test]
fn a_merged_task_is_the_recorded_cause_of_its_file() {
    let scenario = Scenario::delegating(append_marker);

    let id = delegate(&scenario);

    let status = world_status(&scenario);
    let versions = latest(&status);
    assert!(
        versions.iter().any(|version| version["commit"] != "outside"
            && version["session"].is_null()
            && version["files"]
                .as_array()
                .is_some_and(|files| files.iter().any(|file| file == "src/util.rs"))),
        "no task-made world version of src/util.rs: {status:#}"
    );
    let entity = scenario.cli(&["world", "entity", "src/util.rs"], READ_DEADLINE);
    assert!(
        entity.stdout.contains(&format!("by {id}")),
        "world entity does not name the task\n{entity}"
    );
    // I-082 F18: the worker only appended a line, so `helper`, there before
    // koteli, is credited to no one.
    assert!(
        entity
            .stdout
            .contains("rust:src/util.rs::helper#function v0 lines"),
        "the task is credited with a definition it did not write\n{entity}"
    );
    let why = scenario.cli(&["world", "why", "src/util.rs"], READ_DEADLINE);
    assert_eq!(why.code, Some(0), "{why}");
    assert!(
        why.stdout
            .contains(&format!("caused_by task {id} (Merged)")),
        "world why does not trace the file to the task\n{why}"
    );
}

/// WHY delegating: a chat turn's write reaches the world through its
/// commit, and only a turn of `run_coding_task`'s path commits; a default
/// turn writes in place (ADR-0025) and its world records go in I-098 S5.
#[test]
fn a_chat_turns_own_write_is_recorded_as_the_chats() {
    let scenario = Scenario::delegating(append_marker);

    let run = scenario.cli(
        &[
            "ask",
            "--yes",
            "--timeout",
            ASK_TIMEOUT_SECS,
            "--agent",
            "build",
            "WRITE: src/util.rs",
        ],
        ASK_DEADLINE,
    );

    assert_eq!(
        run.code,
        Some(0),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    let on_disk = std::fs::read_to_string(scenario.project().join("src/util.rs")).unwrap();
    assert_eq!(on_disk, CHAT_WRITE, "the chat turn's write is not on disk");
    let status = world_status(&scenario);
    let versions = latest(&status);
    assert!(
        versions
            .iter()
            .any(|version| version["session"].as_str().is_some_and(|s| !s.is_empty())),
        "no world version names the chat session: {status:#}"
    );
    let entity = scenario.cli(&["world", "entity", "src/util.rs"], READ_DEADLINE);
    assert!(
        entity.stdout.contains("by chat"),
        "world entity does not name the chat turn\n{entity}"
    );
    assert!(
        !entity.stdout.contains("by task"),
        "a chat turn's write is credited to a task\n{entity}"
    );
}

#[test]
fn an_edit_outside_koteli_is_observed_before_the_next_task_reads_it() {
    let scenario = Scenario::delegating(append_marker);
    let first = delegate(&scenario);
    let path = scenario.project().join("src/util.rs");
    let merged = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, format!("{merged}// edited in an editor\n")).unwrap();

    let run = ask(&scenario, TWO_GROUPS);

    assert_eq!(
        run.code,
        Some(0),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    let status = world_status(&scenario);
    let versions = latest(&status);
    let outside = versions
        .iter()
        .find(|version| version["commit"] == "outside")
        .unwrap_or_else(|| panic!("no world version marks the outside edit: {status:#}"));
    let outside_version = outside["world_version"].as_u64().expect("version number");
    let newest = versions
        .iter()
        .filter_map(|version| version["world_version"].as_u64())
        .max()
        .expect("a version");
    assert!(
        outside_version < newest,
        "the outside edit was not observed before the second task's commit: {status:#}"
    );
    // I-082 F17: the attempt that changed the file the second time read the
    // outside edit, so it names that version, not the first task's. WHY the
    // step: a split task's coordinator starts on the world it found, and
    // the step that changes the file reads it.
    let second = all_tasks(&scenario)
        .into_iter()
        .find(|task| task["parent_id"].is_null() && task["id"] != first.as_str())
        .expect("a second delegated task");
    let step = step_changing(&scenario, &second, "src/util.rs");
    let id = step["id"].as_str().expect("task id");
    let detail = scenario.cli(&["--output", "json", "task", "status", id], READ_DEADLINE);
    let detail = detail.json();
    assert_eq!(
        detail["timing"]["attempts"][0]["world_version"].as_u64(),
        Some(outside_version),
        "the second attempt does not name the version the outside edit made: {detail:#}"
    );
    // WHY the file entity only: `helper` itself was not edited, so its own
    // entity rightly stays the first task's.
    let entity = scenario.cli(&["world", "entity", "src/util.rs"], READ_DEADLINE);
    assert!(
        entity.stdout.contains(&format!(
            "· v{outside_version} · outside] changed src/util.rs outside koteli"
        )),
        "world entity holds no evidence of the outside edit\n{entity}"
    );
    assert!(
        !entity
            .stdout
            .contains(&format!("file:src/util.rs v1 by {first}")),
        "the first task is still named the file's maker\n{entity}"
    );
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        format!("{merged}// edited in an editor\n{MARKER}"),
        "the second task did not build on the outside edit"
    );
}

#[test]
fn a_rejected_change_leaves_the_world_unchanged() {
    let scenario = Scenario::delegating(break_helper);

    let run = ask(&scenario, TWO_GROUPS);

    // WHY the world is read before the exit code: the claim here is about
    // the world, so a change wrongly merged must fail on it.
    let task = root_task(&scenario);
    let id = task["id"].as_str().expect("task id").to_owned();
    let step = step_changing(&scenario, &task, "src/util.rs");
    let step = step["id"].as_str().expect("task id").to_owned();
    let status = world_status(&scenario);
    assert!(
        latest(&status).is_empty(),
        "a rejected change advanced the world: {status:#}"
    );
    let entity = scenario.cli(&["world", "entity", "src/util.rs"], READ_DEADLINE);
    // WHY the failed check is still there: a rejection is evidence too, kept
    // at the version it read, but no version is credited to the task or its
    // step.
    assert!(
        entity.stdout.contains("file:src/util.rs v0\n")
            && !entity.stdout.contains(&format!("by {id}"))
            && !entity.stdout.contains(&format!("by {step}")),
        "world entity credits the rejected task with a version\n{entity}"
    );
    // WHY the step: it changed the file and ran the check that refused it.
    assert!(
        entity
            .stdout
            .contains(&format!("[check failed · v0 · {step} attempt 1] Tests")),
        "the rejecting check is not kept as evidence\n{entity}"
    );
    assert_eq!(run.code, Some(5), "{run}");
    assert_eq!(
        std::fs::read_to_string(scenario.project().join("src/util.rs")).unwrap(),
        UTIL_RS
    );
}
