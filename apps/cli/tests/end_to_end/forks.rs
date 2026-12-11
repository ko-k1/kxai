//! `/fork` copies a session into a new one that starts on the prompt,
//! linked (I-094 S2, ADR-0022 Decisions 3 to 5): the copy carries the
//! conversation and who answers it, never the source's "allow for this
//! session"; its first request holds the copied conversation; the source
//! is left as it was, a turn running in it going on ([testing strategy]).
//!
//! [testing strategy]: ../../../../docs/quality/testing-strategy.md#linked-tests

use std::time::{Duration, Instant};

use koteli_protocol::{ChatMessage, ChatRole};

use super::fixture_model::{ANSWER_PREFIX, STOP_PROMPT};
use super::{ASK_DEADLINE, READ_DEADLINE, append_marker, ask, turn};
use crate::harness::Scenario;

/// The daemon's sessions, from `session list --output json`.
fn sessions(scenario: &Scenario) -> Vec<serde_json::Value> {
    let list = scenario.cli(&["--output", "json", "session", "list"], READ_DEADLINE);
    assert_eq!(list.code, Some(0), "session list failed\n{list}");
    list.stdout
        .lines()
        .map(|line| serde_json::from_str(line).expect("a session summary"))
        .collect()
}

fn session<'a>(listed: &'a [serde_json::Value], id: &str) -> &'a serde_json::Value {
    listed
        .iter()
        .find(|summary| summary["session_id"] == id)
        .unwrap_or_else(|| panic!("no session {id} in {listed:?}"))
}

/// Session `id`'s record as the daemon stored it, read from the scenario's
/// home.
fn record(scenario: &Scenario, id: &str) -> serde_json::Value {
    let runtime = scenario.home().join(".koteli").join("runtime");
    for project in std::fs::read_dir(&runtime)
        .expect("the runtime folder")
        .flatten()
    {
        let path = project.path().join("sessions").join(format!("{id}.json"));
        if let Ok(raw) = std::fs::read_to_string(&path) {
            return serde_json::from_str(&raw).expect("a session record");
        }
    }
    panic!("no record of session {id} under {}", runtime.display());
}

/// `(role, content)` of each message, to compare conversations.
fn said(messages: &[ChatMessage]) -> Vec<(ChatRole, String)> {
    messages
        .iter()
        .map(|message| (message.role, message.content.clone()))
        .collect()
}

