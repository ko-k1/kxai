//! Live linked scenarios: the real `kotelid` and `koteli-cli` against a real
//! model on an OpenAI-compatible server (LM Studio), as a user runs them
//! (I-082). Ignored, so the gate never needs the server; run them with
//!
//! ```text
//! cargo test -p koteli-cli --test end_to_end live_ -- --ignored --test-threads 1
//! ```
//!
//! `KOTELI_LIVE_BASE_URL` and `KOTELI_LIVE_MODEL` pick another server or
//! model. They assert what the system does with whatever the model answers
//! (which model ran, the task's end state, what reached the disk, who the
//! world credits), never the quality of the model's code.

use std::time::{Duration, Instant};

use serde_json::Value;

use crate::harness::{Run, Scenario, UTIL_RS, live_model};
use crate::{READ_DEADLINE, root_task, step_changing, task_status};

/// A real model's delegation may take minutes, with a retry.
const LIVE_ASK_TIMEOUT_SECS: &str = "840";
const LIVE_ASK_DEADLINE: Duration = Duration::from_secs(900);

/// A change request that names the tool to make it with: since I-098 the
/// model chooses to delegate, and only where `run_coding_task` is offered.
/// Two files that use nothing of each other, as in [`crate::TWO_GROUPS`]: a
/// change of one file is refused as the turn's own (I-087 S3).
const CHANGE: &str = "Call the run_coding_task tool once, with the targets src/util.rs and \
     notes/sub.md, and edit no file yourself. The task: add a public function \
     sub(a: u32, b: u32) -> u32 to src/util.rs that returns a - b saturating at zero, with a \
     unit test, and write one sentence about saturating subtraction in the new file \
     notes/sub.md. Then report how the task ended.";

fn ask_on_live_model(scenario: &Scenario, extra: &[&str], prompt: &str) -> Run {
    let model = live_model();
    let mut args = vec![
        "ask",
        "--timeout",
        LIVE_ASK_TIMEOUT_SECS,
        "--model",
        model.as_str(),
    ];
    args.extend_from_slice(extra);
    args.push(prompt);
    scenario.cli(&args, LIVE_ASK_DEADLINE)
}

/// The id part of [`live_model`], as a task's usage names it.
fn live_model_id() -> String {
    live_model()
        .split_once('/')
        .map(|(_, id)| id.to_owned())
        .expect("provider/model")
}

fn util_rs(scenario: &Scenario) -> String {
    std::fs::read_to_string(scenario.project().join("src/util.rs")).expect("src/util.rs")
}

