//! The MCP client, linked (I-096 S2, [ADR-0021]): a server in
//! `[mcp_servers]` has its tools offered to a turn as
//! `mcp__<server>__<tool>`, and none are offered with no server or with the
//! shell off; a call is confirmed unless the entry allows it, and its result
//! returns as untrusted data labelled with the server and the tool; a server
//! that exits is started again on the next turn, and one that fails to start
//! is logged while the turn goes on ([testing strategy]). `koteli-cli mcp
//! list` and `/mcp` in the in-process and resumed chats show each server's
//! state and tools (I-096 S3).
//!
//! [ADR-0021]: ../../../../docs/adr/0021-extensions-mcp-first.md
//! [testing strategy]: ../../../../docs/quality/testing-strategy.md#linked-tests

use std::path::{Path, PathBuf};

use super::{ASK_DEADLINE, ASK_TIMEOUT_SECS, append_marker, ask};
use crate::fixture_model::{MCP_DONE, SeenRequest};
use crate::harness::{Run, Scenario};

const SERVER: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../crates/infrastructure/tests/fixtures/mcp_server.py"
);

fn quoted(text: &str) -> String {
    serde_json::to_string(text).unwrap()
}

/// A `[mcp_servers.<name>]` table running the fixture server with `flags`,
/// its events logged to `log`, and `extra` lines.
fn server(name: &str, log: &Path, flags: &[&str], extra: &str) -> String {
    let mut args = vec![
        quoted(SERVER),
        quoted("--log"),
        quoted(&log.display().to_string()),
    ];
    args.extend(flags.iter().map(|flag| quoted(flag)));
    format!(
        "[mcp_servers.{name}]\ncommand = \"python3\"\nargs = [{}]\n{extra}\n",
        args.join(", ")
    )
}

/// A scenario whose home `koteli.toml` holds `toml`, and the log path its
/// servers write to, inside the scenario's directory.
fn scenario(toml: impl Fn(&Path) -> String) -> (Scenario, PathBuf) {
    let logs = tempfile::TempDir::new().unwrap().keep();
    let config = toml(&logs);
    (Scenario::configured(append_marker, &config), logs)
}

fn events(log: &Path, kind: &str) -> usize {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .filter(|line| line.contains(&format!("\"event\": \"{kind}\"")))
        .count()
}

fn chat_requests(scenario: &Scenario) -> Vec<SeenRequest> {
    scenario
        .model
        .requests()
        .into_iter()
        .filter(|request| request.line.starts_with("chat "))
        .collect()
}

fn mcp_tools(request: &SeenRequest) -> Vec<String> {
    let mut tools: Vec<String> = request
        .tools
        .iter()
        .filter(|tool| tool.starts_with("mcp__"))
        .cloned()
        .collect();
    tools.sort();
    tools
}

fn ask_yes(scenario: &Scenario, prompt: &str) -> Run {
    scenario.cli(
        &["ask", "--yes", "--timeout", ASK_TIMEOUT_SECS, prompt],
        ASK_DEADLINE,
    )
}

fn ask_unconfirmed(scenario: &Scenario, prompt: &str) -> Run {
    scenario.cli(
        &["ask", "--timeout", ASK_TIMEOUT_SECS, prompt],
        ASK_DEADLINE,
    )
}

#[test]
fn a_configured_servers_tools_are_offered_and_with_no_server_none_are() {
    let (scenario, logs) = scenario(|logs| server("fixture", &logs.join("fixture.log"), &[], ""));
    let run = ask(&scenario, "what can you do here?");
    assert_eq!(
        run.code,
        Some(0),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );

    let first = &chat_requests(&scenario)[0];
    assert_eq!(
        mcp_tools(first),
        [
            "mcp__fixture__codename",
            "mcp__fixture__crash",
            "mcp__fixture__env",
            "mcp__fixture__fail",
            "mcp__fixture__slow"
        ]
    );
    assert_eq!(events(&logs.join("fixture.log"), "start"), 1);

    let plain = Scenario::start(append_marker);
    let run = ask(&plain, "what can you do here?");
    assert_eq!(run.code, Some(0), "{run}");
    assert_eq!(mcp_tools(&chat_requests(&plain)[0]), Vec::<String>::new());
}