/// Wait until session `id`'s last turn ended as `outcome`.
fn wait_for_outcome(scenario: &Scenario, id: &str, outcome: &str) {
    let started = Instant::now();
    loop {
        let listed = sessions(scenario);
        if session(&listed, id)["last_outcome"] == outcome {
            return;
        }
        assert!(
            started.elapsed() < ASK_DEADLINE,
            "session {id} never reached {outcome}: {listed:?}\ndaemon log:\n{}",
            scenario.daemon_log()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Live in I-094 S1, koteli could not fork: a second approach started in a
/// new session with no conversation and missed what the first had settled.
#[test]
fn a_fork_copies_the_session_and_its_prompt_runs_on_the_copy() {
    let scenario = Scenario::start(append_marker);
    let first = ask(&scenario, "name the new flag crest");
    assert_eq!(first.code, Some(0), "{first}");
    let source = sessions(&scenario)[0]["session_id"]
        .as_str()
        .expect("the asked session")
        .to_owned();
    scenario.allow_session(&source);
    let before = record(&scenario, &source);

    let run = scenario.cli_typed(
        &["chat", "--resume", &source],
        "/fork add the crest flag\n",
        ASK_DEADLINE,
    );

    assert_eq!(
        run.code,
        Some(0),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert!(
        run.stdout.contains("Forked: this chat goes on in session"),
        "{run}"
    );
    let listed = sessions(&scenario);
    assert_eq!(listed.len(), 2, "{listed:?}");
    let fork = listed
        .iter()
        .map(|summary| summary["session_id"].as_str().unwrap().to_owned())
        .find(|id| *id != source)
        .unwrap();
    assert_eq!(session(&listed, &fork)["title"], "add the crest flag");
    assert_eq!(
        session(&listed, &fork).get("destructive_allowed"),
        None,
        "the fork asks again: {listed:?}"
    );
    let forked = record(&scenario, &fork);
    assert_eq!(
        forked["forked_from"]["session_id"],
        source.as_str(),
        "{forked}"
    );
    assert_eq!(forked["forked_from"]["messages"], 2, "{forked}");
    assert_eq!(
        said(&scenario.session_messages(&fork)),
        vec![
            (ChatRole::User, "name the new flag crest".to_owned()),
            (
                ChatRole::Assistant,
                format!("{ANSWER_PREFIX}name the new flag crest")
            ),
            (ChatRole::User, "add the crest flag".to_owned()),
            (
                ChatRole::Assistant,
                format!("{ANSWER_PREFIX}add the crest flag")
            ),
        ]
    );
    let asked = scenario.model.user_messages().pop().unwrap_or_default();
    assert!(
        asked.iter().any(|text| text == "name the new flag crest")
            && asked.iter().any(|text| text == "add the crest flag"),
        "the fork's first request holds the copied conversation: {asked:?}"
    );
    assert_eq!(
        record(&scenario, &source),
        before,
        "the source is left as it was"
    );
}

/// A fork taken while the source's turn runs copies the conversation before
/// that turn, and the turn goes on.
#[test]
fn a_fork_during_a_turn_copies_the_conversation_before_it_and_the_turn_goes_on() {
    let scenario = Scenario::start(append_marker);
    let source = "01a26100-0000-7000-8000-000000000094";
    scenario.start_turn(turn(source, Vec::new(), "first question"));
    wait_for_outcome(&scenario, source, "completed");
    let history = scenario.session_messages(source);
    scenario.start_turn(turn(
        source,
        history.clone(),
        &format!("{STOP_PROMPT} notes/running.md"),
    ));
    let started = Instant::now();
    while !scenario
        .model
        .seen()
        .iter()
        .any(|seen| seen == "chat stalls after its write")
    {
        assert!(
            started.elapsed() < ASK_DEADLINE,
            "{:?}",
            scenario.model.seen()
        );
        std::thread::sleep(Duration::from_millis(50));
    }

    let fork = scenario
        .fork_session(source, Some("the other way"))
        .expect("forked while the turn runs");

    assert_eq!(fork.title.as_deref(), Some("the other way"));
    assert_eq!(
        said(&scenario.session_messages(&fork.session_id)),
        said(&history)
    );
    let listed = sessions(&scenario);
    assert_eq!(
        session(&listed, source)["last_outcome"],
        "running",
        "the source's turn goes on: {listed:?}"
    );
    assert_eq!(session(&listed, &fork.session_id).get("last_outcome"), None);
    assert!(
        scenario.cancel_conversation(source),
        "the turn was still running"
    );
}

#[test]
fn forking_a_session_the_daemon_does_not_keep_is_refused() {
    let scenario = Scenario::start(append_marker);

    let refused = scenario
        .fork_session("01a26100-0000-7000-8000-00000000dead", None)
        .unwrap_err();

    assert!(refused.contains("no session"), "{refused}");
    assert!(sessions(&scenario).is_empty(), "nothing was written");
}

/// The in-process chat keeps no session to copy: `/fork` goes on in a new
/// conversation over the same history.
#[test]
fn the_in_process_chat_goes_on_in_a_copy_after_fork() {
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
        "name the new flag crest\n/fork add the crest flag\n/exit\n",
        ASK_DEADLINE,
    );

    assert_eq!(run.code, Some(0), "{run}");
    assert!(
        run.stdout.contains("Forked: this chat goes on in a copy"),
        "{run}"
    );
    let asked = scenario.model.user_messages().pop().unwrap_or_default();
    assert!(
        asked.iter().any(|text| text == "name the new flag crest")
            && asked.iter().any(|text| text == "add the crest flag"),
        "the copy's first request holds the conversation: {asked:?}"
    );
}
