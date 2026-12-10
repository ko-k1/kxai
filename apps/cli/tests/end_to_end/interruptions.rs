//! A chat turn stopped or failed before it ends keeps its work, linked
//! (I-092 S2, ADR-0017 Decision 6): its completed tool calls stay in the
//! conversation and their writes on disk, so "go on" continues from them,
//! and `/undo` takes the turn back as one; a turn stopped before any write
//! leaves the tree as it was ([testing strategy]).
//!
//! [testing strategy]: ../../../../docs/quality/testing-strategy.md#linked-tests

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};

use super::fixture_model::{CHAT_WRITE, FAIL_PROMPT, HANG_PROMPT, STOP_PROMPT};
use super::{ASK_DEADLINE, READ_DEADLINE, append_marker, ask, turn};
use crate::harness::{Run, Scenario};

/// What `ask --timeout` gives a stalled turn before it stops it.
const STOP_AFTER_SECS: &str = "3";

/// The daemon's only session, from `session list --output json`.
fn only_session(scenario: &Scenario) -> serde_json::Value {
    let list = scenario.cli(&["--output", "json", "session", "list"], READ_DEADLINE);
    assert_eq!(list.code, Some(0), "session list failed\n{list}");
    let sessions: Vec<serde_json::Value> = list
        .stdout
        .lines()
        .map(|line| serde_json::from_str(line).expect("a session summary"))
        .collect();
    assert_eq!(sessions.len(), 1, "expected one session\n{list}");
    sessions[0].clone()
}

/// `ask` whose turn is stopped after [`STOP_AFTER_SECS`], as Ctrl+C or a
/// timeout stops one.
fn ask_stopped(scenario: &Scenario, prompt: &str) -> Run {
    scenario.cli(
        &["ask", "--yes", "--timeout", STOP_AFTER_SECS, prompt],
        ASK_DEADLINE,
    )
}

fn read(scenario: &Scenario, path: &str) -> Option<String> {
    std::fs::read_to_string(scenario.project().join(path)).ok()
}

/// Every project file and its content, outside build output and state.
fn tree(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut files = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(folder) = pending.pop() {
        for entry in std::fs::read_dir(&folder)
            .expect("read the project")
            .flatten()
        {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if path.is_dir() {
                if !matches!(name.as_str(), "target" | ".git" | ".koteli") {
                    pending.push(path);
                }
            } else {
                let relative = path
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                files.insert(relative, std::fs::read(&path).unwrap_or_default());
            }
        }
    }
    files
}

/// Live in I-092 S1, a turn stopped after two writes kept none, and "go on"
/// found nothing: the turn and its request were dropped.
#[test]
fn an_interrupted_turn_keeps_its_write_and_go_on_continues_from_it() {
    let scenario = Scenario::start(append_marker);
    let prompt = format!("{STOP_PROMPT} notes/kept.md");

    let run = ask_stopped(&scenario, &prompt);

    assert_eq!(
        run.code,
        Some(3),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert!(run.stderr.contains("keeping what it changed"), "{run}");
    assert_eq!(
        read(&scenario, "notes/kept.md").as_deref(),
        Some(CHAT_WRITE),
        "{run}"
    );
    let session = only_session(&scenario);
    assert_eq!(session["last_outcome"], "cancelled", "{session}");
    let stored = scenario.only_session_messages();
    assert!(
        stored.iter().any(|m| m.content == prompt),
        "the request is kept: {stored:?}"
    );
    assert!(
        stored
            .iter()
            .any(|m| m.role == koteli_protocol::ChatRole::Tool),
        "the completed write is kept: {stored:?}"
    );

    let id = session["session_id"].as_str().expect("session_id");
    let resumed = scenario.cli_typed(
        &["chat", "--resume", id, "--allow-destructive"],
        "go on\n",
        ASK_DEADLINE,
    );

    assert_eq!(
        resumed.code,
        Some(0),
        "{resumed}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    let go_on = scenario
        .model
        .requests()
        .pop()
        .expect("go on reached the model");
    assert!(
        go_on
            .tool_results
            .iter()
            .any(|result| result.contains("notes/kept.md")),
        "go on carries the stopped turn's write: {go_on:?}"
    );
    let users = scenario.model.user_messages().pop().unwrap_or_default();
    assert!(
        users
            .iter()
            .any(|text| text.trim_start().starts_with(STOP_PROMPT)),
        "and its request: {users:?}"
    );
}

#[test]
fn a_stopped_turn_is_undone_as_one() {
    let scenario = Scenario::start(append_marker);
    let conversation = "01a25f00-0000-7000-8000-000000000092";
    let session = scenario.start_turn_session(turn(
        conversation,
        Vec::new(),
        &format!("{STOP_PROMPT} notes/undone.md"),
    ));
    let started = Instant::now();
    while !scenario
        .model
        .seen()
        .iter()
        .any(|line| line == "chat stalls after its write")
    {
        assert!(
            started.elapsed() < ASK_DEADLINE,
            "the turn never wrote: {:?}",
            scenario.model.seen()
        );
        std::thread::sleep(Duration::from_millis(100));
    }

    assert!(
        scenario.cancel_conversation(conversation),
        "the turn was running"
    );
    assert_eq!(
        read(&scenario, "notes/undone.md").as_deref(),
        Some(CHAT_WRITE)
    );

    scenario
        .undo_turn(conversation, &session)
        .unwrap_or_else(|error| {
            panic!(
                "undo refused: {error}\ndaemon log:\n{}",
                scenario.daemon_log()
            )
        });
    assert_eq!(
        read(&scenario, "notes/undone.md"),
        None,
        "the stopped turn's write is taken back"
    );
}

#[test]
fn a_turn_that_fails_after_writing_keeps_its_write_and_says_how_to_go_on() {
    let scenario = Scenario::start(append_marker);

    let run = ask(&scenario, &format!("{FAIL_PROMPT} notes/failed.md"));

    // WHY 1: `ask` exits as a provider failure always did (I-092 keeps its
    // statuses); the answer says what was kept.
    assert_eq!(
        run.code,
        Some(1),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    let printed = format!("{}{}", run.stdout, run.stderr);
    assert!(
        printed.contains("fixture refuses this request")
            && printed.contains("say \"go on\" to continue"),
        "{run}"
    );
    assert_eq!(
        read(&scenario, "notes/failed.md").as_deref(),
        Some(CHAT_WRITE),
        "{run}"
    );
    assert_eq!(only_session(&scenario)["last_outcome"], "failed");
}

#[test]
fn a_turn_stopped_before_any_write_leaves_the_tree_as_it_was() {
    let scenario = Scenario::start(append_marker);
    let before = tree(&scenario.project());

    let run = ask_stopped(&scenario, HANG_PROMPT);

    assert_eq!(
        run.code,
        Some(3),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert_eq!(tree(&scenario.project()), before, "nothing changed");
    let session = only_session(&scenario);
    assert_eq!(session["last_outcome"], "cancelled", "{session}");
    assert_eq!(
        session["retry_available"], true,
        "its retry is offered: {session}"
    );
}
