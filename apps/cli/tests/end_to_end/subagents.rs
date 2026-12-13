//! Change agents, linked (I-091 S3, ADR-0024): a chat turn's `agent` call
//! hands each part of a change to an agent of its own, on the real daemon
//! and the fixture model, and `run_coding_task` is gone from a default turn.

use std::time::{Duration, Instant};

use super::{ASK_DEADLINE, ASK_TIMEOUT_SECS, MARKER, READ_DEADLINE, append_marker, ask, turn};
use crate::fixture_model::{AGENTS_PREFIX, PARTS_PROMPT};
use crate::harness::{DELEGATING, Run, Scenario, UTIL_RS};

/// Two parts that use nothing of each other: the project's helper, and a
/// new note.
const TWO_PARTS: &str = "PARTS: src/util.rs | notes/a.md";

fn read(scenario: &Scenario, path: &str) -> Option<String> {
    std::fs::read_to_string(scenario.project().join(path)).ok()
}

fn assert_no_task(scenario: &Scenario) {
    let tasks = scenario.cli(&["task", "list"], READ_DEADLINE);
    assert!(
        tasks.stdout.contains("No tasks."),
        "change agents started a task\n{tasks}"
    );
}

/// The line `ask` printed for the `agent` call's error.
fn refusal(run: &Run) -> String {
    run.stderr
        .lines()
        .find(|line| line.starts_with("✗ agent: "))
        .unwrap_or_default()
        .to_owned()
}

/// Each change agent's brief, its user messages, once per agent.
///
/// WHY once: every later request of an agent carries its brief again.
fn briefs(scenario: &Scenario) -> Vec<Vec<String>> {
    let mut briefs: Vec<Vec<String>> = Vec::new();
    for messages in scenario.model.user_messages() {
        let is_brief = messages
            .first()
            .is_some_and(|first| first.contains("You are agent "));
        if is_brief && !briefs.iter().any(|brief| brief[0] == messages[0]) {
            briefs.push(messages);
        }
    }
    briefs
}

/// ADR-0024 Decisions 1, 3, 4, 5: on a provider that runs elsewhere, the
/// parts' agents run at once, each write is asked as the turn's are with
/// its agent named, each agent writes its own files into the turn's
/// changes, and one check ends the call, whose result the answer carries.
#[test]
fn two_parts_run_at_once_each_write_asked_by_its_agent_and_one_check_ends_them() {
    let scenario = Scenario::start(append_marker);

    let run = scenario.cli_typed(
        &[
            "ask",
            "--interactive",
            "--timeout",
            ASK_TIMEOUT_SECS,
            TWO_PARTS,
        ],
        "y\ny\ny\ny\ny\n",
        ASK_DEADLINE,
    );

    assert_eq!(
        run.code,
        Some(0),
        "{run}\nmodel saw: {:?}\ndaemon log:\n{}",
        scenario.model.seen(),
        scenario.daemon_log()
    );
    for asked in [
        "agent 1 (src/util.rs) asks to run write_file.",
        "agent 2 (notes/a.md) asks to run write_file.",
    ] {
        assert!(
            run.stderr.contains(asked),
            "no confirmation said {asked:?}\n{run}"
        );
    }
    assert_eq!(
        read(&scenario, "src/util.rs").as_deref(),
        Some(format!("{UTIL_RS}{MARKER}").as_str())
    );
    assert_eq!(read(&scenario, "notes/a.md").as_deref(), Some(MARKER));
    assert_eq!(
        scenario.model.agents_at_once(),
        2,
        "the agents did not run at once: {:?}",
        scenario.model.seen()
    );
    let answer = run
        .stdout
        .lines()
        .find(|line| line.starts_with(AGENTS_PREFIX));
    let answer = answer.unwrap_or_else(|| panic!("no answer to the agents\n{run}"));
    for expected in [
        "agent 1 (src/util.rs): changed src/util.rs",
        "agent 2 (notes/a.md): changed notes/a.md",
        "Result: every check passed.",
    ] {
        assert!(answer.contains(expected), "{expected:?} missing: {answer}");
    }
    assert_eq!(
        answer.matches("Checks of the project").count(),
        1,
        "one check ends the call: {answer}"
    );
    assert_no_task(&scenario);
}

/// ADR-0024 Decision 5: a model running on this machine answers one
/// request at a time, so its agents run one after the other, unless
/// `[subagents] local_at_once` raises it.
#[test]
fn on_a_local_model_agents_run_one_after_the_other_unless_raised() {
    for (config, expected) in [("", 1), ("[subagents]\nlocal_at_once = 2\n", 2)] {
        let scenario = Scenario::local(append_marker, config);

        let run = ask(&scenario, TWO_PARTS);

        assert_eq!(
            run.code,
            Some(0),
            "{config:?}: {run}\ndaemon log:\n{}",
            scenario.daemon_log()
        );
        assert_eq!(read(&scenario, "notes/a.md").as_deref(), Some(MARKER));
        assert_eq!(
            scenario.model.agents_at_once(),
            expected,
            "{config:?}: {:?}",
            scenario.model.seen()
        );
    }
}

