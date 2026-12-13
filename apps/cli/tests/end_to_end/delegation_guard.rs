//! The delegation guard, linked (I-087 S3): a chat turn's `run_coding_task`
//! whose targets are one file, or files the plan's coupling joins into one
//! group, is refused before any task starts, naming the files and what
//! joins them; targets in two groups that use nothing of each other are
//! delegated and merge ([testing strategy]).
//!
//! [testing strategy]: ../../../../docs/quality/testing-strategy.md#linked-tests

use super::{MARKER, READ_DEADLINE, TWO_GROUPS, append_marker, ask, root_task};
use crate::harness::{Run, Scenario, UTIL_RS};

/// The line `ask` shows for the turn's refused delegation.
fn refusal(run: &Run) -> &str {
    run.stderr
        .lines()
        .find(|line| line.starts_with("✗ run_coding_task: "))
        .unwrap_or_else(|| panic!("the delegation was not refused\n{run}"))
}

/// Asserts the turn went on after its refusal, no task exists, and
/// `src/util.rs` is as the project had it.
fn assert_nothing_ran(scenario: &Scenario, run: &Run) {
    // WHY 0: a refusal is the tool's answer, so the turn goes on and its
    // model answers; only a denied confirmation fails the command.
    assert_eq!(
        run.code,
        Some(0),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    let tasks = scenario.cli(&["task", "list"], READ_DEADLINE);
    assert!(
        tasks.stdout.contains("No tasks."),
        "a refused delegation made a task\n{tasks}"
    );
    assert_eq!(
        std::fs::read_to_string(scenario.project().join("src/util.rs")).unwrap(),
        UTIL_RS,
        "a refused delegation changed the project"
    );
}

#[test]
fn a_delegation_of_one_file_is_refused_and_starts_no_task() {
    let scenario = Scenario::delegating(append_marker);

    let run = ask(&scenario, "TARGETS: src/util.rs");

    assert!(
        refusal(&run)
            .contains("the coding task was refused: its only target, `src/util.rs`, is one file"),
        "{run}"
    );
    assert!(
        refusal(&run).contains("Make it yourself in this turn with the file tools"),
        "{run}"
    );
    assert_nothing_ran(&scenario, &run);
}

/// `src/lib.rs` calls `util::helper`, so the code graph the plan reads
/// joins the two files.
#[test]
fn a_delegation_of_files_that_use_each_other_is_refused_naming_the_use() {
    let scenario = Scenario::delegating(append_marker);

    let run = ask(&scenario, "TARGETS: src/lib.rs src/util.rs");

    assert!(
        refusal(&run).contains(
            "its targets `src/lib.rs`, `src/util.rs` must change together \
             (`src/lib.rs` uses `src/util.rs`)"
        ),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert_nothing_ran(&scenario, &run);
}

/// A manifest and the new source it builds validate only together (I-083
/// R2), so they are one group whatever the code graph found.
#[test]
fn a_new_binary_and_its_manifest_are_refused_as_one_group() {
    let scenario = Scenario::delegating(append_marker);

    let run = ask(&scenario, "TARGETS: Cargo.toml src/bin/qol.rs");

    assert!(
        refusal(&run).contains(
            "its targets `Cargo.toml`, `src/bin/qol.rs` must change together \
             (`Cargo.toml` builds `src/bin/qol.rs`)"
        ),
        "{run}"
    );
    assert_nothing_ran(&scenario, &run);
    assert!(
        !scenario.project().join("src/bin/qol.rs").exists(),
        "a refused delegation wrote the new binary"
    );
}

#[test]
fn independent_groups_are_delegated_and_merge() {
    let scenario = Scenario::delegating(append_marker);

    let run = ask(&scenario, TWO_GROUPS);

    assert_eq!(
        run.code,
        Some(0),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert!(
        !run.stderr.contains("✗ run_coding_task"),
        "independent groups were refused\n{run}"
    );
    assert_eq!(root_task(&scenario)["state"], "Merged", "{run}");
    assert_eq!(
        std::fs::read_to_string(scenario.project().join("src/util.rs")).unwrap(),
        format!("{UTIL_RS}{MARKER}")
    );
    assert_eq!(
        std::fs::read_to_string(scenario.project().join("notes/a.md")).unwrap(),
        MARKER
    );
}
