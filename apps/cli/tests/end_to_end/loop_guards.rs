//! The chat turn's loop guards, linked (I-087 S5, I-098 A5): a model that
//! repeats one tool call is refused the third and every later one, and a
//! turn that reaches the turn limit keeps what it wrote; the turn ends with
//! an answer naming why, and `ask` exits 0 (D9–D11). I-100 S1: the turn's
//! last allowed call asks the model for text, and that answer comes before
//! the limit's message; S2: three refused repeats in a row bring that call
//! forward. I-103 S12d: calls that take turns are repeats too
//! ([testing strategy]).
//!
//! [testing strategy]: ../../../../docs/quality/testing-strategy.md#linked-tests

use super::fixture_model::{
    CHAT_WRITE, LAST_ANSWER_PREFIX, LIMIT_PROMPT, REPEAT_PROMPT, TURNS_PROMPT,
};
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
/// repeats are refused unrun; five refused rounds no longer end the turn
/// with only the stop notice. I-100 S2: after three refusals in a row the
/// turn's next call is its last, asking for text, and the turn answers.
#[test]
fn a_model_that_repeats_a_call_is_refused_then_answers_and_its_write_kept() {
    let scenario = Scenario::start(append_marker);

    let run = ask(&scenario, &format!("{REPEAT_PROMPT} notes/loop.md"));

    assert_kept(&scenario, &run, "notes/loop.md");
    // WHY 5 reads: the write, then two reads that run and three refused;
    // the next request asks for text.
    let mut expected = vec!["chat writes \"notes/loop.md\"".to_owned()];
    expected.extend(std::iter::repeat_n(
        "chat reads \"notes/loop.md\"".to_owned(),
        5,
    ));
    expected.push("answers without tools".to_owned());
    assert_eq!(scenario.model.seen(), expected, "{run}");
    // WHY stdout and stderr: `ask` prints the answer on stdout and each
    // call's line on stderr.
    assert!(
        run.stdout.contains(&format!(
            "{LAST_ANSWER_PREFIX}6\n\nStopped: this turn kept repeating tool calls, \
             refused 3 times in a row."
        )),
        "the model's last answer, then why the turn stopped\n{run}"
    );
    assert_eq!(
        run.stderr
            .matches("not run: the same `read_file` call, with the same arguments")
            .count(),
        3,
        "{run}"
    );
    assert!(!run.stdout.contains("every tool call failed"), "{run}");
}

/// I-103 S12d, live on LM Studio: two searches took turns, neither one twice
/// in a row, to the limit of 250 model calls (1,468 s, 8.75M tokens). Once
/// both came twice with nothing new between, both are refused, and the turn
/// answers with its write kept.
#[test]
fn a_model_whose_calls_take_turns_is_refused_then_answers_and_its_write_kept() {
    let scenario = Scenario::start(append_marker);

    let run = ask(&scenario, &format!("{TURNS_PROMPT} notes/turns.md"));

    assert_kept(&scenario, &run, "notes/turns.md");
    // WHY 8 reads: five run, since the first read of `src/lib.rs` was new
    // and the other file came once before it, then three are refused; the
    // next request asks for text.
    let reads = ["chat reads \"notes/turns.md\"", "chat reads \"src/lib.rs\""];
    let expected: Vec<&str> = std::iter::once("chat writes \"notes/turns.md\"")
        .chain(reads.into_iter().cycle().take(8))
        .chain(["answers without tools"])
        .collect();
    assert_eq!(scenario.model.seen(), expected, "{run}");
    assert!(
        run.stdout.contains(&format!(
            "{LAST_ANSWER_PREFIX}9\n\nStopped: this turn kept repeating tool calls, \
             refused 3 times in a row."
        )),
        "the model's last answer, then why the turn stopped\n{run}"
    );
    assert_eq!(
        run.stderr
            .matches("times, and every call since only repeated earlier ones")
            .count(),
        3,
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
