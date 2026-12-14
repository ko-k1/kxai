//! A default chat turn's commands and writes in the project, linked (I-098
//! S4, ADR-0025 Decisions 1–4): `bash` runs in the project, so its git
//! repository and build output are there and a second build is warm; writes
//! land as they are made, and `/undo` takes back what a turn's command
//! wrote, refused after a later edit; an agent's command is held to its
//! part's files; with `run_coding_task` on, turns stage as before
//! ([testing strategy]).
//!
//! [testing strategy]: ../../../../docs/quality/testing-strategy.md#linked-tests

use std::process::Command;

use super::fixture_model::{COMMAND_PREFIX, PARTS_PROMPT, RUN_PROMPT};
use super::{MARKER, append_marker, ask, settled_session, turn};
use crate::harness::{Scenario, UTIL_RS};

/// Make the scenario's project a git repository whose one commit holds its
/// files, as a user's project is.
fn commit_all(scenario: &Scenario) {
    let commit: [&[&str]; 3] = [
        &["init", "--quiet"],
        &["add", "--all"],
        &[
            "-c",
            "user.name=fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "--quiet",
            "-m",
            "fixture",
        ],
    ];
    for args in commit {
        let status = Command::new("git")
            .args(args)
            .current_dir(scenario.project())
            .env("HOME", scenario.home())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .status()
            .expect("run git");
        assert!(status.success(), "git {args:?} failed");
    }
}

fn read(scenario: &Scenario, path: &str) -> Option<String> {
    std::fs::read_to_string(scenario.project().join(path)).ok()
}

/// ADR-0025 Decision 1: a command sees the project as it is, the turn's
/// earlier write and the project's git included, and what it builds stays
/// for the next command.
#[test]
fn a_command_runs_in_the_project_with_its_git_and_a_warm_build() {
    let scenario = Scenario::start(append_marker);
    commit_all(&scenario);
    let wrote = ask(&scenario, "WRITE: src/util.rs");
    assert_eq!(wrote.code, Some(0), "{wrote}");

    let status = ask(
        &scenario,
        &format!(
            "{RUN_PROMPT} git status --porcelain && CARGO_TARGET_DIR=target cargo build --offline --quiet && echo built"
        ),
    );
    assert!(
        status.stdout.contains(COMMAND_PREFIX)
            && status.stdout.contains("M src/util.rs")
            && status.stdout.contains("built"),
        "git in the project shows the write, and the build ran\n{status}\ndaemon log:\n{}",
        scenario.daemon_log()
    );

    let again = ask(
        &scenario,
        &format!("{RUN_PROMPT} CARGO_TARGET_DIR=target cargo build --offline -v"),
    );
    assert!(
        again.stdout.contains("Fresh fixture"),
        "the second build reuses the first's output\n{again}"
    );
}

/// ADR-0025 Decision 3: `/undo` takes back what a command wrote, from the
/// snapshots around it; a file edited since the turn makes it refuse before
/// anything is written.
#[test]
fn undo_takes_back_a_commands_writes_and_is_refused_after_a_later_edit() {
    let scenario = Scenario::start(append_marker);
    let conversation = "01a26000-0000-7000-8000-000000000981";
    let session = scenario.start_turn_session(turn(
        conversation,
        Vec::new(),
        &format!(
            "{RUN_PROMPT} mkdir -p notes && echo made > notes/made.txt && echo '// more' >> src/util.rs"
        ),
    ));
    settled_session(&scenario, 0);
    assert_eq!(read(&scenario, "notes/made.txt").as_deref(), Some("made\n"));
    let changed = read(&scenario, "src/util.rs").expect("src/util.rs");
    assert_eq!(changed, format!("{UTIL_RS}// more\n"), "the write landed");

    let util = scenario.project().join("src/util.rs");
    std::fs::write(&util, "// the user's edit\n").unwrap();
    let refused = scenario.undo_turn(conversation, &session);
    assert!(refused.is_err(), "an undo over a later edit is refused");
    assert_eq!(
        read(&scenario, "notes/made.txt").as_deref(),
        Some("made\n"),
        "a refused undo writes nothing"
    );

    std::fs::write(&util, &changed).unwrap();
    scenario
        .undo_turn(conversation, &session)
        .unwrap_or_else(|error| {
            panic!(
                "undo refused: {error}\ndaemon log:\n{}",
                scenario.daemon_log()
            )
        });
    assert_eq!(read(&scenario, "notes/made.txt"), None);
    assert_eq!(read(&scenario, "src/util.rs").as_deref(), Some(UTIL_RS));
}

/// ADR-0024 Decision 4, in place: an agent's command that changed a file
/// outside its part keeps none of its changes, and the agent is told so.
#[test]
fn an_agents_command_outside_its_files_is_not_kept() {
    let scenario = Scenario::start(append_marker);

    let run = ask(
        &scenario,
        &format!("{PARTS_PROMPT} notes/a.md !notes/outside.md | notes/b.md"),
    );

    assert_eq!(
        run.code,
        Some(0),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert_eq!(read(&scenario, "notes/a.md").as_deref(), Some(MARKER));
    assert_eq!(read(&scenario, "notes/b.md").as_deref(), Some(MARKER));
    assert_eq!(
        read(&scenario, "notes/outside.md"),
        None,
        "the command's write outside the agent's files was put back"
    );
    let results: Vec<String> = scenario
        .model
        .requests()
        .into_iter()
        .flat_map(|request| request.tool_results)
        .collect();
    assert!(
        results.iter().any(|result| result
            .contains("none of this command's changes were kept: it changed notes/outside.md")),
        "the agent was not told: {results:?}"
    );
}

/// The user's choice for I-098 S4: with `run_coding_task` on, a chat
/// turn's command runs in a copy of the project as before, where the
/// project's git repository is not.
#[test]
fn with_run_coding_task_a_command_runs_in_a_copy_as_before() {
    let scenario = Scenario::delegating(append_marker);
    commit_all(&scenario);

    let status = ask(&scenario, &format!("{RUN_PROMPT} git status --porcelain"));

    assert!(
        status.stdout.contains(COMMAND_PREFIX) && status.stdout.contains("not a git repository"),
        "{status}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
}
