//! What a status says, linked: a merged task's records read as the real
//! daemon and CLI show them, in the words the user chose for I-082 S4 — a
//! change applied to the working tree, claims recorded rather than passed,
//! and one task's cost ([testing strategy]).
//!
//! [testing strategy]: ../../../../docs/quality/testing-strategy.md#linked-tests

use super::{READ_DEADLINE, TWO_GROUPS, append_marker, ask, root_task};
use crate::harness::Scenario;

/// A merged task's id, after a delegation the fixture model merges.
fn merged_task(scenario: &Scenario) -> String {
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

/// The value of a `task status` table row, by field name.
fn row<'a>(text: &'a str, field: &str) -> &'a str {
    text.lines()
        .find(|line| line.split('|').map(str::trim).any(|cell| cell == field))
        .unwrap_or_else(|| panic!("no {field} row:\n{text}"))
}

#[test]
fn a_merged_task_says_applied_to_the_working_tree_and_its_claims_recorded() {
    let scenario = Scenario::delegating(append_marker);

    let id = merged_task(&scenario);

    let status = scenario.cli(&["task", "status", &id], READ_DEADLINE);
    assert_eq!(status.code, Some(0), "{status}");
    let attempt = row(&status.stdout, "Attempt 1");
    assert!(
        attempt.contains("applied to the working tree") && !attempt.contains("committed"),
        "the attempt does not say applied\n{status}"
    );
    let claims = row(&status.stdout, "Check Claims");
    assert!(
        claims.contains("recorded (") && !claims.contains("passed"),
        "the claims check reads as a pass\n{status}"
    );
    // WHY the wire keeps its word: scripts reading `--output json` see no
    // change.
    let json = scenario.cli(&["--output", "json", "task", "status", &id], READ_DEADLINE);
    assert!(
        json.stdout.contains("\"outcome\": \"committed\""),
        "the wire outcome changed\n{json}"
    );
}

#[test]
fn a_delegations_ask_stream_shows_each_step_not_only_the_first() {
    let scenario = Scenario::delegating(append_marker);

    let run = ask(&scenario, TWO_GROUPS);

    assert_eq!(run.code, Some(0), "{run}");
    let steps: Vec<&str> = run
        .stderr
        .lines()
        .filter(|line| line.contains("🔁 Agent"))
        .collect();
    assert!(
        steps.len() > 1 && run.stderr.contains("-> running"),
        "the stream shows only the first lifecycle step\n{run}"
    );
    assert!(
        run.stderr.lines().any(|line| line.starts_with("⚙ ")),
        "the tool marker is not on its own line\n{run}"
    );
}

#[test]
fn task_cost_names_one_tasks_cost_and_refuses_an_unknown_id() {
    let scenario = Scenario::delegating(append_marker);
    let id = merged_task(&scenario);

    let cost = scenario.cli(&["task", "cost", &id], READ_DEADLINE);

    assert_eq!(cost.code, Some(0), "{cost}");
    assert!(row(&cost.stdout, "Task ID").contains(&id), "{cost}");
    assert!(
        row(&cost.stdout, "Attempt 1").contains("applied to the working tree"),
        "{cost}"
    );
    let unknown = scenario.cli(
        &["task", "cost", "00000000-0000-4000-8000-000000000000"],
        READ_DEADLINE,
    );
    assert_ne!(
        unknown.code,
        Some(0),
        "an unknown task has a cost\n{unknown}"
    );
    assert!(unknown.stdout.is_empty(), "{unknown}");
}
