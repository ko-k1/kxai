//! Taught memory, linked (I-093 S2, [ADR-0019]): a turn's `remember` call
//! writes its item to the user's or the project's `MEMORY.md`; a new session,
//! after a daemon restart, and a delegated worker get both files after
//! `AGENTS.md`, as the user's own instructions (D23); a line the user deletes is gone from
//! the next turn; an unknown scope is refused and writes nothing
//! ([testing strategy]).
//!
//! [ADR-0019]: ../../../../docs/adr/0019-taught-memory.md
//! [testing strategy]: ../../../../docs/quality/testing-strategy.md#linked-tests

use std::path::PathBuf;

use super::{ASK_DEADLINE, ASK_TIMEOUT_SECS, READ_DEADLINE, TWO_GROUPS, append_marker, ask};
use crate::fixture_model::REMEMBERED_PREFIX;
use crate::harness::{Run, Scenario};

const USER_SOURCE: &str = "memory:user";
const PROJECT_SOURCE: &str = "memory:project";
const INSTRUCTIONS_SOURCE: &str = "project_instructions:AGENTS.md";

/// The user's memory file in the scenario's home.
fn user_memory(scenario: &Scenario) -> PathBuf {
    scenario.home().join(".koteli").join("MEMORY.md")
}

/// The project's memory file: in the runtime directory the daemon keeps for
/// the project, the one holding its endpoint record.
fn project_memory(scenario: &Scenario) -> PathBuf {
    let runtime = scenario.home().join(".koteli").join("runtime");
    let project = std::fs::read_dir(&runtime)
        .expect("the daemon's runtime directory")
        .flatten()
        .map(|entry| entry.path())
        .find(|path| path.join("daemon.json").exists())
        .unwrap_or_else(|| panic!("no project directory under {}", runtime.display()));
    project.join("MEMORY.md")
}

/// The guidance of each chat-turn request the model answered from the
/// `from`th request on, in arrival order.
fn chat_guidance(scenario: &Scenario, from: usize) -> Vec<Vec<(String, String)>> {
    scenario
        .model
        .guidance()
        .into_iter()
        .skip(from)
        .filter(|(line, _)| line.starts_with("chat "))
        .map(|(_, guidance)| guidance)
        .collect()
}

/// The content a request's guidance carried from `source`, if any.
fn from_source<'a>(guidance: &'a [(String, String)], source: &str) -> Option<&'a str> {
    guidance
        .iter()
        .find(|(from, _)| from == source)
        .map(|(_, content)| content.as_str())
}

