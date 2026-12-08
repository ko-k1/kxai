//! Taught memory, linked (I-093 S2, [ADR-0019]): a turn's `remember` call
//! writes its item to the user's or the project's `MEMORY.md`; a new session,
//! after a daemon restart, and a delegated worker get both files as
//! untrusted guidance after `AGENTS.md`; a line the user deletes is gone from
//! the next turn; an unknown scope is refused and writes nothing
//! ([testing strategy]).
//!
//! [ADR-0019]: ../../../../docs/adr/0019-taught-memory.md
//! [testing strategy]: ../../../../docs/quality/testing-strategy.md#linked-tests

use std::path::PathBuf;

use super::{TWO_GROUPS, append_marker, ask};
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
    let scenario = Scenario::start(append_marker);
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
