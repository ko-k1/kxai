//! `/btw` answers from the session and stays out of it, linked (I-094 S3,
//! ADR-0022 Decisions 1, 2, and 5): one model call with the conversation, a
//! running turn's request and completed tool batches, the panel's earlier
//! exchanges, and the question, offering no tools; its answer streams to
//! the asking client only, and the session's record, its next turn's
//! request, and the run other clients follow are left as they were
//! ([testing strategy]).
//!
//! [testing strategy]: ../../../../docs/quality/testing-strategy.md#linked-tests

use std::time::{Duration, Instant};

use koteli_protocol::SideQuestionExchange;

use super::fixture_model::{
    CHAT_WRITE, SIDE_ANSWER_PREFIX, SIDE_SLOW_ABANDONED, SIDE_SLOW_FINISHED, SIDE_SLOW_PROMPT,
    STOP_PROMPT,
};
use super::{ASK_DEADLINE, READ_DEADLINE, append_marker, ask, turn};
use crate::harness::Scenario;

/// The daemon's sessions, from `session list --output json`.
pub(super) fn sessions(scenario: &Scenario) -> Vec<serde_json::Value> {
    let list = scenario.cli(&["--output", "json", "session", "list"], READ_DEADLINE);
    assert_eq!(list.code, Some(0), "session list failed\n{list}");
    list.stdout
        .lines()
        .map(|line| serde_json::from_str(line).expect("a session summary"))
        .collect()
}

/// Session `id`'s record file, as the daemon stored it.
pub(super) fn record_bytes(scenario: &Scenario, id: &str) -> Vec<u8> {
    let runtime = scenario.home().join(".koteli").join("runtime");
    for project in std::fs::read_dir(&runtime)
        .expect("the runtime folder")
        .flatten()
    {
        let path = project.path().join("sessions").join(format!("{id}.json"));
        if let Ok(raw) = std::fs::read(&path) {
            return raw;
        }
    }
    panic!("no record of session {id} under {}", runtime.display());
}

/// The fixture's side question requests, each with the tools it offered.
fn side_requests(scenario: &Scenario) -> Vec<Vec<String>> {
    scenario
        .model
        .requests()
        .into_iter()
        .filter(|request| request.line == "side question")
        .map(|request| request.tools)
        .collect()
}

