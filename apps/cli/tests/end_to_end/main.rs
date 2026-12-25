//! Linked tests: the real `kotelid` and `koteli-cli` processes, wired to a
//! scripted fixture model, prove that the functions each unit test covers
//! are connected along a user's path ([testing strategy]).
//!
//! Each scenario owns its directory, its fixture model, and its daemon, all
//! on OS-assigned ports with an isolated home; none reaches the user's
//! `~/.koteli`, and only the ignored `live_*` scenarios reach a real model.
//!
//! [testing strategy]: ../../../../docs/quality/testing-strategy.md#linked-tests

mod default_daemon;
mod delegation_guard;
mod extensions;
mod fixture_model;
mod forks;
mod harness;
mod hidden_files;
// WHY unix only: its commands are `sh` command lines.
#[cfg(unix)]
mod in_place;
mod interruptions;
mod live_model;
mod loop_guards;
mod mcp;
mod model_path;
mod project_checks;
mod search;
mod semantic_world;
mod side_questions;
mod skills;
mod stale_writes;
mod status_words;
mod subagents;
mod taught_memory;

use std::time::Duration;

use fixture_model::{
    ANSWER_PREFIX, CHAT_COMMAND_PROMPT, CHAT_FIX_PROMPT, CHAT_WRITE, COMMAND_PREFIX, FIXTURE_MODELS,
};
use harness::{LOGIN_KEY, Run, Scenario, UTIL_RS};

/// A chat turn or delegation's own bound inside `ask`.
const ASK_TIMEOUT_SECS: &str = "150";
/// The test's bound on one `ask`, past `ask`'s own.
const ASK_DEADLINE: Duration = Duration::from_secs(180);
/// The bound on a read-only command.
const READ_DEADLINE: Duration = Duration::from_secs(30);

const MARKER: &str = "// edited by the fixture worker\n";

/// A delegation the guard accepts (I-087 S3): `src/util.rs` and a new
/// note, two groups that use nothing of each other, so the plan splits
/// them into one step each. One file alone is the turn's own change.
const TWO_GROUPS: &str = "TARGETS: src/util.rs notes/a.md";

fn append_marker(_path: &str, content: &str) -> String {
    format!("{content}{MARKER}")
}

/// Breaks `lib.rs`'s test: `add(1, 2)` becomes 5.
fn break_helper(_path: &str, content: &str) -> String {
    content.replace("x + 1", "x + 2")
}

fn ask(scenario: &Scenario, prompt: &str) -> Run {
    scenario.cli(
        &["ask", "--yes", "--timeout", ASK_TIMEOUT_SECS, prompt],
        ASK_DEADLINE,
    )
}

/// The only task the daemon knows, from `task list --output json`.
fn only_task(scenario: &Scenario) -> serde_json::Value {
    let run = scenario.cli(&["--output", "json", "task", "list"], READ_DEADLINE);
    assert_eq!(run.code, Some(0), "task list failed\n{run}");
    let list = run.json();
    let tasks = list
        .as_array()
        .or_else(|| list["tasks"].as_array())
        .unwrap_or_else(|| panic!("task list holds no task array: {list}"));
    assert_eq!(tasks.len(), 1, "expected one task: {list}");
    tasks[0].clone()
}

/// The task the turn delegated, when its plan made steps (and a Tester
/// step) tasks of their own.
fn root_task(scenario: &Scenario) -> serde_json::Value {
    let list = scenario
        .cli(&["--output", "json", "task", "list"], READ_DEADLINE)
        .json();
    list.as_array()
        .and_then(|tasks| tasks.iter().find(|task| task["parent_id"].is_null()))
        .unwrap_or_else(|| panic!("no delegated task: {list:#}"))
        .clone()
}

/// The step of the split task `root` that changes `target`, named so in its
/// description (`… — <target>`).
fn step_changing(scenario: &Scenario, root: &serde_json::Value, target: &str) -> serde_json::Value {
    let tasks = all_tasks(scenario);
    tasks
        .iter()
        .find(|task| {
            task["parent_id"] == root["id"]
                && task["description"]
                    .as_str()
                    .is_some_and(|text| text.contains(&format!("— {target}\n")))
        })
        .unwrap_or_else(|| panic!("no step of {} changes {target}: {tasks:#?}", root["id"]))
        .clone()
}

fn task_status(scenario: &Scenario, id: &str) -> serde_json::Value {
    let run = scenario.cli(&["--output", "json", "task", "status", id], READ_DEADLINE);
    assert_eq!(run.code, Some(0), "task status failed\n{run}");
    run.json()
}

