//! Asking to check the project, linked: an auto turn runs the project's
//! own checks through `run_checks` and answers with what they found, with
//! no task and `ask` exiting 0, whether the checks pass or fail (I-085 S3,
//! [testing strategy]).
//!
//! [testing strategy]: ../../../../docs/quality/testing-strategy.md#linked-tests

use super::{READ_DEADLINE, append_marker, ask};
use crate::fixture_model::CHECKED_PREFIX;
use crate::harness::{Scenario, UTIL_RS};

/// `src/util.rs` that does not compile: `helper` returns a string.
const BROKEN_UTIL_RS: &str = "pub fn helper(x: u32) -> u32 { \"x\" }\n";

fn assert_no_task(scenario: &Scenario) {
    // WHY the JSON: its empty list is the same on any daemon, where the
    // text of one without coding tasks says why it has none (I-101 M2).
    let tasks = scenario.cli(&["--output", "json", "task", "list"], READ_DEADLINE);
    assert_eq!(
        tasks.json(),
        serde_json::json!([]),
        "checking the project made a task\n{tasks}"
    );
}

#[test]
fn checking_a_broken_project_answers_with_the_failed_check() {
    let scenario = Scenario::start(append_marker);
    std::fs::write(scenario.project().join("src/util.rs"), BROKEN_UTIL_RS).unwrap();

    let run = ask(&scenario, "verify the workspace builds");

    assert_eq!(
        run.code,
        Some(0),
        "a failed check is the answer, not a failed turn\n{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert!(
        run.stdout.contains(&format!("{CHECKED_PREFIX}Result: "))
            && run.stdout.contains("(TypeCheck"),
        "the answer does not name the failed check\n{run}\nmodel saw: {:?}",
        scenario.model.seen()
    );
    assert!(
        scenario
            .model
            .seen()
            .iter()
            .any(|line| line == "chat runs checks"),
        "the turn did not run the checks: {:?}",
        scenario.model.seen()
    );
    assert_no_task(&scenario);
    assert_eq!(
        std::fs::read_to_string(scenario.project().join("src/util.rs")).unwrap(),
        BROKEN_UTIL_RS,
        "checking changed a file"
    );
}

#[test]
fn checking_a_sound_project_reads_every_check_as_passed() {
    let scenario = Scenario::start(append_marker);

    let run = ask(&scenario, "verify the workspace builds");

    assert_eq!(
        run.code,
        Some(0),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert!(
        run.stdout
            .contains(&format!("{CHECKED_PREFIX}Result: every check passed.")),
        "{run}\nmodel saw: {:?}",
        scenario.model.seen()
    );
    assert_no_task(&scenario);
    assert_eq!(
        std::fs::read_to_string(scenario.project().join("src/util.rs")).unwrap(),
        UTIL_RS
    );
    // WHY (I-103 S2): the turn names `run_checks` in `load_tools` and sends
    // its definition only after the call that loads it.
    let offered: Vec<(bool, bool)> = scenario
        .model
        .requests()
        .iter()
        .map(|request| {
            let has = |name: &str| request.tools.iter().any(|tool| tool == name);
            (has("load_tools"), has("run_checks"))
        })
        .collect();
    assert_eq!(
        offered,
        [(true, false), (true, true), (true, true)],
        "model saw: {:?}",
        scenario.model.seen()
    );
}