/// ADR-0024 Decision 4: an agent writes only its part's files; a write to
/// another part's file is refused, and the other part's agent's write
/// stands.
#[test]
fn an_agent_reaching_past_its_files_is_refused() {
    let scenario = Scenario::start(append_marker);

    let run = ask(
        &scenario,
        &format!("{PARTS_PROMPT} notes/a.md +notes/b.md | notes/b.md"),
    );

    assert_eq!(
        run.code,
        Some(0),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert_eq!(read(&scenario, "notes/a.md").as_deref(), Some(MARKER));
    assert_eq!(
        read(&scenario, "notes/b.md").as_deref(),
        Some(MARKER),
        "only part 2's agent wrote notes/b.md"
    );
    let refused = scenario
        .model
        .requests()
        .into_iter()
        .flat_map(|request| request.tool_results)
        .any(|result| {
            result.contains("path 'notes/b.md' is not in the writable scope")
                && result.contains("may write: notes/a.md")
        });
    assert!(
        refused,
        "agent 1's write to notes/b.md was not refused: {:?}",
        scenario
            .model
            .requests()
            .into_iter()
            .flat_map(|request| request.tool_results)
            .collect::<Vec<_>>()
    );
}

/// ADR-0024 Decision 2: one part is the turn's own change, and two parts
/// naming one file would overwrite each other; both are refused before any
/// agent starts.
#[test]
fn one_part_or_a_file_in_two_parts_is_refused_and_changes_nothing() {
    let scenario = Scenario::start(append_marker);

    for (prompt, reason) in [
        (
            format!("{PARTS_PROMPT} src/util.rs"),
            "a change call needs two or more parts, and this one has 1",
        ),
        (
            format!("{PARTS_PROMPT} src/util.rs | src/util.rs notes/a.md"),
            "`src/util.rs` (parts 1 and 2) is named by more than one",
        ),
    ] {
        let run = ask(&scenario, &prompt);

        assert!(
            refusal(&run).contains(reason),
            "{prompt}: {run}\ndaemon log:\n{}",
            scenario.daemon_log()
        );
    }
    assert_eq!(read(&scenario, "src/util.rs").as_deref(), Some(UTIL_RS));
    assert_eq!(read(&scenario, "notes/a.md"), None);
    assert!(briefs(&scenario).is_empty(), "an agent started");
}

/// ADR-0024 Decision 2: coupled parts run, each brief naming the other
/// part's file its own uses or is used by.
#[test]
fn coupled_parts_run_each_brief_naming_what_it_shares() {
    let scenario = Scenario::start(append_marker);

    let run = ask(
        &scenario,
        &format!("{PARTS_PROMPT} src/lib.rs | src/util.rs"),
    );

    assert_eq!(
        run.code,
        Some(0),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert!(read(&scenario, "src/lib.rs").unwrap().ends_with(MARKER));
    assert!(read(&scenario, "src/util.rs").unwrap().ends_with(MARKER));
    let briefs = briefs(&scenario);
    assert_eq!(briefs.len(), 2, "{briefs:?}");
    for (own, shared) in [
        (
            "You are agent 1 of 2",
            "- `src/lib.rs` uses `src/util.rs`; part 2 changes `src/util.rs`",
        ),
        (
            "You are agent 2 of 2",
            "- `src/lib.rs` uses `src/util.rs`; part 1 changes `src/lib.rs`",
        ),
    ] {
        let brief = briefs
            .iter()
            .find(|brief| brief[0].contains(own))
            .unwrap_or_else(|| panic!("no brief for {own:?}: {briefs:?}"));
        assert!(
            brief.iter().any(|message| message.contains(shared)),
            "{own:?}'s brief does not say {shared:?}: {brief:?}"
        );
    }
}

/// ADR-0024 Decision 4: the agents' writes are the turn's, so one `/undo`
/// takes them all back.
#[test]
fn one_undo_takes_back_every_agents_writes() {
    let scenario = Scenario::start(append_marker);
    let conversation = "01a29100-0000-7000-8000-000000000415";

    let session = scenario.start_turn_session(turn(conversation, Vec::new(), TWO_PARTS));
    let started = Instant::now();
    while !scenario
        .model
        .seen()
        .iter()
        .any(|line| line == "chat answers the agents' result")
    {
        assert!(
            started.elapsed() < ASK_DEADLINE,
            "the agents never finished: {:?}\ndaemon log:\n{}",
            scenario.model.seen(),
            scenario.daemon_log()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    // WHY waited for: the turn commits after its model's last answer.
    let started = Instant::now();
    while read(&scenario, "notes/a.md").is_none() {
        assert!(
            started.elapsed() < READ_DEADLINE,
            "the turn never committed"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(
        read(&scenario, "src/util.rs").as_deref(),
        Some(format!("{UTIL_RS}{MARKER}").as_str())
    );

    let started = Instant::now();
    loop {
        match scenario.undo_turn(conversation, &session) {
            Ok(()) => break,
            // WHY again: the turn may still be closing when its files land.
            Err(error) if started.elapsed() < READ_DEADLINE => {
                eprintln!("undo not yet: {error}");
                std::thread::sleep(Duration::from_millis(200));
            }
            Err(error) => panic!("undo refused: {error}\n{}", scenario.daemon_log()),
        }
    }
    assert_eq!(read(&scenario, "src/util.rs").as_deref(), Some(UTIL_RS));
    assert_eq!(read(&scenario, "notes/a.md"), None);
}

/// ADR-0024 Decision 6: a default turn is offered `agent` and not
/// `run_coding_task`, which `[subagents] run_coding_task` brings back.
#[test]
fn run_coding_task_is_offered_only_under_its_setting() {
    for (scenario, offered) in [
        (Scenario::start(append_marker), false),
        (Scenario::configured(append_marker, DELEGATING), true),
    ] {
        let run = ask(&scenario, "hello");
        assert_eq!(run.code, Some(0), "{run}");

        let chat = scenario
            .model
            .requests()
            .into_iter()
            .find(|request| request.line.starts_with("chat answers"))
            .unwrap_or_else(|| panic!("no chat request: {:?}", scenario.model.seen()));
        assert!(chat.tools.contains(&"agent".to_owned()), "{:?}", chat.tools);
        assert_eq!(
            chat.tools.contains(&"run_coding_task".to_owned()),
            offered,
            "{:?}",
            chat.tools
        );
    }
}
