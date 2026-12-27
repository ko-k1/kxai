//! Subagents, linked (I-091 S2, S3, and S6, ADR-0024): a chat turn's
//! `agent` call hands a read to an explorer, or each part of a change to an
//! agent of its own, on the real daemon and the fixture model, and
//! `run_coding_task` is gone from a default turn; an agent is told to answer
//! at its budget, and its tokens are the turn's.

use std::time::{Duration, Instant};

use super::{ASK_DEADLINE, ASK_TIMEOUT_SECS, MARKER, READ_DEADLINE, append_marker, ask, turn};
use crate::fixture_model::{
    AGENTS_PREFIX, EXPLORER_ON_TOKENS, EXPLORER_WRITE, PARTS_PROMPT, PARTS_STRING_PROMPT,
    STALL_PART, SeenRequest,
};
use crate::harness::{DELEGATING, Run, Scenario, UTIL_RS};

/// Two parts that use nothing of each other: the project's helper, and a
/// new note.
const TWO_PARTS: &str = "PARTS: src/util.rs | notes/a.md";

fn read(scenario: &Scenario, path: &str) -> Option<String> {
    std::fs::read_to_string(scenario.project().join(path)).ok()
}

fn assert_no_task(scenario: &Scenario) {
    // WHY the JSON: its empty list is the same on any daemon, where the
    // text of one without coding tasks says why it has none (I-101 M2).
    let tasks = scenario.cli(&["--output", "json", "task", "list"], READ_DEADLINE);
    assert_eq!(
        tasks.json(),
        serde_json::json!([]),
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

/// The line `ask` printed for the turn's answer to its `agent` calls.
fn agents_answer(run: &Run) -> String {
    run.stdout
        .lines()
        .find(|line| line.starts_with(AGENTS_PREFIX))
        .unwrap_or_else(|| panic!("no answer to the agents\n{run}"))
        .to_owned()
}

/// The explorers' requests, by the fixture's line for them.
fn explorer_requests(scenario: &Scenario) -> Vec<SeenRequest> {
    scenario
        .model
        .requests()
        .into_iter()
        .filter(|request| request.line.starts_with("explorer "))
        .collect()
}

/// ADR-0024 Decisions 1 and 3: an explorer starts from the root's prompt
/// for it, not the conversation, reads with the reading tools only, and
/// its final answer is the call's result; what it read never enters the
/// root's request. Its steps show under the call, unasked.
#[test]
fn an_explorer_reads_in_a_context_of_its_own_and_its_answer_is_the_calls_result() {
    let scenario = Scenario::start(append_marker);

    // WHY interactive with nothing typed: a confirmation would read the
    // end of input as a denial, and the explorer would never run.
    let run = scenario.cli_typed(
        &[
            "ask",
            "--interactive",
            "--timeout",
            ASK_TIMEOUT_SECS,
            "EXPLORE: src/util.rs",
        ],
        "",
        ASK_DEADLINE,
    );

    assert_eq!(
        run.code,
        Some(0),
        "{run}\nmodel saw: {:?}\ndaemon log:\n{}",
        scenario.model.seen(),
        scenario.daemon_log()
    );
    assert!(!run.stderr.contains("[y/N]"), "an explorer is asked: {run}");
    let answer = agents_answer(&run);
    assert!(
        answer.contains("explored: read src/util.rs (1 lines)"),
        "{answer}"
    );
    let explorer = explorer_requests(&scenario);
    assert!(
        explorer.iter().any(|request| request
            .tool_results
            .iter()
            .any(|result| result.contains("fn helper"))),
        "the explorer never read the file: {explorer:?}"
    );
    for request in &explorer {
        for tool in ["read_file", "search_files", "grep_code"] {
            assert!(request.tools.iter().any(|t| t == tool), "{request:?}");
        }
        for tool in ["write_file", "edit_file", "bash", "agent", "run_checks"] {
            assert!(
                !request.tools.iter().any(|t| t == tool),
                "{tool}: {request:?}"
            );
        }
    }
    let root: Vec<SeenRequest> = scenario
        .model
        .requests()
        .into_iter()
        .filter(|request| request.tools.iter().any(|tool| tool == "load_tools"))
        .collect();
    let has_agent: Vec<bool> = root
        .iter()
        .map(|request| request.tools.iter().any(|tool| tool == "agent"))
        .collect();
    // I-103 S17: the turn's requests carry the tool once it loaded it.
    assert_eq!(
        has_agent,
        [false, true, true],
        "the tool loaded, the call, then the answer: {root:?}"
    );
    for request in &root {
        assert!(
            !request
                .tool_results
                .iter()
                .any(|result| result.contains("fn helper")),
            "what the explorer read reached the root: {request:?}"
        );
    }
    let briefs: Vec<Vec<String>> = scenario
        .model
        .user_messages()
        .into_iter()
        .filter(|messages| messages.iter().any(|m| m == "Read src/util.rs"))
        .collect();
    assert!(!briefs.is_empty(), "no explorer brief");
    for brief in &briefs {
        assert!(
            !brief.iter().any(|m| m.contains("EXPLORE:")),
            "the explorer saw the conversation: {brief:?}"
        );
    }
    assert!(
        run.stderr.contains("\n  read_file src/util.rs\n"),
        "the explorer's step is not shown under its call: {run}"
    );
    assert!(!run.stderr.contains("[task "), "{run}");
}

/// ADR-0024 Decisions 1 and 5: an explorer only reads; a write, a command,
/// or an `agent` call of its own is refused, and nothing changes.
/// I-091 S6: an explorer that reads on is told at its token budget to
/// answer from what it found; a tool call after that is not run, and its
/// answer is the call's result, saying it stopped. Live, one read for 23
/// minutes and 1.45M tokens.
#[test]
fn an_explorer_reading_on_is_told_at_its_budget_to_answer_from_what_it_found() {
    let scenario = Scenario::start(append_marker);

    let run = ask(&scenario, "EXPLORE: src/util.rs on");

    assert_eq!(
        run.code,
        Some(0),
        "{run}\nmodel saw: {:?}\ndaemon log:\n{}",
        scenario.model.seen(),
        scenario.daemon_log()
    );
    let answer = agents_answer(&run);
    // WHY 2 steps: at 100,000 tokens a request, its third request reaches
    // the 300,000-token budget, and that response's call is not run.
    assert!(
        answer.contains(
            "explored: read src/util.rs in 2 steps; refused: error: search_files was not run: \
             explorer reached its token budget"
        ),
        "{answer}"
    );
    assert!(
        run.stdout
            .contains("(The explorer stopped at its token budget.)"),
        "{run}"
    );
    assert_eq!(
        explorer_requests(&scenario).len(),
        4,
        "{:?}",
        scenario.model.seen()
    );
}

/// I-091 S6: the turn's tokens, as `koteli-cli chat` shows them when the
/// turn is done, hold its explorer's model calls; live, they held the
/// root's alone.
#[test]
fn a_turns_tokens_hold_its_agents_model_calls() {
    let scenario = Scenario::start(append_marker);
    let base_url = scenario.model.base_url();

    let run = scenario.cli_typed(
        &[
            "chat",
            "--provider",
            "stub",
            "--base-url",
            &base_url,
            "--model",
            "stub",
            "--api-key",
            "stub-key",
        ],
        "EXPLORE: src/util.rs on\n/exit\n",
        ASK_DEADLINE,
    );

    assert_eq!(run.code, Some(0), "{run}");
    let done = run
        .stdout
        .lines()
        .find(|line| line.contains("done ·"))
        .unwrap_or_else(|| panic!("no done line\n{run}"));
    // The explorer's four requests and the root's two, 15 tokens each.
    let tokens = 4 * EXPLORER_ON_TOKENS + 2 * 15;
    assert!(
        done.contains(&format!("{} tokens", koteli_protocol::tokens_label(tokens))),
        "{tokens} tokens: {done}"
    );
}

#[test]
fn an_explorer_is_refused_a_write_a_command_and_an_agent_of_its_own() {
    let scenario = Scenario::start(append_marker);

    let run = ask(
        &scenario,
        "EXPLORE: src/util.rs try:write_file try:bash try:agent",
    );

    assert_eq!(
        run.code,
        Some(0),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    let answer = agents_answer(&run);
    for refused in [
        "unknown tool: write_file",
        "unknown tool: bash",
        "unknown tool: agent",
    ] {
        assert!(answer.contains(refused), "{refused:?} missing: {answer}");
    }
    assert_eq!(read(&scenario, EXPLORER_WRITE), None);
    assert_eq!(read(&scenario, "src/util.rs").as_deref(), Some(UTIL_RS));
    assert_no_task(&scenario);
}

/// ADR-0024 Decisions 1 and 5: explore calls of one response run at the
/// same time on a provider that runs elsewhere, and one after the other on
/// a model running on this machine.
#[test]
fn explore_calls_run_at_once_and_one_at_a_time_on_a_local_model() {
    for (scenario, expected) in [
        (Scenario::start(append_marker), 2),
        (Scenario::local(append_marker, ""), 1),
    ] {
        let run = ask(&scenario, "EXPLORE: src/util.rs | src/lib.rs");

        assert_eq!(
            run.code,
            Some(0),
            "{run}\ndaemon log:\n{}",
            scenario.daemon_log()
        );
        let answer = agents_answer(&run);
        for read in ["read src/util.rs", "read src/lib.rs"] {
            assert!(answer.contains(read), "{read:?} missing: {answer}");
        }
        assert_eq!(
            scenario.model.agents_at_once(),
            expected,
            "{:?}",
            scenario.model.seen()
        );
    }
}

/// ADR-0024 Decision 4, for an explorer: a stopped turn stops it; it asks
/// its model nothing more.
#[test]
fn a_stopped_turn_stops_its_explorer() {
    let scenario = Scenario::start(append_marker);

    let run = scenario.cli(
        &[
            "ask",
            "--yes",
            "--timeout",
            "3",
            "EXPLORE: src/util.rs slow",
        ],
        ASK_DEADLINE,
    );

    assert_eq!(
        run.code,
        Some(3),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    // WHY a pause first: a request sent just before the stop may reach the
    // fixture after `ask` exits.
    std::thread::sleep(Duration::from_secs(1));
    let at_stop = explorer_requests(&scenario).len();
    assert!(
        at_stop >= 2,
        "the explorer was not running when the turn stopped: {:?}",
        scenario.model.seen()
    );
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(
        explorer_requests(&scenario).len(),
        at_stop,
        "the explorer went on after its turn stopped: {:?}",
        scenario.model.seen()
    );
}

/// ADR-0024 Decision 4, for change agents: a stopped turn stops them, and
/// keeps what they wrote, one agent done and one still running.
#[test]
fn a_stopped_turn_stops_its_change_agents_and_keeps_what_they_wrote() {
    let scenario = Scenario::start(append_marker);

    let run = scenario.cli(
        &[
            "ask",
            "--yes",
            "--timeout",
            "3",
            &format!("{PARTS_PROMPT} notes/a.md | notes/b.md {STALL_PART}"),
        ],
        ASK_DEADLINE,
    );

    assert_eq!(
        run.code,
        Some(3),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert!(run.stderr.contains("keeping what it changed"), "{run}");
    let stalled = |scenario: &Scenario| {
        scenario
            .model
            .requests()
            .into_iter()
            .filter(|request| request.line == "agent stalls after its write")
            .count()
    };
    assert_eq!(stalled(&scenario), 1, "{:?}", scenario.model.seen());
    assert_eq!(
        read(&scenario, "notes/a.md").as_deref(),
        Some(MARKER),
        "the agent done\n{run}\nmodel saw: {:?}\ndaemon log:\n{}",
        scenario.model.seen(),
        scenario.daemon_log()
    );
    assert_eq!(
        read(&scenario, "notes/b.md").as_deref(),
        Some(MARKER),
        "the agent stopped after its write"
    );
    let session = scenario.cli(&["--output", "json", "session", "list"], READ_DEADLINE);
    assert!(
        session.stdout.contains("\"last_outcome\":\"cancelled\""),
        "{session}"
    );
    let stored = scenario.only_session_messages();
    assert!(
        stored
            .iter()
            .any(|m| m.role == koteli_protocol::ChatRole::Tool
                && m.content.contains("what they wrote is kept")
                && m.content
                    .contains("agent 1 (notes/a.md): changed notes/a.md")
                && m.content
                    .contains("agent 2 (notes/b.md): changed notes/b.md")),
        "the agent call is kept with what its agents wrote: {stored:?}"
    );
    let at_stop = scenario.model.requests().len();
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(
        scenario.model.requests().len(),
        at_stop,
        "an agent went on after its turn stopped: {:?}",
        scenario.model.seen()
    );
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
        "agent 1 (src/util.rs) asks to run write_file.\nsrc/util.rs\n",
        "agent 2 (notes/a.md) asks to run write_file.\nnotes/a.md\n",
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

/// I-091 S6: a `change` call whose `parts` is a string holding the JSON
/// list runs its agents, as the list would; live, a model sent it so in 6
/// of 10 calls, each refused.
#[test]
fn parts_sent_as_a_string_holding_the_list_run_their_agents() {
    let scenario = Scenario::start(append_marker);

    let run = ask(
        &scenario,
        &TWO_PARTS.replacen(PARTS_PROMPT, PARTS_STRING_PROMPT, 1),
    );

    assert_eq!(
        run.code,
        Some(0),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert!(refusal(&run).is_empty(), "{run}");
    assert_eq!(read(&scenario, "notes/a.md").as_deref(), Some(MARKER));
    assert_eq!(briefs(&scenario).len(), 2, "one agent per part");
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
            Ok(_) => break,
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

/// ADR-0024 Decision 6: a default turn has `agent`, which it loads when it
/// uses it (I-103 S17), and not `run_coding_task`, which `[subagents]
/// run_coding_task` brings back.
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
        assert!(
            chat.tools.contains(&"load_tools".to_owned())
                && !chat.tools.contains(&"agent".to_owned()),
            "{:?}",
            chat.tools
        );
        assert_eq!(
            chat.tools.contains(&"run_coding_task".to_owned()),
            offered,
            "{:?}",
            chat.tools
        );
    }
}