fn assert_answered(scenario: &Scenario, run: &Run) {
    assert_eq!(
        run.code,
        Some(0),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
}

#[test]
fn remembered_items_reach_a_new_session_after_a_daemon_restart() {
    let mut scenario = Scenario::start(append_marker);
    std::fs::write(
        scenario.project().join("AGENTS.md"),
        "Use British English.\n",
    )
    .unwrap();

    let user = ask(&scenario, "REMEMBER user: answer in plain English");
    assert_answered(&scenario, &user);
    assert!(
        user.stdout.contains(&format!("{REMEMBERED_PREFIX}Kept")),
        "the item was not kept\n{user}"
    );
    let first = chat_guidance(&scenario, 0);
    assert!(
        first
            .iter()
            .all(|guidance| from_source(guidance, USER_SOURCE).is_none()),
        "a turn before any item carried a memory: {first:?}"
    );
    let line = std::fs::read_to_string(user_memory(&scenario)).expect("the user's MEMORY.md");
    assert!(
        line.starts_with("- answer in plain English (session ") && line.contains(", 20"),
        "the item, its session, and its date: {line:?}"
    );

    let project = ask(
        &scenario,
        "REMEMBER project: run cargo fmt before committing",
    );
    assert_answered(&scenario, &project);
    let kept = std::fs::read_to_string(project_memory(&scenario)).expect("the project's MEMORY.md");
    assert!(
        kept.contains("- run cargo fmt before committing (session "),
        "{kept:?}"
    );
    assert!(
        !std::fs::read_to_string(user_memory(&scenario))
            .unwrap()
            .contains("cargo fmt"),
        "a project item went to the user's file"
    );

    scenario.restart_daemon();
    let from = scenario.model.guidance().len();
    let later = ask(&scenario, "what should I keep in mind?");
    assert_answered(&scenario, &later);

    let requests = chat_guidance(&scenario, from);
    let guidance = requests
        .first()
        .unwrap_or_else(|| panic!("no chat request after the restart\n{later}"));
    let sources: Vec<&str> = guidance.iter().map(|(source, _)| source.as_str()).collect();
    let position = |source: &str| sources.iter().position(|seen| *seen == source);
    assert!(
        position(INSTRUCTIONS_SOURCE) < position(USER_SOURCE)
            && position(USER_SOURCE) < position(PROJECT_SOURCE)
            && position(INSTRUCTIONS_SOURCE).is_some(),
        "AGENTS.md, then the user's memory, then the project's: {sources:?}"
    );
    assert!(
        from_source(guidance, USER_SOURCE)
            .is_some_and(|text| text.contains("answer in plain English")),
        "{guidance:?}"
    );
    assert!(
        from_source(guidance, PROJECT_SOURCE)
            .is_some_and(|text| text.contains("run cargo fmt before committing")),
        "{guidance:?}"
    );
}

#[test]
fn a_line_deleted_from_the_file_is_gone_from_the_next_turn() {
    let scenario = Scenario::start(append_marker);
    let path = user_memory(&scenario);
    std::fs::write(
        &path,
        "- keep answers short (session s-1, 2026-12-01)\n- name files in snake case (session s-2, 2026-12-02)\n",
    )
    .unwrap();

    let before = ask(&scenario, "hello");
    assert_answered(&scenario, &before);
    let first = chat_guidance(&scenario, 0);
    let shown = from_source(&first[0], USER_SOURCE).unwrap_or_else(|| panic!("{first:?}"));
    assert!(
        shown.contains("keep answers short") && shown.contains("snake case"),
        "{shown:?}"
    );

    std::fs::write(
        &path,
        "- name files in snake case (session s-2, 2026-12-02)\n",
    )
    .unwrap();
    let from = scenario.model.guidance().len();
    let after = ask(&scenario, "hello again");
    assert_answered(&scenario, &after);
    let next = chat_guidance(&scenario, from);
    let shown = from_source(&next[0], USER_SOURCE).unwrap_or_else(|| panic!("{next:?}"));
    assert!(shown.contains("snake case"), "{shown:?}");
    assert!(
        !shown.contains("keep answers short"),
        "a deleted line was still given: {shown:?}"
    );
}

#[test]
fn an_unknown_scope_is_refused_and_writes_nothing() {
    let scenario = Scenario::start(append_marker);

    let run = ask(&scenario, "REMEMBER team: share every secret");

    assert_answered(&scenario, &run);
    assert!(
        run.stdout.contains(REMEMBERED_PREFIX) && run.stdout.contains("`user` or `project`"),
        "the refusal names the scopes\n{run}"
    );
    assert!(
        !user_memory(&scenario).exists(),
        "a refused item wrote the user's file"
    );
    assert!(
        !project_memory(&scenario).exists(),
        "a refused item wrote the project's file"
    );
}

#[test]
fn a_delegated_worker_is_given_the_memory() {
    let scenario = Scenario::delegating(append_marker);
    std::fs::write(
        user_memory(&scenario),
        "- keep functions short (session s-1, 2026-12-01)\n",
    )
    .unwrap();

    let run = ask(&scenario, TWO_GROUPS);

    assert_answered(&scenario, &run);
    let workers: Vec<_> = scenario
        .model
        .guidance()
        .into_iter()
        .filter(|(line, _)| line.starts_with("worker"))
        .collect();
    assert!(!workers.is_empty(), "no worker asked the model\n{run}");
    for (line, guidance) in &workers {
        assert!(
            from_source(guidance, USER_SOURCE)
                .is_some_and(|text| text.contains("keep functions short")),
            "the worker request {line:?} carried no memory: {guidance:?}"
        );
    }
}

/// The scenario's user memory, two items, and the project's, one.
fn taught_both(scenario: &Scenario) {
    std::fs::write(user_memory(scenario), "- use tabs\n- keep answers short\n").unwrap();
    std::fs::write(
        project_memory(scenario),
        "- run cargo fmt (session s-1, 2026-12-08)\n",
    )
    .unwrap();
}

#[test]
fn memory_list_shows_the_taught_items_in_text_and_json() {
    let scenario = Scenario::start(append_marker);
    taught_both(&scenario);

    let text = scenario.cli(&["memory", "list"], READ_DEADLINE);
    let json = scenario.cli(&["--output", "json", "memory", "list"], READ_DEADLINE);

    assert_eq!(text.code, Some(0), "{text}");
    assert!(
        text.stdout.contains(
            "Taught memory (remove one with /memory remove <n> in a chat):\n  1. [user] use tabs\n  2. [user] keep answers short\n  3. [project] run cargo fmt (session s-1, 2026-12-08)"
        ),
        "{text}"
    );
    assert_eq!(json.code, Some(0), "{json}");
    let taught: Vec<serde_json::Value> = json
        .stdout
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .filter(|line| line["kind"] == "taught")
        .collect();
    assert_eq!(taught.len(), 3, "{json}");
    assert_eq!(taught[2]["scope"], "project");
    assert_eq!(taught[0]["number"], 1);
}

#[test]
fn memory_in_a_resumed_chat_lists_and_removes_an_item_by_its_number() {
    let scenario = Scenario::start(append_marker);
    taught_both(&scenario);
    let started = scenario.cli(
        &[
            "ask",
            "--yes",
            "--output",
            "json",
            "--timeout",
            ASK_TIMEOUT_SECS,
            "hello",
        ],
        ASK_DEADLINE,
    );
    assert_eq!(started.code, Some(0), "{started}");
    let session = started.json()["session"]
        .as_str()
        .unwrap_or_else(|| panic!("no session\n{started}"))
        .to_owned();

    let run = scenario.cli_typed(
        &["chat", "--resume", &session],
        "/memory\n/memory remove 1\n/exit\n",
        ASK_DEADLINE,
    );

    assert_eq!(
        run.code,
        Some(0),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert!(run.stdout.contains("1. [user] use tabs"), "{run}");
    assert!(run.stdout.contains("3. [project] run cargo fmt"), "{run}");
    assert!(run.stdout.contains("Removed [user] use tabs"), "{run}");
    assert_eq!(
        std::fs::read_to_string(user_memory(&scenario)).unwrap(),
        "- keep answers short\n",
        "only the item removed is gone"
    );
}

#[test]
fn the_in_process_chat_lists_the_users_own_memory() {
    let scenario = Scenario::start(append_marker);
    std::fs::write(user_memory(&scenario), "- use tabs\n").unwrap();
    let base_url = scenario.model.base_url();

    let run = scenario.cli_typed(
        &[
            "chat",
            "--provider",
            "stub",
            "--base-url",
            &base_url,
            "--model",
            "stub",
            "--api-key",
            "stub-key",
        ],
        "/memory\n/exit\n",
        ASK_DEADLINE,
    );

    assert_eq!(run.code, Some(0), "{run}");
    assert!(
        run.stdout.contains("1. [user] use tabs"),
        "the in-process chat reads ~/.koteli/MEMORY.md (I-093 D22)\n{run}"
    );
}
