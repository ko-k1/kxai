//! A turn does not replace a file that changed since its conversation last
//! read or wrote it, linked (I-103 S12c): what an earlier turn read is known
//! to the next one, to a fork, and after a daemon restart, and the write is
//! refused until the file is read again ([testing strategy]).
//!
//! [testing strategy]: ../../../../docs/quality/testing-strategy.md#linked-tests

use super::fixture_model::{COMMAND_PREFIX, READ_PROMPT, REPLACE_PROMPT};
use super::{ASK_DEADLINE, append_marker};
use crate::harness::{Run, Scenario, UTIL_RS};

const FILE: &str = "src/util.rs";

/// Send `prompt` as the next turn of `session`, as `koteli-cli chat` does.
fn say(scenario: &Scenario, session: &str, prompt: &str) -> Run {
    let run = scenario.cli_typed(
        &["chat", "--resume", session, "--yes"],
        &format!("{prompt}\n"),
        ASK_DEADLINE,
    );
    assert_eq!(
        run.code,
        Some(0),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    run
}

/// A new session whose one turn read [`FILE`].
fn session_that_read_the_file(scenario: &Scenario) -> String {
    let read = super::ask(scenario, &format!("{READ_PROMPT} {FILE}"));
    assert!(
        read.stdout.contains(COMMAND_PREFIX) && read.stdout.contains("pub fn helper"),
        "the turn read the file\n{read}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    let list = scenario.cli(
        &["--output", "json", "session", "list"],
        super::READ_DEADLINE,
    );
    let listed = list.stdout.lines().next().expect("a session");
    let summary: serde_json::Value = serde_json::from_str(listed).expect("a session summary");
    summary["session_id"].as_str().expect("its id").to_owned()
}

fn on_disk(scenario: &Scenario) -> String {
    std::fs::read_to_string(scenario.project().join(FILE)).expect("the file")
}

/// Replacing [`FILE`] in `session` is refused and leaves it as it is.
fn assert_refused(scenario: &Scenario, session: &str) {
    let before = on_disk(scenario);
    let refused = say(scenario, session, &format!("{REPLACE_PROMPT} {FILE} mine"));
    assert!(
        refused.stdout.contains(&format!(
            "{FILE} changed since this conversation last read or wrote it, so nothing was written"
        )),
        "{refused}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert_eq!(on_disk(scenario), before, "nothing was written");
}

/// Live in I-103 S12 (P23): a session read a file in one turn, its fork
/// changed it, and the session's next turn replaced it from the old text, so
/// the fork's change was lost and nothing said so.
#[test]
fn a_file_a_fork_changed_is_not_replaced_from_an_earlier_turns_read() {
    let scenario = Scenario::start(append_marker);
    let source = session_that_read_the_file(&scenario);
    let forked = || {
        let copy = scenario.fork_session(&source, None).expect("forked");
        copy.session_id
    };
    let (fork, second_fork) = (forked(), forked());

    let changed = say(
        &scenario,
        &fork,
        &format!("{REPLACE_PROMPT} {FILE} the-forks"),
    );
    assert!(
        changed.stdout.contains(&format!("wrote 1 lines to {FILE}")),
        "nothing changed the file since its source read it\n{changed}"
    );
    assert_eq!(on_disk(&scenario), "the-forks\n");

    assert_refused(&scenario, &source);
    // A copy knows what its source read, though it read nothing itself.
    assert_refused(&scenario, &second_fork);

    let read = say(&scenario, &source, &format!("{READ_PROMPT} {FILE}"));
    assert!(read.stdout.contains("the-forks"), "{read}");
    let written = say(
        &scenario,
        &source,
        &format!("{REPLACE_PROMPT} {FILE} the-sources"),
    );
    assert!(
        written.stdout.contains(&format!("wrote 1 lines to {FILE}")),
        "{written}"
    );
    assert_eq!(on_disk(&scenario), "the-sources\n");
}

/// What a conversation read is stored with it when the turn ends: a daemon
/// killed and started again refuses the write as well.
#[test]
fn a_restarted_daemon_knows_what_a_conversation_read() {
    let mut scenario = Scenario::start(append_marker);
    let session = session_that_read_the_file(&scenario);

    scenario.restart_daemon();
    let edited = format!("{UTIL_RS}// the user's line\n");
    std::fs::write(scenario.project().join(FILE), edited).unwrap();

    assert_refused(&scenario, &session);
}
