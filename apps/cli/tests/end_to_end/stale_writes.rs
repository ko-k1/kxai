//! A turn does not replace a file that changed since its conversation last
//! read or wrote it (I-103 S12c), or that it never opened (S12e), linked:
//! what an earlier turn read is known to the next one, to a fork, and after a
//! daemon restart, and the write is refused until the file is read ([testing
//! strategy]).
//!
//! [testing strategy]: ../../../../docs/quality/testing-strategy.md#linked-tests

use koteli_application::project_context::ProjectContext;

use super::fixture_model::{COMMAND_PREFIX, READ_PROMPT, REPLACE_PROMPT, RUN_PROMPT};
use super::{ASK_DEADLINE, append_marker, settled_session, turn};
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

/// A new session whose one turn, asked `prompt`, was shown [`FILE`].
fn session_shown_the_file(scenario: &Scenario, prompt: &str) -> String {
    let shown = super::ask(scenario, &format!("{prompt} {FILE}"));
    assert!(
        shown.stdout.contains(COMMAND_PREFIX) && shown.stdout.contains("pub fn helper"),
        "the turn was shown the file\n{shown}\ndaemon log:\n{}",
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

const CHANGED: &str = "changed since this conversation last read or wrote it";
const UNREAD: &str = "exists and this conversation has not read it";

/// Replacing [`FILE`] in `session` is refused for `why` and leaves it as it
/// is.
fn assert_refused(scenario: &Scenario, session: &str, why: &str) {
    let before = on_disk(scenario);
    let refused = say(scenario, session, &format!("{REPLACE_PROMPT} {FILE} mine"));
    assert!(
        refused
            .stdout
            .contains(&format!("{FILE} {why}, so nothing was written")),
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
    let source = session_shown_the_file(&scenario, READ_PROMPT);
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

    assert_refused(&scenario, &source, CHANGED);
    // A copy knows what its source read, though it read nothing itself.
    assert_refused(&scenario, &second_fork, CHANGED);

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
    let session = session_shown_the_file(&scenario, READ_PROMPT);

    scenario.restart_daemon();
    let edited = format!("{UTIL_RS}// the user's line\n");
    std::fs::write(scenario.project().join(FILE), edited).unwrap();

    assert_refused(&scenario, &session, CHANGED);
}

/// [`FILE`] with a second line, which a program can take away or a command
/// leave out.
fn two_lines(scenario: &Scenario) -> String {
    let text = format!("{UTIL_RS}// its last line\n");
    std::fs::write(scenario.project().join(FILE), &text).unwrap();
    text
}

/// A command that shows a file whole reads it (I-103 S14), and that is stored
/// with the conversation: the next turn, after a restart of the daemon, does
/// not replace the file once another program has taken a line away, though
/// what is left was in what the command showed, and does while it holds what
/// was shown.
#[test]
fn a_file_a_command_showed_whole_is_replaced_until_it_changes() {
    let mut scenario = Scenario::start(append_marker);
    let shown = two_lines(&scenario);
    let session = session_shown_the_file(&scenario, &format!("{RUN_PROMPT} cat"));
    scenario.restart_daemon();

    std::fs::write(scenario.project().join(FILE), UTIL_RS).unwrap();
    assert_refused(&scenario, &session, CHANGED);

    std::fs::write(scenario.project().join(FILE), shown).unwrap();
    let written = say(
        &scenario,
        &session,
        &format!("{REPLACE_PROMPT} {FILE} mine"),
    );
    assert!(
        written.stdout.contains(&format!("wrote 1 lines to {FILE}")),
        "{written}"
    );
    assert_eq!(on_disk(&scenario), "mine\n");
}

/// A command that shows a part of a file is no read of it: the file is read
/// before it is replaced.
#[test]
fn a_file_a_command_showed_in_part_is_read_before_it_is_replaced() {
    let scenario = Scenario::start(append_marker);
    two_lines(&scenario);
    let session = session_shown_the_file(&scenario, &format!("{RUN_PROMPT} head -n 1"));

    assert_refused(&scenario, &session, UNREAD);

    say(&scenario, &session, &format!("{READ_PROMPT} {FILE}"));
    let written = say(
        &scenario,
        &session,
        &format!("{REPLACE_PROMPT} {FILE} mine"),
    );
    assert!(
        written.stdout.contains(&format!("wrote 1 lines to {FILE}")),
        "{written}"
    );
    assert_eq!(on_disk(&scenario), "mine\n");
}

/// The TUI's `@file` sends the file's whole text with the message, so the
/// turn has it and replaces the file without reading it again.
#[test]
fn a_file_attached_to_the_message_is_replaced_without_another_read() {
    let scenario = Scenario::start(append_marker);
    let project = ProjectContext::new(scenario.project());
    let attached = project.file_attachment(FILE, &mut 0).message;
    let mut asked = turn(
        "attached",
        Vec::new(),
        &format!("{REPLACE_PROMPT} {FILE} mine"),
    );
    asked
        .messages
        .push(koteli_protocol::ChatMessage::untrusted_user(
            attached.content,
            attached.source.expect("the attachment's source"),
        ));

    scenario.start_turn(asked);

    let said = settled_session(&scenario, 0);
    assert_eq!(
        on_disk(&scenario),
        "mine\n",
        "{said:?}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
}