fn wait_for_model(scenario: &Scenario, line: &str) {
    let started = Instant::now();
    while !scenario.model.seen().iter().any(|seen| seen == line) {
        assert!(
            started.elapsed() < ASK_DEADLINE,
            "the model never saw {line:?}: {:?}",
            scenario.model.seen()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Live, koteli had no side question: the TUI answered `/btw` with a hint
/// to open another tab, which starts with no conversation.
#[test]
fn a_side_question_answers_from_the_session_and_leaves_no_trace() {
    let scenario = Scenario::start(append_marker);
    let first = ask(&scenario, "the codename is quokka");
    assert_eq!(first.code, Some(0), "{first}");
    let session = sessions(&scenario)[0]["session_id"]
        .as_str()
        .expect("the asked session")
        .to_owned();
    let before = record_bytes(&scenario, &session);
    let run_before = scenario.newest_run(&session);

    let (answer, streamed) = scenario
        .side_question(
            &session,
            "what is the codename?",
            vec![SideQuestionExchange {
                question: "is it secret?".into(),
                answer: "no".into(),
            }],
        )
        .expect("answered");

    assert!(answer.starts_with(SIDE_ANSWER_PREFIX), "{answer}");
    for carried in [
        "the codename is quokka",
        "is it secret?",
        "no",
        "what is the codename?",
    ] {
        assert!(
            answer.contains(carried),
            "the request carried {carried:?}: {answer}"
        );
    }
    assert_eq!(streamed, answer, "the answer streamed as it was made");
    assert_eq!(
        side_requests(&scenario),
        vec![Vec::<String>::new()],
        "no tools offered"
    );
    assert_eq!(
        record_bytes(&scenario, &session),
        before,
        "the session's record is left as it was"
    );
    assert_eq!(
        scenario.newest_run(&session),
        run_before,
        "another client following the session finds no new run"
    );

    let next = scenario.cli_typed(
        &["chat", "--resume", &session],
        "and the next one\n",
        ASK_DEADLINE,
    );
    assert_eq!(next.code, Some(0), "{next}");
    let asked = scenario.model.user_messages().pop().unwrap_or_default();
    assert!(
        asked.iter().any(|text| text == "and the next one"),
        "{asked:?}"
    );
    assert!(
        !asked
            .iter()
            .any(|text| text.contains("what is the codename?") || text.contains(SIDE_ANSWER_PREFIX)),
        "the next turn's request holds no side question: {asked:?}"
    );
}

/// Asked while a turn runs, a side question sees the turn's request and the
/// write it completed, and the turn goes on to end as it would have.
#[test]
fn a_side_question_mid_turn_sees_the_work_so_far_and_the_turn_goes_on() {
    let scenario = Scenario::start(append_marker);
    let session = "01a26200-0000-7000-8000-000000000095";
    let request = format!("{STOP_PROMPT} notes/mid.md");
    scenario.start_turn(turn(session, Vec::new(), &request));
    wait_for_model(&scenario, "chat stalls after its write");

    let (answer, _) = scenario
        .side_question(session, "which files have you changed so far?", Vec::new())
        .expect("answered while the turn runs");

    assert!(
        answer.contains(&request),
        "the running turn's request: {answer}"
    );
    assert!(
        answer.contains("[called write_file") && answer.contains("notes/mid.md"),
        "its completed write: {answer}"
    );
    // WHY (I-094 S5): the write's result reaches the side question as
    // untrusted data, wrapped as a turn's tool results are.
    let wrapped: Vec<_> = scenario
        .model
        .guidance()
        .into_iter()
        .filter(|(line, _)| line == "side question")
        .flat_map(|(_, guidance)| guidance)
        .collect();
    assert!(
        wrapped
            .iter()
            .any(|(source, content)| source == "tool_result" && content.contains("notes/mid.md")),
        "the tool result is untrusted data: {wrapped:?}"
    );
    let listed = sessions(&scenario);
    assert_eq!(
        listed[0]["last_outcome"], "running",
        "the turn goes on: {listed:?}"
    );
    assert!(
        scenario.cancel_conversation(session),
        "the turn was still running"
    );
    let started = Instant::now();
    while sessions(&scenario)[0]["last_outcome"] == "running" {
        assert!(started.elapsed() < ASK_DEADLINE, "the turn never ended");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(
        std::fs::read_to_string(scenario.project().join("notes/mid.md"))
            .ok()
            .as_deref(),
        Some(CHAT_WRITE),
        "the stopped turn kept its write, as it would have"
    );
}

#[test]
fn a_side_question_about_a_session_not_kept_is_refused() {
    let scenario = Scenario::start(append_marker);

    let refused = scenario
        .side_question(
            "01a26200-0000-7000-8000-00000000dead",
            "anything?",
            Vec::new(),
        )
        .unwrap_err();

    assert!(refused.contains("no session"), "{refused}");
    assert!(side_requests(&scenario).is_empty(), "no model call");
}

/// `koteli-cli chat --resume`: `/btw` shows the answer under its question,
/// apart from the turns, and the session's record is left as it was.
#[test]
fn chat_resume_shows_a_side_answer_apart_and_keeps_it_out_of_the_session() {
    let scenario = Scenario::start(append_marker);
    let first = ask(&scenario, "the codename is quokka");
    assert_eq!(first.code, Some(0), "{first}");
    let session = sessions(&scenario)[0]["session_id"]
        .as_str()
        .expect("the asked session")
        .to_owned();
    let before = record_bytes(&scenario, &session);

    let run = scenario.cli_typed(
        &["chat", "--resume", &session],
        "/btw what is the codename?\n",
        ASK_DEADLINE,
    );

    assert_eq!(run.code, Some(0), "{run}");
    assert!(run.stdout.contains("btw › what is the codename?"), "{run}");
    assert!(
        run.stdout.contains(&format!("  {SIDE_ANSWER_PREFIX}")) && run.stdout.contains("quokka"),
        "the answer, set off and drawn from the session: {run}"
    );
    assert_eq!(record_bytes(&scenario, &session), before, "{run}");
}

/// The in-process chat answers from its own conversation once it has one.
#[test]
fn the_in_process_chat_answers_a_side_question_after_a_turn() {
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
        "/btw too early?\nthe codename is quokka\n/btw what is the codename?\n/exit\n",
        ASK_DEADLINE,
    );

    assert_eq!(run.code, Some(0), "{run}");
    assert!(run.stdout.contains("Nothing to ask about yet"), "{run}");
    assert!(run.stdout.contains("btw › what is the codename?"), "{run}");
    assert!(
        run.stdout.contains(SIDE_ANSWER_PREFIX) && run.stdout.contains("quokka"),
        "{run}"
    );
    assert_eq!(
        side_requests(&scenario).len(),
        1,
        "the early one asked nothing"
    );
}

/// After a bare `/fork`, before the copy's first turn, the in-process chat
/// answers from the conversation it holds (I-094 S5): its runtime stores
/// the copy only once a turn ran in it.
#[test]
fn the_in_process_chat_answers_a_side_question_right_after_a_fork() {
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
        "the codename is quokka\n/fork\n/btw what is the codename?\n/exit\n",
        ASK_DEADLINE,
    );

    assert_eq!(run.code, Some(0), "{run}");
    assert!(!run.stdout.contains("Not answered"), "{run}");
    assert!(
        run.stdout.contains(SIDE_ANSWER_PREFIX) && run.stdout.contains("quokka"),
        "{run}"
    );
}

/// Typed while a turn runs in `chat --resume`, `/btw` is answered from the
/// turn's work so far, and the turn is followed to its end.
#[test]
fn chat_resume_answers_a_side_question_while_a_turn_runs() {
    let scenario = Scenario::start(append_marker);
    let session = "01a26200-0000-7000-8000-000000000096";
    scenario.start_turn(turn(
        session,
        Vec::new(),
        &format!("{STOP_PROMPT} notes/aside.md"),
    ));
    wait_for_model(&scenario, "chat stalls after its write");

    let run = scenario.cli_typed(
        &["chat", "--resume", session],
        "/btw which files so far?\n",
        ASK_DEADLINE,
    );

    assert_eq!(
        run.code,
        Some(0),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    let asked = run.stdout.find("btw › which files so far?").expect("asked");
    let answered = run.stdout[asked..]
        .find("notes/aside.md")
        .map(|at| at + asked);
    assert!(answered.is_some(), "from the running turn's write: {run}");
    assert!(
        run.stdout.contains("● done"),
        "the turn was followed to its end: {run}"
    );
}

/// ADR-0022 Decision 5 (D42): a side question whose asker closes the request
/// stops its model call; before, the daemon read the answer to its end.
#[test]
fn a_side_question_closed_by_its_asker_stops_its_model_call() {
    let scenario = Scenario::start(append_marker);
    let first = ask(&scenario, "the codename is quokka");
    assert_eq!(first.code, Some(0), "{first}");
    let session = sessions(&scenario)[0]["session_id"]
        .as_str()
        .expect("the asked session")
        .to_owned();

    let arrived = scenario
        .side_question_then_leave(
            &session,
            &format!("{SIDE_SLOW_PROMPT} what is the codename?"),
        )
        .expect("the answer began to stream");
    assert!(!arrived.is_empty());

    // The fixture streams for 10 s; a daemon that stops the call is seen
    // to hang up well within it.
    let started = Instant::now();
    let outcome = loop {
        let seen = scenario.model.seen();
        if let Some(outcome) = seen
            .iter()
            .find(|line| *line == SIDE_SLOW_ABANDONED || *line == SIDE_SLOW_FINISHED)
        {
            break (outcome.clone(), started.elapsed());
        }
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the side question's call never ended: {seen:?}"
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(
        outcome.0, SIDE_SLOW_ABANDONED,
        "the model call went on after its asker left ({:?})",
        outcome.1
    );
    assert!(
        outcome.1 < Duration::from_secs(5),
        "stopped only after {:?}",
        outcome.1
    );
}
