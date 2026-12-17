//! The chat turn's loop guards, linked (I-087 S5, I-098 A5): a model that
//! repeats one tool call is refused the third and every later one, and a
//! turn that reaches the turn limit keeps what it wrote; the turn ends with
//! an answer naming why, and `ask` exits 0 (D9–D11). I-100 S1: the turn's
//! last allowed call asks the model for text, and that answer comes before
//! the limit's message ([testing strategy]).
//!
//! [testing strategy]: ../../../../docs/quality/testing-strategy.md#linked-tests

use super::fixture_model::{CHAT_WRITE, LAST_ANSWER_PREFIX, LIMIT_PROMPT, REPEAT_PROMPT};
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
/// the turn limit, and the fix made before it was lost. I-098 A5: the
/// repeats are refused unrun and the turn goes on to its limit, where it
/// answers; five refused rounds no longer end it with only the stop notice.
#[test]
fn a_model_that_repeats_a_call_is_refused_to_the_turn_limit_and_its_write_kept() {
    let scenario = Scenario::start(append_marker);

    let run = ask(&scenario, &format!("{REPEAT_PROMPT} notes/loop.md"));

    assert_kept(&scenario, &run, "notes/loop.md");
    // WHY 248 reads: the write, then a read on each of the turn's model
    // turns but its last (`max_turns` 50 times the first chunk and 4
    // continuations, 250); two run, the rest are refused. The 250th asks
    // for text, so the turn answers (I-100 S1).
    let mut expected = vec!["chat writes \"notes/loop.md\"".to_owned()];
    expected.extend(std::iter::repeat_n(
        "chat reads \"notes/loop.md\"".to_owned(),
        248,
    ));
    expected.push("answers without tools".to_owned());
    assert_eq!(scenario.model.seen(), expected, "{run}");
    // WHY stdout and stderr: `ask` prints the answer on stdout and each
    // call's line on stderr.
    assert!(
        run.stdout.contains(&format!(
            "{LAST_ANSWER_PREFIX}249\n\nStopped: this turn reached its limit of 250 model turns"
        )),
        "the model's last answer, then the limit's message\n{run}"
    );
    assert_eq!(
        run.stderr
            .matches("not run: the same `read_file` call, with the same arguments")
            .count(),
        246,
        "{run}"
    );
    assert!(!run.stdout.contains("every tool call failed"), "{run}");
}

/// F2: a turn that reached the turn limit was rolled back and failed, so a
/// correct, checked change was lost and `ask` exited 1.
#[test]
fn a_turn_at_the_turn_limit_keeps_its_write_and_says_so() {
    let scenario = Scenario::start(append_marker);

    let run = ask(&scenario, &format!("{LIMIT_PROMPT} notes/limit.md"));

    assert_kept(&scenario, &run, "notes/limit.md");
    // WHY 250: `max_turns` 50 times the first chunk and 4 continuations;
    // the last asks for text (I-100 S1).
    let seen = scenario.model.seen();
    assert_eq!(seen.len(), 250, "{run}");
    assert_eq!(
        seen.last().map(String::as_str),
        Some("answers without tools")
    );
    assert!(
        run.stdout.contains(&format!(
            "{LAST_ANSWER_PREFIX}249\n\nStopped: this turn reached its limit of 250 model turns"
        )) && run.stdout.contains("say \"go on\" to continue"),
        "{run}"
    );
}