/// A question on a model picked while the daemon has none of its own is
/// answered by that model.
#[test]
#[ignore = "calls the local LM Studio model"]
fn live_a_question_is_answered_by_the_picked_model() {
    let scenario = Scenario::live();

    let run = ask_on_live_model(
        &scenario,
        &[],
        "What does the add function in src/lib.rs return for add(1, 2)? Answer in one sentence.",
    );

    assert_eq!(
        run.code,
        Some(0),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert!(!run.stdout.trim().is_empty(), "no answer\n{run}");
    assert!(
        !run.stdout.contains("[mock response to:"),
        "the daemon's own model answered\n{run}"
    );
    assert_eq!(util_rs(&scenario), UTIL_RS, "a question changed a file");
}

/// A change asked on a picked model, the daemon with no model of its own and never
/// restarted, runs through the worker pipeline on that model (F13, F21);
/// whatever the model makes of it, the exit code, the disk, and the world
/// agree with the task's end state (F18).
#[test]
#[ignore = "calls the local LM Studio model"]
fn live_a_change_on_the_picked_model_runs_through_the_pipeline() {
    let scenario = Scenario::live_delegating();

    let run = ask_on_live_model(&scenario, &["--yes"], CHANGE);

    let root = root_task(&scenario);
    let id = root["id"].as_str().expect("task id").to_owned();
    let step = step_changing(&scenario, &root, "src/util.rs");
    let step_id = step["id"].as_str().expect("step id").to_owned();
    let step_status = task_status(&scenario, &step_id);
    let status = task_status(&scenario, &id);
    let attempts = step_status["timing"]["attempts"]
        .as_array()
        .unwrap_or_else(|| panic!("no attempts: {step_status:#}\n{run}"));
    assert!(!attempts.is_empty(), "the task never ran\n{run}");
    for attempt in attempts {
        assert_eq!(
            attempt["usage"]["model"].as_str(),
            Some(live_model_id().as_str()),
            "an attempt did not run on the picked model: {attempt:#}\n{run}"
        );
        assert!(
            attempt["usage"]["model_calls"].as_u64() > Some(0),
            "an attempt made no model call: {attempt:#}"
        );
    }
    let merged = status["state"] == "Merged";
    assert_eq!(
        run.code,
        Some(if merged { 0 } else { 5 }),
        "the exit code disagrees with the task's state {}\n{run}",
        status["state"]
    );
    if merged {
        assert_eq!(status["verification"], "VERIFIED", "{status:#}");
        assert_ne!(
            util_rs(&scenario),
            UTIL_RS,
            "a merged change is not on disk"
        );
        let entity = scenario.cli(&["world", "entity", "src/util.rs"], READ_DEADLINE);
        assert!(
            entity.stdout.contains(&format!("by {id}")),
            "the world does not credit the task\n{entity}"
        );
        let helper = entity
            .stdout
            .lines()
            .find(|line| line.contains("::helper#function"))
            .unwrap_or_else(|| panic!("helper is gone\n{entity}"));
        if !helper.contains(&format!("by {id}")) {
            assert!(
                helper.contains(" v0 "),
                "helper, there before koteli, is credited elsewhere: {helper}"
            );
        }
    } else {
        assert!(run.stderr.contains("Nothing was applied."), "{run}");
        assert_eq!(
            util_rs(&scenario),
            UTIL_RS,
            "a rejected change reached the disk"
        );
    }
}

/// A delegation cancelled while its worker calls the model stops at once
/// and leaves the project as it was.
#[test]
#[ignore = "calls the local LM Studio model"]
fn live_a_cancelled_delegation_leaves_the_project_untouched() {
    let scenario = Scenario::live_delegating();
    let model = live_model();
    let asked = scenario.spawn_cli(&[
        "ask",
        "--yes",
        "--timeout",
        LIVE_ASK_TIMEOUT_SECS,
        "--model",
        model.as_str(),
        CHANGE,
    ]);

    let id = wait_for_running_task(&scenario);
    let cancel = scenario.cli(&["task", "cancel", &id], READ_DEADLINE);
    assert_eq!(cancel.code, Some(0), "{cancel}");
    let started = Instant::now();
    let output = asked.wait_with_output().expect("ask output");
    let run = Run::from(output);

    assert!(
        started.elapsed() < Duration::from_secs(60),
        "ask kept running {:?} after the cancel\n{run}",
        started.elapsed()
    );
    let status = task_status(&scenario, &id);
    assert_eq!(status["state"], "Cancelled", "{status:#}\n{run}");
    assert_eq!(
        util_rs(&scenario),
        UTIL_RS,
        "a cancelled change reached the disk"
    );
}

/// The id of the one task once it runs, within the time a delegation
/// takes to start.
fn wait_for_running_task(scenario: &Scenario) -> String {
    let started = Instant::now();
    loop {
        let run = scenario.cli(&["--output", "json", "task", "list"], READ_DEADLINE);
        let list: Value = run.json();
        if let Some(task) = list.as_array().and_then(|tasks| {
            tasks
                .iter()
                .find(|task| task["state"] == "Running" && task["parent_id"].is_null())
        }) {
            return task["id"].as_str().expect("task id").to_owned();
        }
        assert!(
            started.elapsed() < Duration::from_secs(120),
            "no task ran within 120 s: {list:#}\ndaemon log:\n{}",
            scenario.daemon_log()
        );
        std::thread::sleep(Duration::from_millis(500));
    }
}