#[test]
fn a_call_is_confirmed_and_its_result_returns_as_untrusted_data() {
    let (scenario, logs) = scenario(|logs| server("fixture", &logs.join("fixture.log"), &[], ""));
    let log = logs.join("fixture.log");
    let prompt = r#"MCP mcp__fixture__codename {"version": "0.2.0"}"#;

    let denied = ask_unconfirmed(&scenario, prompt);
    assert!(
        denied
            .stderr
            .contains("denied mcp__fixture__codename: rerun with --yes to allow it"),
        "{denied}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert_eq!(
        events(&log, "call"),
        0,
        "a denied call never reached the server"
    );

    let from = scenario.model.requests().len();
    let run = ask_yes(&scenario, prompt);
    assert_eq!(run.code, Some(0), "{run}");
    assert!(run.stdout.contains(MCP_DONE), "{run}");
    assert_eq!(events(&log, "call"), 1);
    let result = scenario
        .model
        .requests()
        .into_iter()
        .skip(from)
        .find(|request| request.line == "chat mcp result")
        .and_then(|request| request.tool_results.last().cloned())
        .unwrap_or_else(|| panic!("no request carried the result\n{run}"));
    let value: serde_json::Value =
        serde_json::from_str(&result).unwrap_or_else(|_| panic!("not wrapped as data: {result}"));
    assert_eq!(
        value["koteli_untrusted_data"]["source"],
        "mcp:fixture:codename"
    );
    assert_eq!(
        value["koteli_untrusted_data"]["content"],
        "codename of 0.2.0: Quiet Falcon"
    );
}