/// A fresh install, no flags, no key: the first question reaches no model,
/// not even `mock`, and `ask` exits 3 (unavailable) with one line saying
/// how to set one up (I-088 S1, D4; before, `mock` answered it).
#[test]
fn a_first_run_says_how_to_set_up_a_model() {
    let scenario = Scenario::first_run();

    let run = ask(&scenario, "What does add do?");

    assert_eq!(
        run.code,
        Some(3),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert!(
        !run.stdout.contains("[mock response to:"),
        "the mock provider answered\n{run}"
    );
    // WHY one line: `ask` prints the session's id lines first, and the
    // hint must read whole on the line that names the problem.
    let hint = run
        .stderr
        .lines()
        .find(|line| line.contains("No model is set up"))
        .unwrap_or_else(|| panic!("no line says no model is set up\n{run}"));
    assert!(
        hint.contains("koteli-cli login <provider>")
            && hint.contains("/login")
            && hint.contains("/models")
            && hint.contains("--model <provider>/<model>"),
        "the line does not say how to set a model up: {hint:?}\n{run}"
    );
    assert!(
        scenario.home().join(".koteli/agents.toml").is_file(),
        "the daemon seeded no agents.toml"
    );
    assert!(
        scenario.model.seen().is_empty(),
        "a first run reached for a model: {:?}",
        scenario.model.seen()
    );
    let log = scenario.daemon_log();
    assert!(
        !log.contains("API key"),
        "a first run warns about API keys\n{log}"
    );
}

/// `mock` still answers when it is named: a turn on `mock/mock` on a daemon
/// with no model, and every turn of a daemon started with
/// `--llm-provider mock` (I-088 S1, D4).
#[test]
fn the_offline_model_answers_when_named() {
    let first_run = Scenario::first_run();
    let named_turn = first_run.cli(
        &[
            "ask",
            "--yes",
            "--timeout",
            ASK_TIMEOUT_SECS,
            "--model",
            "mock/mock",
            "What does add do?",
        ],
        ASK_DEADLINE,
    );
    assert_eq!(
        named_turn.code,
        Some(0),
        "{named_turn}\ndaemon log:\n{}",
        first_run.daemon_log()
    );
    assert!(
        named_turn
            .stdout
            .contains("[mock response to: What does add do?]"),
        "the named offline model did not answer\n{named_turn}"
    );

    let named_daemon = Scenario::on_mock();
    let run = ask(&named_daemon, "What does add do?");
    assert_eq!(
        run.code,
        Some(0),
        "{run}\ndaemon log:\n{}",
        named_daemon.daemon_log()
    );
    assert!(
        run.stdout.contains("[mock response to: What does add do?]"),
        "the daemon's named offline model did not answer\n{run}"
    );
    assert!(first_run.model.seen().is_empty() && named_daemon.model.seen().is_empty());
}

/// Before `/init` the home `koteli.toml` is the only file read, so
/// `config validate` checks it: the seeded file passes and a typo fails
/// with exit 2, naming the file (I-082 F2).
#[test]
fn config_validate_checks_the_home_file_outside_a_project() {
    let scenario = Scenario::first_run();
    let home_file = scenario.home().join(".koteli/koteli.toml");

    let seeded = scenario.cli(&["config", "validate"], READ_DEADLINE);
    assert_eq!(seeded.code, Some(0), "{seeded}");
    assert!(seeded.stdout.contains("is valid"), "{seeded}");

    let mut contents = std::fs::read_to_string(&home_file).expect("seeded koteli.toml");
    contents.push_str("llm_provder = \"openai\"\n");
    std::fs::write(&home_file, contents).expect("home koteli.toml");

    let typo = scenario.cli(&["config", "validate"], READ_DEADLINE);
    assert_eq!(typo.code, Some(2), "{typo}");
    assert!(
        typo.stderr.contains("unknown field `llm_provder`")
            && typo.stderr.contains(&home_file.display().to_string()),
        "the typo or its file is not named\n{typo}"
    );

    let show = scenario.cli(&["config", "show"], READ_DEADLINE);
    assert_eq!(
        show.code,
        Some(2),
        "config show hid the broken home file\n{show}"
    );
}

/// `koteli-cli login` stores a key and base URL the daemon then calls its
/// model with: the daemon is told only the provider and model, and every
/// request reaches the fixture with the stored key (I-082 S6).
#[test]
fn a_logged_in_provider_answers_with_its_stored_key() {
    let scenario = Scenario::logged_in(append_marker);

    let listed = scenario.cli(&["--output", "json", "login"], READ_DEADLINE);
    assert_eq!(listed.code, Some(0), "{listed}");
    assert_eq!(listed.json()[0]["provider"], "stub", "{listed}");
    assert!(
        !listed.stdout.contains(LOGIN_KEY),
        "login listed the key\n{listed}"
    );

    let run = ask(&scenario, "What does add do?");

    assert_eq!(
        run.code,
        Some(0),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert!(
        run.stdout
            .contains(&format!("{ANSWER_PREFIX}What does add do?")),
        "the logged-in model did not answer\n{run}"
    );
    let keys = scenario.model.keys_seen();
    assert!(
        !keys.is_empty() && keys.iter().all(|key| key == LOGIN_KEY),
        "requests did not carry the stored key: {keys:?}"
    );
    assert!(
        !scenario.daemon_log().contains(LOGIN_KEY),
        "the daemon logged the stored key"
    );

    // I-082 S7: the logged-in provider's own list is read with the stored
    // key, and `mock` is always there.
    let models = scenario.cli(&["--output", "json", "models"], READ_DEADLINE);
    assert_eq!(models.code, Some(0), "{models}");
    let listed = models.json();
    let stub = listed["providers"]
        .as_array()
        .and_then(|providers| providers.iter().find(|p| p["provider"] == "stub"))
        .unwrap_or_else(|| panic!("stub is not listed: {listed}"));
    assert_eq!(stub["origin"], "provider", "{listed}");
    assert_eq!(
        stub["models"],
        serde_json::json!(FIXTURE_MODELS),
        "{listed}"
    );
    assert!(
        listed["providers"]
            .as_array()
            .is_some_and(|providers| providers.iter().any(|p| p["provider"] == "mock")),
        "mock is not listed: {listed}"
    );
    assert!(
        scenario
            .model
            .seen()
            .iter()
            .any(|line| line == "model list"),
        "the fixture was never asked for its models: {:?}",
        scenario.model.seen()
    );
    let text = scenario.cli(&["models", "--provider", "stub"], READ_DEADLINE);
    assert_eq!(text.code, Some(0), "{text}");
    assert!(text.stdout.contains("stub/stub-large"), "{text}");
    let unknown = scenario.cli(&["models", "--provider", "openai"], READ_DEADLINE);
    assert_ne!(
        unknown.code,
        Some(0),
        "an unusable provider listed\n{unknown}"
    );
    assert!(
        unknown.stderr.contains("koteli-cli login openai"),
        "{unknown}"
    );
    let keys = scenario.model.keys_seen();
    assert!(
        keys.iter().all(|key| key == LOGIN_KEY),
        "a request did not carry the stored key: {keys:?}"
    );

    let logout = scenario.cli(&["logout", "stub"], READ_DEADLINE);
    assert_eq!(logout.code, Some(0), "{logout}");
    let again = scenario.cli(&["logout", "stub"], READ_DEADLINE);
    assert_eq!(again.code, Some(2), "a second logout succeeded\n{again}");
}

/// A daemon started with no model flags runs on the model chosen last, and
/// a `koteli.toml` that still names the model is refused with the way to
/// move it (I-082 S10).
#[test]
fn the_daemon_starts_on_the_model_chosen_last_and_refuses_old_model_keys() {
    let scenario = Scenario::remembered_model(append_marker);

    let status = scenario.cli(&["--output", "json", "status"], READ_DEADLINE);
    assert_eq!(status.code, Some(0), "{status}");
    assert!(
        status.stdout.contains("\"stub\"") && status.stdout.contains("stub-large"),
        "the daemon does not run on the kept choice: {}",
        status.stdout
    );

    let run = ask(&scenario, "What does add do?");
    assert_eq!(
        run.code,
        Some(0),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert!(
        run.stdout
            .contains(&format!("{ANSWER_PREFIX}What does add do?")),
        "the kept model did not answer\n{run}"
    );
    assert_eq!(scenario.model.models_asked(), ["stub-large"]);

    let home_file = scenario.home().join(".koteli/koteli.toml");
    let mut contents = std::fs::read_to_string(&home_file).expect("seeded koteli.toml");
    assert!(
        !contents.contains("llm_provider"),
        "the seeded file still names the model keys"
    );
    contents.push_str("llm_provider = \"kilo\"\nllm_model = \"x\"\n");
    std::fs::write(&home_file, contents).expect("home koteli.toml");
    let validate = scenario.cli(&["config", "validate"], READ_DEADLINE);
    assert_eq!(validate.code, Some(2), "{validate}");
    assert!(
        validate.stderr.contains("llm_provider, llm_model")
            && validate.stderr.contains("koteli-cli login")
            && validate
                .stderr
                .contains("2026-12-models-leave-koteli-toml.md"),
        "the refusal does not say how to move the keys\n{validate}"
    );
}

/// Logged in with no model picked, a turn reaches no model and its line
/// names the login and `/models` (I-088 S1, D12: nothing is picked for the
/// user); a turn names any model a logged-in provider serves, and the next
/// turn that names none runs on it too (I-082 S9).
#[test]
fn a_named_model_answers_and_becomes_the_default() {
    let scenario = Scenario::logged_in_with_no_model(append_marker);

    let unpicked = ask(&scenario, "What does add do?");
    assert_eq!(
        unpicked.code,
        Some(3),
        "{unpicked}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    let hint = unpicked
        .stderr
        .lines()
        .find(|line| line.contains("No model is picked"))
        .unwrap_or_else(|| panic!("no line says no model is picked\n{unpicked}"));
    assert!(
        hint.contains("logged in to stub")
            && hint.contains("/models")
            && hint.contains("--model stub/<model>"),
        "the line does not name the login and how to pick: {hint:?}"
    );
    assert!(
        !unpicked.stdout.contains("[mock response to:"),
        "the mock provider answered\n{unpicked}"
    );
    assert!(scenario.model.models_asked().is_empty());

    let named = scenario.cli(
        &[
            "ask",
            "--yes",
            "--timeout",
            ASK_TIMEOUT_SECS,
            "--model",
            "stub/stub-large",
            "What does add do?",
        ],
        ASK_DEADLINE,
    );
    assert_eq!(
        named.code,
        Some(0),
        "{named}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert!(
        named
            .stdout
            .contains(&format!("{ANSWER_PREFIX}What does add do?")),
        "the named model did not answer\n{named}"
    );
    assert_eq!(scenario.model.models_asked(), ["stub-large"]);
    assert!(
        scenario
            .model
            .keys_seen()
            .iter()
            .all(|key| key == LOGIN_KEY),
        "the named model was not called with the stored key"
    );

    let remembered = ask(&scenario, "What does the helper do?");
    assert_eq!(remembered.code, Some(0), "{remembered}");
    assert!(
        remembered
            .stdout
            .contains(&format!("{ANSWER_PREFIX}What does the helper do?")),
        "the last chosen model did not answer the next turn\n{remembered}"
    );
    assert_eq!(
        scenario.model.models_asked().last().map(String::as_str),
        Some("stub-large")
    );

    let unusable = scenario.cli(
        &["ask", "--yes", "--model", "openai/gpt-x", "hi"],
        ASK_DEADLINE,
    );
    assert_ne!(unusable.code, Some(0), "{unusable}");
    assert!(
        unusable.stderr.contains("koteli-cli login openai"),
        "the refusal does not say how to log in\n{unusable}"
    );
    let malformed = scenario.cli(&["ask", "--model", "stub", "hi"], READ_DEADLINE);
    assert_eq!(malformed.code, Some(2), "{malformed}");
}

/// A change asked on a model picked while the daemon has none of its own
/// is made by that model's workers (I-082 F21, when the daemon ran `mock`).
#[test]
fn a_delegated_change_runs_on_the_model_its_turn_chose() {
    let scenario = Scenario::logged_in_with_no_model_delegating(append_marker);

    let run = scenario.cli(
        &[
            "ask",
            "--yes",
            "--timeout",
            ASK_TIMEOUT_SECS,
            "--model",
            "stub/stub-large",
            TWO_GROUPS,
        ],
        ASK_DEADLINE,
    );

    assert_eq!(
        run.code,
        Some(0),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert!(
        !run.stdout.contains("[mock response to:"),
        "the daemon's own model made the change\n{run}"
    );
    assert_eq!(root_task(&scenario)["state"], "Merged", "{run}");
    assert!(
        scenario
            .model
            .models_asked()
            .iter()
            .any(|model| model == "stub-large"),
        "the task's worker never called the chosen model\n{run}"
    );
    assert_eq!(
        std::fs::read_to_string(scenario.project().join("src/util.rs")).unwrap(),
        format!("{UTIL_RS}{MARKER}"),
        "the chosen model's edit is not on disk"
    );
}

/// The split question of a change asked on a picked model goes to that
/// model, though the seeded `[agent.planner]` takes the daemon's model,
/// here none (I-084 R1, when it was `mock`: live, both runs' gateway answered in prose and a new module
/// was split from the file declaring it).
#[test]
fn the_split_question_reaches_the_model_its_turn_chose() {
    let scenario = Scenario::logged_in_with_no_model_delegating(append_marker);
    let seeded = std::fs::read_to_string(scenario.home().join(".koteli/agents.toml"))
        .expect("the daemon seeds agents.toml");
    assert!(seeded.contains("[agent.planner]"), "{seeded}");

    let run = scenario.cli(
        &[
            "ask",
            "--yes",
            "--timeout",
            ASK_TIMEOUT_SECS,
            "--model",
            "stub/stub-large",
            "TARGETS: notes/a.md notes/b.md",
        ],
        ASK_DEADLINE,
    );

    assert_eq!(
        run.code,
        Some(0),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert!(
        scenario.model.seen().iter().any(|line| line == "gateway"),
        "the split question never reached the chosen model: {:?}\ndaemon log:\n{}",
        scenario.model.seen(),
        scenario.daemon_log()
    );
    assert!(
        !scenario.daemon_log().contains("malformed answer"),
        "the offline model answered the split question\n{}",
        scenario.daemon_log()
    );
}

/// A turn on an `agents.toml` profile picked as the model, as the TUI sends
/// it, delegates a change whose worker runs on that profile's model, not on
/// the daemon's (I-083 R1, when it was `mock`: the user's run wrote nothing, both
/// workers on `mock-backend`).
#[test]
fn a_delegated_change_runs_on_the_profile_its_turn_answered_on() {
    let scenario = Scenario::profile_with_no_model_delegating(append_marker);

    scenario.start_turn(koteli_protocol::ChatAgentStartParams {
        skill: None,
        conversation_id: "01a23100-0000-7000-8000-000000000083".into(),
        root: String::new(),
        history: Vec::new(),
        messages: vec![koteli_protocol::ChatMessage::user(TWO_GROUPS)],
        retry: None,
        previous_manifest: None,
        profile: None,
        model_profile: Some(harness::PICKED_PROFILE.into()),
        model: None,
        reasoning_effort: None,
        system_prompt: None,
        allow_destructive: true,
        interactive_input: false,
        unattended: Some(koteli_protocol::UnattendedMode::Automate),
    });
    let task = settled_task(&scenario);

    assert_eq!(
        task["state"],
        "Merged",
        "{task:#}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    // WHY the steps: the coordinator plans and calls no model; each step's
    // worker does.
    let steps: Vec<serde_json::Value> = all_tasks(&scenario)
        .into_iter()
        .filter(|task| !task["parent_id"].is_null())
        .collect();
    assert_eq!(steps.len(), 2, "two groups, two steps: {steps:#?}");
    for step in steps {
        let status = task_status(&scenario, step["id"].as_str().expect("task id"));
        for attempt in status["timing"]["attempts"].as_array().expect("attempts") {
            assert_eq!(
                attempt["usage"]["model"], "stub-large",
                "an attempt ran off the picked profile: {attempt:#}"
            );
        }
    }
    assert_eq!(
        std::fs::read_to_string(scenario.project().join("src/util.rs")).unwrap(),
        format!("{UTIL_RS}{MARKER}"),
        "the picked profile's edit is not on disk"
    );
}

/// The fixture worker's edit for a new module with a test: its declaration
/// in the crate root and its file, each useless without the other.
fn add_tested_module(path: &str, content: &str) -> String {
    match path {
        "src/lib.rs" => format!("{content}pub mod stats;\n"),
        "src/stats.rs" => "pub fn total(xs: &[u32]) -> u32 { xs.iter().sum() }\n\
             #[cfg(test)]\n\
             mod tests { #[test] fn stats_total() { assert_eq!(super::total(&[1, 2]), 3); } }\n"
            .into(),
        _ => content.to_owned(),
    }
}

/// A new module and the crate root that declares it run on one worker, so
/// the module is compiled and its test runs; split, the root's step failed
/// `E0583` and the module's step passed without being compiled (I-084 R2,
/// seen live). The note beside them is a group of its own: the two alone
/// are one group, which the guard leaves to the turn (I-087 S3).
#[test]
fn a_new_module_and_its_declaration_merge_together() {
    let scenario = Scenario::delegating(add_tested_module);

    let run = ask(&scenario, "TARGETS: src/stats.rs src/lib.rs notes/a.md");

    let task = root_task(&scenario);
    assert_eq!(
        task["state"],
        "Merged",
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    let steps = task["plan"]["steps"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        steps.contains(&serde_json::json!(["src/lib.rs", "src/stats.rs"])),
        "the module and its declaration are not one step: {:#}",
        task["plan"]
    );
    assert_eq!(run.code, Some(0), "{run}");
    let tested = std::process::Command::new("cargo")
        .args(["test", "-q", "stats_total"])
        .current_dir(scenario.project())
        .output()
        .expect("cargo test");
    assert!(
        String::from_utf8_lossy(&tested.stdout).contains("1 passed"),
        "the merged module's test did not run: {}{}",
        String::from_utf8_lossy(&tested.stdout),
        String::from_utf8_lossy(&tested.stderr)
    );
}

/// The task the turn delegated, once it has left the running states.
fn settled_task(scenario: &Scenario) -> serde_json::Value {
    let started = std::time::Instant::now();
    loop {
        let run = scenario.cli(&["--output", "json", "task", "list"], READ_DEADLINE);
        let list = run.json();
        if let Some(task) = list
            .as_array()
            .and_then(|tasks| tasks.iter().find(|task| task["parent_id"].is_null()))
            && !matches!(
                task["state"].as_str(),
                Some("Pending" | "Queued" | "Ready" | "Running" | "Waiting" | "Retrying")
            )
        {
            return task.clone();
        }
        assert!(
            started.elapsed() < ASK_DEADLINE,
            "no task settled: {list:#}\ndaemon log:\n{}",
            scenario.daemon_log()
        );
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// A delegation the user does not allow fails the command and says how to
/// allow it, not "destructive" and not to add acceptance criteria (I-082
/// F19, F20, first seen on a routed change). Since I-087 S2 only the
/// turn's model delegates.
#[test]
fn a_refused_delegation_fails_and_says_how_to_allow_it() {
    let scenario = Scenario::delegating(append_marker);

    let run = scenario.cli(
        &["ask", "--timeout", ASK_TIMEOUT_SECS, "TARGETS: src/util.rs"],
        ASK_DEADLINE,
    );

    assert_eq!(
        run.code,
        Some(5),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert!(
        run.stderr
            .contains("denied run_coding_task: rerun with --yes to allow it"),
        "{run}"
    );
    let all = format!("{}{}", run.stdout, run.stderr);
    assert!(!all.contains("destructive"), "{run}");
    assert!(!all.contains("acceptance criteria"), "{run}");
    assert_eq!(
        std::fs::read_to_string(scenario.project().join("src/util.rs")).unwrap(),
        UTIL_RS,
        "a refused delegation changed the file"
    );
    let tasks = all_tasks(&scenario);
    assert!(
        tasks.is_empty(),
        "a refused delegation started a task: {tasks:?}"
    );
}

/// A provider logged in with only its base URL answers with no key sent
/// (I-083 R6: `login kilo` with no key succeeded, then every model was
/// refused "API key required", though the gateway serves free models
/// without one).
#[test]
fn a_provider_logged_in_without_a_key_answers_without_one() {
    let scenario = Scenario::keyless_login(append_marker);
    let model = format!("{}/stub", harness::KEYLESS_PROVIDER);

    let run = scenario.cli(
        &[
            "ask",
            "--timeout",
            ASK_TIMEOUT_SECS,
            "--model",
            &model,
            "What does add do?",
        ],
        ASK_DEADLINE,
    );

    assert_eq!(
        run.code,
        Some(0),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert!(
        run.stdout
            .contains(&format!("{ANSWER_PREFIX}What does add do?")),
        "the keyless provider did not answer\n{run}"
    );
    let keys = scenario.model.keys_seen();
    assert!(
        !keys.is_empty() && keys.iter().all(String::is_empty),
        "a key was sent: {keys:?}"
    );
}

#[test]
fn a_question_is_answered_by_the_configured_model() {
    let scenario = Scenario::start(append_marker);

    let run = ask(&scenario, "What does add do?");

    assert_eq!(run.code, Some(0), "{run}");
    assert!(
        run.stdout
            .contains(&format!("{ANSWER_PREFIX}What does add do?")),
        "the model's answer is not printed\n{run}"
    );
    assert!(
        scenario
            .model
            .seen()
            .iter()
            .any(|line| line.starts_with("chat answers")),
        "the fixture model answered no chat turn: {:?}",
        scenario.model.seen()
    );
    // WHY the JSON: its empty list is the same on any daemon, where the
    // text of one without coding tasks says why it has none (I-101 M2).
    let tasks = scenario.cli(&["--output", "json", "task", "list"], READ_DEADLINE);
    assert_eq!(
        tasks.json(),
        serde_json::json!([]),
        "a question made a task\n{tasks}"
    );
}

#[test]
fn a_delegated_change_merges_and_every_record_agrees() {
    let scenario = Scenario::delegating(append_marker);

    let run = ask(&scenario, TWO_GROUPS);

    assert_eq!(
        run.code,
        Some(0),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    let task = root_task(&scenario);
    let id = task["id"].as_str().expect("task id").to_owned();
    // Progress and the task's outcome go to stderr; stdout keeps the answer.
    assert!(run.stderr.contains(&format!("task {id} Merged")), "{run}");

    let on_disk = std::fs::read_to_string(scenario.project().join("src/util.rs")).unwrap();
    assert_eq!(
        on_disk,
        format!("{UTIL_RS}{MARKER}"),
        "the merged change is not on disk"
    );

    let status = task_status(&scenario, &id);
    assert_eq!(status["verification"], "VERIFIED", "{status:#}");
    let world = scenario.cli(&["world", "entity", "src/util.rs"], READ_DEADLINE);
    assert!(
        world
            .stdout
            .contains(&format!("file:src/util.rs v1 by {id}")),
        "the world does not name the task as the file's maker\n{world}"
    );
    let memory = scenario.cli(&["memory", "list"], READ_DEADLINE);
    assert!(
        memory.stdout.contains(&id) && memory.stdout.contains("merged"),
        "project memory does not record the merge\n{memory}"
    );
}

#[test]
fn a_change_that_breaks_a_test_is_rejected_and_left_off_disk() {
    let scenario = Scenario::delegating(break_helper);

    let run = ask(&scenario, TWO_GROUPS);

    // 5: the operation failed (the CLI exit contract).
    assert_eq!(run.code, Some(5), "{run}");
    assert!(
        run.stderr
            .contains("discarded with it, so nothing was applied."),
        "{run}"
    );
    let task = root_task(&scenario);
    assert_eq!(task["state"], "Failed", "{task:#}");
    // WHY the step: it changed `src/util.rs` and ran the check that refused
    // it; the split task failed with it.
    let step = step_changing(&scenario, &task, "src/util.rs");
    let id = step["id"].as_str().expect("task id").to_owned();
    let status = task_status(&scenario, &id);
    assert_eq!(status["verification"], "FAILED", "{status:#}");
    let attempts = status["timing"]["attempts"]
        .as_array()
        .unwrap_or_else(|| panic!("no attempts: {status:#}"));
    let last = attempts.last().expect("an attempt");
    assert_eq!(last["outcome"], "failed", "{status:#}");
    assert_eq!(last["failure"], "checks", "{status:#}");
    let failed: Vec<&str> = last["checks"]
        .as_array()
        .expect("checks")
        .iter()
        .filter(|check| check["status"] == "failed")
        .filter_map(|check| check["name"].as_str())
        .collect();
    assert_eq!(
        failed,
        ["Tests"],
        "only the broken test should fail: {status:#}"
    );
    let on_disk = std::fs::read_to_string(scenario.project().join("src/util.rs")).unwrap();
    assert_eq!(
        on_disk, UTIL_RS,
        "a change failing its test reached the disk"
    );
}

/// `ask --agent build` for a change naming `src/util.rs`.
fn named_agent_change(scenario: &Scenario) -> Run {
    scenario.cli(
        &[
            "ask",
            "--yes",
            "--timeout",
            ASK_TIMEOUT_SECS,
            "--agent",
            "build",
            "change src/util.rs to add a comment",
        ],
        ASK_DEADLINE,
    )
}

/// What the fixture model saw of chat turns: their answers and delegations,
/// not the worker's or the gateway's calls.
fn chat_calls(scenario: &Scenario) -> Vec<String> {
    scenario
        .model
        .seen()
        .into_iter()
        .filter(|line| line.starts_with("chat "))
        .collect()
}

/// A turn of `conversation` as a client sends it: `history` is the
/// conversation before it, and `message` the user's new message.
fn turn(
    conversation: &str,
    history: Vec<koteli_protocol::ChatMessage>,
    message: &str,
) -> koteli_protocol::ChatAgentStartParams {
    koteli_protocol::ChatAgentStartParams {
        skill: None,
        conversation_id: conversation.into(),
        root: String::new(),
        history,
        messages: vec![koteli_protocol::ChatMessage::user(message)],
        retry: None,
        previous_manifest: None,
        profile: None,
        model_profile: None,
        model: None,
        reasoning_effort: None,
        system_prompt: None,
        allow_destructive: true,
        interactive_input: false,
        unattended: Some(koteli_protocol::UnattendedMode::Automate),
    }
}

/// The only session's messages, once its last turn completed and it holds
/// more than the `before` it held when that turn started.
fn settled_session(scenario: &Scenario, before: usize) -> Vec<koteli_protocol::ChatMessage> {
    let started = std::time::Instant::now();
    loop {
        let list = scenario.cli(&["--output", "json", "session", "list"], READ_DEADLINE);
        let session = list
            .stdout
            .lines()
            .find_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .unwrap_or_default();
        let grown = session["message_count"]
            .as_u64()
            .and_then(|count| usize::try_from(count).ok())
            .is_some_and(|count| count > before);
        match session["last_outcome"].as_str() {
            Some("completed") if grown => return scenario.only_session_messages(),
            Some("failed" | "cancelled" | "interrupted") => panic!(
                "the turn ended: {session}\ndaemon log:\n{}",
                scenario.daemon_log()
            ),
            _ => {}
        }
        assert!(
            started.elapsed() < ASK_DEADLINE,
            "the turn did not complete\n{list}\ndaemon log:\n{}",
            scenario.daemon_log()
        );
        std::thread::sleep(Duration::from_millis(300));
    }
}

/// I-087 S2: under `[router] mode = "advise"` (the default until I-098 S2),
/// an auto turn asking to change a named project file reaches the model
/// with the conversation before it, where the daemon delegated it with no
/// model call; no task starts unless the model delegates one.
#[test]
fn a_change_naming_a_file_reaches_the_model_with_the_conversation() {
    let scenario = Scenario::advising(append_marker);
    let conversation = "01a23100-0000-7000-8000-000000000087";

    scenario.start_turn(turn(conversation, Vec::new(), "what does helper do"));
    let history = settled_session(&scenario, 0);
    let before = history.len();
    scenario.start_turn(turn(conversation, history, "now fix that in src/util.rs"));
    settled_session(&scenario, before);

    let requests = scenario.model.user_messages();
    let second = requests
        .iter()
        .find(|users| {
            users
                .iter()
                .any(|text| text == "now fix that in src/util.rs")
        })
        .unwrap_or_else(|| {
            panic!(
                "the second message never reached the model: {:?}\ndaemon log:\n{}",
                scenario.model.seen(),
                scenario.daemon_log()
            )
        });
    assert!(
        second.iter().any(|text| text == "what does helper do"),
        "turn one was not sent with it: {second:?}"
    );
    assert_eq!(
        chat_calls(&scenario),
        [
            format!("chat answers \"{ANSWER_PREFIX}what does helper do\""),
            format!("chat answers \"{ANSWER_PREFIX}now fix that in src/util.rs\""),
        ]
    );
    let tasks = all_tasks(&scenario);
    assert!(tasks.is_empty(), "a task started: {tasks:?}");
    assert_eq!(
        scenario.model.routing_notes().last().map(String::as_str),
        Some(
            "Routing: new_task with targets src/util.rs \
             (names src/util.rs and asks to fix; scope project)"
        )
    );
}

/// A change naming a file that does not exist yet is routed with it as a
/// target (I-083 R3: the live run dropped `src/stats.rs`, and the worker
/// inlined the module). Since I-087 S2 the turn's model reads that in its
/// routing note, and no task starts without it.
#[test]
fn a_change_naming_a_new_file_tells_the_model_it_is_a_target() {
    let scenario = Scenario::advising(append_marker);

    let run = ask(
        &scenario,
        "create a new module src/stats.rs and declare it in src/lib.rs",
    );

    assert_eq!(
        run.code,
        Some(0),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert_eq!(
        scenario.model.routing_notes(),
        ["Routing: new_task with targets src/lib.rs, src/stats.rs \
             (names src/lib.rs, src/stats.rs and asks to create; scope project)"],
        "{:?}",
        scenario.model.seen()
    );
    assert_eq!(
        chat_calls(&scenario).len(),
        1,
        "{:?}",
        scenario.model.seen()
    );
    let tasks = all_tasks(&scenario);
    assert!(
        tasks.is_empty(),
        "a task started without the model: {tasks:?}"
    );
}

/// The user's own greenfield prompt (I-083, I-084).
const GREENFIELD_PROMPT: &str = "create some useful cli for linux terminal qol";

/// In an empty project a change that names no file is project work over
/// `.` (I-086 S1, which delegated it with no chat model call). Since I-087
/// S2 it reaches the turn's model with that note, and the model builds it
/// itself or delegates it.
#[test]
fn a_build_request_in_an_empty_project_reaches_the_model_as_project_work() {
    let scenario = Scenario::empty_project_advising(append_marker);

    let run = ask(&scenario, GREENFIELD_PROMPT);

    assert_eq!(
        run.code,
        Some(0),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert_eq!(
        chat_calls(&scenario),
        [format!(
            "chat answers \"{ANSWER_PREFIX}{GREENFIELD_PROMPT}\""
        )]
    );
    assert_eq!(
        scenario.model.routing_notes(),
        ["Routing: new_task with targets . (asks to create in an empty project; scope project)"]
    );
    let tasks = all_tasks(&scenario);
    assert!(
        tasks.is_empty(),
        "a task started without the model: {tasks:?}"
    );
}

/// The same request in a project that has files stays the turn model's to
/// handle: the router starts no task for it.
#[test]
fn a_build_request_in_a_project_with_files_reaches_the_model() {
    let scenario = Scenario::start(append_marker);

    let run = ask(&scenario, GREENFIELD_PROMPT);

    assert_eq!(run.code, Some(0), "{run}");
    assert_eq!(
        chat_calls(&scenario),
        [format!(
            "chat answers {:?}",
            format!("{ANSWER_PREFIX}{GREENFIELD_PROMPT}")
        )],
        "{:?}",
        scenario.model.seen()
    );
    let list = scenario.cli(&["--output", "json", "task", "list"], READ_DEADLINE);
    assert_eq!(list.code, Some(0), "{list}");
    let list = list.json();
    let tasks = list
        .as_array()
        .or_else(|| list["tasks"].as_array())
        .cloned()
        .unwrap_or_default();
    assert!(tasks.is_empty(), "a task started: {tasks:?}");
}

/// I-086 S2: in a project with files a change that names no file reaches the
/// turn's model as a new task whose targets it chooses, where the router
/// called it an `answer`, and the request is kept for later turns instead of
/// being marked ephemeral.
#[test]
fn a_change_naming_nothing_in_a_project_with_files_reaches_the_model_as_a_task() {
    let scenario = Scenario::advising(append_marker);

    let run = ask(&scenario, "add a --verbose flag that prints each step");

    assert_eq!(
        run.code,
        Some(0),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert_eq!(
        scenario.model.routing_notes(),
        [
            "Routing: new_task (asks to add but names no project file or definition; \
             scope project)"
        ],
        "{:?}",
        scenario.model.seen()
    );
    let messages = scenario.only_session_messages();
    assert!(
        messages
            .iter()
            .any(|message| message.content.contains("--verbose")),
        "the request is not stored: {messages:?}"
    );
    let ephemeral: Vec<_> = messages
        .iter()
        .filter(|message| message.scope.as_deref() == Some("ephemeral"))
        .collect();
    assert!(ephemeral.is_empty(), "marked ephemeral: {ephemeral:?}");
    // WHY none: the line is advice to the model, which finds the files; as
    // a notice to the user it would read as advice meant for them.
    let notices: Vec<_> = messages
        .iter()
        .filter(|message| message.content.starts_with("Routing:"))
        .collect();
    assert!(notices.is_empty(), "a routing notice: {notices:?}");
}

/// Every task the daemon knows, from `task list --output json`.
fn all_tasks(scenario: &Scenario) -> Vec<serde_json::Value> {
    let run = scenario.cli(&["--output", "json", "task", "list"], READ_DEADLINE);
    assert_eq!(run.code, Some(0), "task list failed\n{run}");
    let list = run.json();
    list.as_array()
        .or_else(|| list["tasks"].as_array())
        .cloned()
        .unwrap_or_default()
}

/// I-087 S1: in auto mode the turn makes a change itself, through its own
/// writing tool, where it could only read and delegate; the `Routing:`
/// note no longer tells it to delegate.
#[test]
fn in_auto_mode_the_turn_makes_a_change_itself() {
    let scenario = Scenario::advising(append_marker);

    let run = ask(&scenario, CHAT_FIX_PROMPT);

    assert_eq!(
        run.code,
        Some(0),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    // WHY the whole exchange: one write, then the answer to its result,
    // and no worker or gateway call, so nothing was delegated.
    assert_eq!(
        scenario.model.seen(),
        ["chat writes \"src/util.rs\"", "tool result"],
        "the turn did not write the file itself"
    );
    assert_eq!(
        std::fs::read_to_string(scenario.project().join("src/util.rs")).unwrap(),
        CHAT_WRITE,
        "the turn's own change is not on disk"
    );
    let tasks = all_tasks(&scenario);
    assert!(tasks.is_empty(), "a task started: {tasks:?}");
    // WHY twice: the note rides on each model call of the turn.
    let note =
        "Routing: new_task (asks to fix but names no project file or definition; scope project)";
    assert_eq!(scenario.model.routing_notes(), [note, note]);
}

/// I-087 S1: the turn's own write is still confirmed. Without `--yes` it is
/// denied, nothing changes, and `ask` fails as for a denied delegation,
/// since the change asked for was not made (I-082 F20).
#[test]
fn in_auto_mode_a_denied_write_changes_nothing_and_fails_the_command() {
    let scenario = Scenario::start(append_marker);

    let run = scenario.cli(
        &["ask", "--timeout", ASK_TIMEOUT_SECS, CHAT_FIX_PROMPT],
        ASK_DEADLINE,
    );

    assert_eq!(
        run.code,
        Some(5),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert!(
        run.stderr
            .contains("denied write_file: rerun with --yes to allow it"),
        "{run}"
    );
    assert_eq!(
        std::fs::read_to_string(scenario.project().join("src/util.rs")).unwrap(),
        UTIL_RS,
        "a denied write changed the file"
    );
    let tasks = all_tasks(&scenario);
    assert!(tasks.is_empty(), "a task started: {tasks:?}");
}

/// I-087 D1: an auto turn's commands are each confirmed, even one the
/// shell's risk check runs unasked for a `build` turn. Without `--yes` the
/// `build` turn's `ls` runs and the auto turn's is denied, and `ask` still
/// succeeds, since a refused command changed nothing.
#[test]
fn in_auto_mode_each_command_is_confirmed() {
    let scenario = Scenario::start(append_marker);
    let unconfirmed = |agent: &[&str]| {
        let mut args = vec!["ask", "--timeout", ASK_TIMEOUT_SECS];
        args.extend_from_slice(agent);
        args.push(CHAT_COMMAND_PROMPT);
        scenario.cli(&args, ASK_DEADLINE)
    };

    let build = unconfirmed(&["--agent", "build"]);
    assert_eq!(build.code, Some(0), "{build}");
    assert!(!build.stderr.contains("denied bash"), "{build}");
    assert!(
        build.stdout.contains(COMMAND_PREFIX) && build.stdout.contains("Cargo.toml"),
        "the build turn's ls did not run\n{build}"
    );

    let auto = unconfirmed(&[]);
    assert_eq!(
        auto.code,
        Some(0),
        "{auto}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert!(
        auto.stderr
            .contains("denied bash: rerun with --yes to allow it"),
        "{auto}"
    );
    assert!(
        auto.stdout.contains(COMMAND_PREFIX) && auto.stdout.contains("bash was not run"),
        "{auto}"
    );
    assert!(!auto.stdout.contains("Cargo.toml"), "{auto}");
    assert_eq!(
        scenario.model.seen(),
        [
            "chat runs \"ls\"",
            "command result",
            "chat runs \"ls\"",
            "command result"
        ]
    );
}

/// A `build` turn asked for a change naming no file writes it itself
/// (I-087 S1: `decide` had taken a named agent's writing tools away, and
/// since S2 it is read as `advise`).
#[test]
fn a_named_agent_keeps_its_writing_tools() {
    let scenario = Scenario::start(append_marker);

    let run = scenario.cli(
        &[
            "ask",
            "--yes",
            "--timeout",
            ASK_TIMEOUT_SECS,
            "--agent",
            "build",
            CHAT_FIX_PROMPT,
        ],
        ASK_DEADLINE,
    );

    assert_eq!(
        run.code,
        Some(0),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert_eq!(
        scenario.model.seen(),
        ["chat writes \"src/util.rs\"", "tool result"],
        "the build turn did not write the file itself"
    );
    assert_eq!(
        std::fs::read_to_string(scenario.project().join("src/util.rs")).unwrap(),
        CHAT_WRITE
    );
}

/// A named agent's turn asked to change a named project file runs on its
/// model, which answers it, and no task starts (I-087 S2; `[router] mode =
/// "decide"`, the default since I-082 S5, delegated it with no model call).
#[test]
fn a_named_agent_runs_a_change_naming_a_file_on_its_model() {
    let scenario = Scenario::start(append_marker);

    let run = named_agent_change(&scenario);

    assert_named_agent_answered(&scenario, &run);
}

/// The `build` agent's model answered [`named_agent_change`], and no task
/// started.
fn assert_named_agent_answered(scenario: &Scenario, run: &Run) {
    assert_eq!(
        run.code,
        Some(0),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert!(
        run.stdout.contains(ANSWER_PREFIX),
        "the build agent's model did not answer\n{run}"
    );
    assert_eq!(
        chat_calls(scenario).len(),
        1,
        "expected one chat model call: {:?}",
        scenario.model.seen()
    );
    let tasks = all_tasks(scenario);
    assert!(tasks.is_empty(), "a task started: {tasks:?}");
}

/// A `[router] mode = "decide"` setting is read as `advise` with a warning,
/// in the daemon's log and from `config validate`, so a configuration
/// written for it still loads (I-087 S2).
#[test]
fn a_decide_setting_is_read_as_advise_with_a_warning() {
    let scenario = Scenario::configured(append_marker, "[router]\nmode = \"decide\"\n");
    let warning = "[router] mode = \"decide\" is read as \"advise\"";

    let run = named_agent_change(&scenario);
    let validate = scenario.cli(&["config", "validate"], READ_DEADLINE);

    assert_named_agent_answered(&scenario, &run);
    assert!(
        scenario.daemon_log().contains(warning),
        "the daemon did not warn:\n{}",
        scenario.daemon_log()
    );
    assert_eq!(validate.code, Some(0), "{validate}");
    assert!(
        validate
            .stderr
            .contains(&format!("warning: koteli.toml's {warning}")),
        "{validate}"
    );
}
