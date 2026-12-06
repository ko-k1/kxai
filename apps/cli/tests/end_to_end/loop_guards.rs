//! The chat turn's loop guards, linked (I-087 S5): a model that repeats one
//! tool call is refused the third and stopped, and a turn that reaches the
//! turn limit keeps what it wrote; either way the turn ends with an answer
//! naming why, and `ask` exits 0 (D9–D11) ([testing strategy]).
//!
//! [testing strategy]: ../../../../docs/quality/testing-strategy.md#linked-tests

use super::fixture_model::{CHAT_WRITE, LIMIT_PROMPT, REPEAT_PROMPT};
use super::{all_tasks, append_marker, ask};
use crate::harness::{Run, Scenario};

/// Asserts the turn ended with `ask` exit 0, `path` holds the turn's write,
/// and no task started.
fn assert_kept(scenario: &Scenario, run: &Run, path: &str) {
    assert_eq!(
        run.code,
        Some(0),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert_eq!(
        std::fs::read_to_string(scenario.project().join(path)).ok(),
        Some(CHAT_WRITE.to_owned()),
        "the turn's write was not kept\n{run}"
    );
    let tasks = all_tasks(scenario);
    assert!(tasks.is_empty(), "a task started: {tasks:?}");
}

/// F1, live on LM Studio: one identical `bash` call ran ~240 times until
/// the turn limit, and the fix made before it was lost.
#[test]
fn a_model_that_repeats_a_call_is_stopped_and_its_write_kept() {
    let scenario = Scenario::start(append_marker);

    let run = ask(&scenario, &format!("{REPEAT_PROMPT} notes/loop.md"));

    assert_kept(&scenario, &run, "notes/loop.md");
    // WHY seven reads: two run, the third is refused, and five refused
    // rounds in a row stop the turn (MAX_FAILED_TOOL_ROUNDS).
    let mut expected = vec!["chat writes \"notes/loop.md\"".to_owned()];
    expected.extend(std::iter::repeat_n(
        "chat reads \"notes/loop.md\"".to_owned(),
        7,
    ));
    assert_eq!(scenario.model.seen(), expected, "{run}");
    assert!(
        run.stdout.contains("5 rounds")
            && run
                .stdout
                .contains("not run: the same `read_file` call, with the same arguments"),
        "{run}"
    );
}

/// F2: a turn that reached the turn limit was rolled back and failed, so a
/// correct, checked change was lost and `ask` exited 1.
#[test]
fn a_turn_at_the_turn_limit_keeps_its_write_and_says_so() {
    let scenario = Scenario::start(append_marker);

    let run = ask(&scenario, &format!("{LIMIT_PROMPT} notes/limit.md"));

    assert_kept(&scenario, &run, "notes/limit.md");
    // WHY 250: `max_turns` 50 times the first chunk and 4 continuations.
    assert_eq!(scenario.model.seen().len(), 250, "{run}");
    assert!(
        run.stdout
            .contains("Stopped: this turn reached its limit of 250 model turns")
            && run.stdout.contains("say \"go on\" to continue"),
        "{run}"
    );
}