#[test]
fn a_tool_the_entry_allows_runs_unconfirmed() {
    let (scenario, logs) = scenario(|logs| {
        server(
            "fixture",
            &logs.join("fixture.log"),
            &[],
            "allow = [\"codename\"]",
        )
    });

    let run = ask_unconfirmed(&scenario, r#"MCP mcp__fixture__codename {"version": "1"}"#);

    assert!(!run.stderr.contains("denied"), "{run}");
    assert!(run.stdout.contains(MCP_DONE), "{run}");
    assert_eq!(events(&logs.join("fixture.log"), "call"), 1);
}

#[test]
fn a_server_that_exits_is_started_again_and_one_that_fails_is_reported() {
    let (scenario, logs) = scenario(|logs| {
        server("fixture", &logs.join("fixture.log"), &[], "")
            + &server("broken", &logs.join("broken.log"), &["--fail-start"], "")
    });
    let log = logs.join("fixture.log");

    let crashed = ask_yes(&scenario, "MCP mcp__fixture__crash {}");
    assert_eq!(crashed.code, Some(0), "{crashed}");
    let again = ask_yes(&scenario, r#"MCP mcp__fixture__codename {"version": "1"}"#);
    assert_eq!(again.code, Some(0), "{again}");
    assert!(again.stdout.contains(MCP_DONE), "{again}");

    assert_eq!(events(&log, "start"), 2, "started again after it exited");
    assert_eq!(events(&log, "call"), 2);
    assert!(
        chat_requests(&scenario).iter().all(|request| !request
            .tools
            .iter()
            .any(|tool| tool.starts_with("mcp__broken__"))),
        "the broken server offers nothing"
    );
    let daemon_log = scenario.daemon_log();
    assert!(
        daemon_log.contains("mcp server failed to start") && daemon_log.contains("broken"),
        "the failure is logged"
    );
}

#[test]
fn a_turn_whose_profile_has_no_bash_gets_no_server_tools() {
    let (mut scenario, logs) =
        scenario(|logs| server("fixture", &logs.join("fixture.log"), &[], ""));
    let agents = scenario.home().join(".koteli/agents.toml");
    let mut profiles = std::fs::read_to_string(&agents).unwrap();
    profiles.push_str(
        "\n[agent.reader]\nmodel = \"stub\"\ndescription = \"Reads only\"\n\
         prompt = { inline = \"You read code.\" }\n\
         tools = { write = false, read = true, bash = false, web = false }\n",
    );
    std::fs::write(&agents, profiles).unwrap();
    scenario.restart_daemon();

    let run = scenario.cli(
        &[
            "ask",
            "--yes",
            "--timeout",
            ASK_TIMEOUT_SECS,
            "--agent",
            "reader",
            "what can you do here?",
        ],
        ASK_DEADLINE,
    );

    assert_eq!(
        run.code,
        Some(0),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    // WHY any request: a profile turn's answer is not labelled `chat …`.
    let request = scenario
        .model
        .requests()
        .pop()
        .unwrap_or_else(|| panic!("no request\n{run}"));
    assert!(
        !request.tools.iter().any(|tool| tool == "bash"),
        "the profile has no bash: {:?}",
        request.tools
    );
    assert_eq!(mcp_tools(&request), Vec::<String>::new());
    assert_eq!(
        events(&logs.join("fixture.log"), "start"),
        0,
        "never started"
    );
}

/// A running server whose `codename` runs unconfirmed, a broken one, and a
/// disabled one.
fn three_servers(logs: &Path) -> String {
    server(
        "fixture",
        &logs.join("fixture.log"),
        &[],
        "allow = [\"codename\"]",
    ) + &server("broken", &logs.join("broken.log"), &["--fail-start"], "")
        + &server("off", &logs.join("off.log"), &[], "enabled = false")
}

#[test]
fn mcp_list_shows_each_servers_state_and_tools() {
    let (scenario, logs) = scenario(three_servers);

    let text = scenario.cli(&["mcp", "list"], super::READ_DEADLINE);
    assert_eq!(
        text.code,
        Some(0),
        "{text}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    for expected in [
        "MCP servers:",
        "  broken (failed): python3 — ",
        "  fixture (running): python3",
        "    mcp__fixture__codename — A release's codename. (runs unconfirmed)",
        "    mcp__fixture__crash — Answers, then exits.",
        "  off (disabled): python3",
    ] {
        assert!(
            text.stdout.contains(expected),
            "{expected:?} missing\n{text}"
        );
    }
    assert!(
        !text
            .stdout
            .contains("mcp__fixture__crash — Answers, then exits. (runs unconfirmed)"),
        "{text}"
    );
    assert_eq!(
        events(&logs.join("off.log"), "start"),
        0,
        "a disabled server is not started"
    );

    let json = scenario.cli(&["--output", "json", "mcp", "list"], super::READ_DEADLINE);
    assert_eq!(json.code, Some(0), "{json}");
    let servers: Vec<serde_json::Value> = json
        .stdout
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let states: Vec<(&str, &str)> = servers
        .iter()
        .map(|server| {
            (
                server["name"].as_str().unwrap(),
                server["state"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        states,
        [
            ("broken", "failed"),
            ("fixture", "running"),
            ("off", "disabled")
        ]
    );
    assert!(
        servers[0]["reason"]
            .as_str()
            .is_some_and(|reason| !reason.is_empty()),
        "{json}"
    );
}

#[test]
fn slash_mcp_lists_the_servers_in_the_in_process_and_resumed_chats() {
    let (scenario, _logs) = scenario(three_servers);
    let base_url = scenario.model.base_url();

    let in_process = scenario.cli_typed(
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
        "/mcp\n/exit\n",
        ASK_DEADLINE,
    );
    assert_eq!(in_process.code, Some(0), "{in_process}");
    assert!(
        in_process.stdout.contains("  fixture (running): python3"),
        "{in_process}"
    );
    assert!(
        in_process
            .stdout
            .contains("    mcp__fixture__codename — A release's codename. (runs unconfirmed)"),
        "{in_process}"
    );

    let started = scenario.cli(
        &[
            "ask",
            "--yes",
            "--output",
            "json",
            "--timeout",
            ASK_TIMEOUT_SECS,
            "hello",
        ],
        ASK_DEADLINE,
    );
    assert_eq!(started.code, Some(0), "{started}");
    let session = started.json()["session"]
        .as_str()
        .unwrap_or_else(|| panic!("no session\n{started}"))
        .to_owned();
    let resumed = scenario.cli_typed(
        &["chat", "--resume", &session],
        "/mcp\n/exit\n",
        ASK_DEADLINE,
    );
    assert_eq!(
        resumed.code,
        Some(0),
        "{resumed}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert!(
        resumed.stdout.contains("  broken (failed): python3 — "),
        "{resumed}"
    );
    assert!(
        resumed.stdout.contains("  off (disabled): python3"),
        "{resumed}"
    );
}
