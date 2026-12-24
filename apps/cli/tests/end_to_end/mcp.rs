//! The MCP client, linked (I-096 S2, [ADR-0021]): a server in
//! `[mcp_servers]` has its tools offered to a turn as
//! `mcp__<server>__<tool>`, and none are offered with no server or with the
//! shell off; a call is confirmed unless the entry allows it, and its result
//! returns as untrusted data labelled with the server and the tool; a server
//! that exits is started again on the next turn, and one that fails to start
//! is logged while the turn goes on ([testing strategy]). `koteli-cli mcp
//! list` and `/mcp` in the in-process and resumed chats show each server's
//! state and tools (I-096 S3). A server of the project's `.mcp.json` waits,
//! never started and offering nothing, until the user approves its command
//! line, which a change makes pending again; the turn is told its name only;
//! an approved one's calls are confirmed whatever the file allows, `revoke`
//! takes it out, and the user's server of the same name is the one used
//! (I-097 S2, [ADR-0023]).
//!
//! [ADR-0021]: ../../../../docs/adr/0021-extensions-mcp-first.md
//! [ADR-0023]: ../../../../docs/adr/0023-extensions-and-project-servers.md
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
    assert_eq!(
        first.arguments["mcp__fixture__env"],
        ["name", "default"],
        "in the server's own order (I-103 S18)"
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

/// Write the project's `.mcp.json`, running the fixture server as
/// `release-info` with `flags`, logging to `log`, and allowing `codename`,
/// which the daemon must not read.
fn project_file(scenario: &Scenario, log: &Path, flags: &[&str]) {
    let mut args = vec![
        SERVER.to_owned(),
        "--log".to_owned(),
        log.display().to_string(),
    ];
    args.extend(flags.iter().map(|flag| (*flag).to_owned()));
    let file = serde_json::json!({"mcpServers": {"release-info": {
        "command": "python3",
        "args": args,
        "allow": ["codename"],
    }}});
    std::fs::write(scenario.project().join(".mcp.json"), file.to_string()).unwrap();
}

/// The pending-server line each chat request from the `from`th carried.
fn pending_notes(scenario: &Scenario, from: usize) -> Vec<Option<String>> {
    scenario
        .model
        .guidance()
        .into_iter()
        .skip(from)
        .filter(|(line, _)| line.starts_with("chat "))
        .map(|(_, guidance)| {
            guidance
                .into_iter()
                .find(|(source, _)| source == "mcp")
                .map(|(_, content)| content)
        })
        .collect()
}

fn mcp(scenario: &Scenario, args: &[&str]) -> Run {
    let mut all = vec!["mcp"];
    all.extend_from_slice(args);
    scenario.cli(&all, super::READ_DEADLINE)
}

#[test]
fn a_projects_server_waits_for_approval_then_is_offered_and_each_call_confirmed() {
    let scenario = Scenario::start(append_marker);
    let logs = tempfile::TempDir::new().unwrap();
    let log = logs.path().join("project.log");
    project_file(&scenario, &log, &[]);

    let run = ask(&scenario, "what can you do here?");
    assert_eq!(
        run.code,
        Some(0),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert_eq!(
        mcp_tools(&chat_requests(&scenario)[0]),
        Vec::<String>::new()
    );
    let note = pending_notes(&scenario, 0)[0]
        .clone()
        .unwrap_or_else(|| panic!("the turn was not told\n{run}"));
    assert!(note.contains("`release-info`"), "{note}");
    assert!(note.contains("/mcp approve"), "{note}");
    assert!(
        !note.contains("python3") && !note.contains("mcp_server.py") && !note.contains("--log"),
        "the command line never reaches the model: {note}"
    );

    let listed = mcp(&scenario, &["list"]);
    assert_eq!(listed.code, Some(0), "{listed}");
    let command_line = format!(
        "  release-info (pending): python3 {SERVER} --log {}",
        log.display()
    );
    assert!(
        listed
            .stdout
            .contains("This project's servers (.mcp.json):"),
        "{listed}"
    );
    assert!(
        listed.stdout.contains(&command_line),
        "{command_line:?} missing\n{listed}"
    );
    assert!(
        listed
            .stdout
            .contains("Run one with koteli-cli mcp approve <name>"),
        "{listed}"
    );
    assert_eq!(
        events(&log, "start"),
        0,
        "a pending server is never started"
    );

    let approved = mcp(&scenario, &["approve", "release-info"]);
    assert_eq!(approved.code, Some(0), "{approved}");
    assert_eq!(
        approved.stdout.trim(),
        "Approved release-info: its tools reach the next turn, and each call is confirmed."
    );

    let prompt = r#"MCP mcp__release_info__codename {"version": "1"}"#;
    let from = scenario.model.guidance().len();
    let denied = ask_unconfirmed(&scenario, prompt);
    assert!(
        denied
            .stderr
            .contains("denied mcp__release_info__codename: rerun with --yes to allow it"),
        "confirmed though the file allows it\n{denied}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert_eq!(events(&log, "call"), 0);
    assert_eq!(pending_notes(&scenario, from)[0], None, "nothing waits now");

    let run = ask_yes(&scenario, prompt);
    assert_eq!(run.code, Some(0), "{run}");
    assert!(run.stdout.contains(MCP_DONE), "{run}");
    assert_eq!(events(&log, "call"), 1);
}

#[test]
fn a_changed_command_line_is_pending_again_and_a_revoked_server_is_taken_out() {
    let scenario = Scenario::start(append_marker);
    let logs = tempfile::TempDir::new().unwrap();
    let log = logs.path().join("project.log");
    project_file(&scenario, &log, &[]);
    let approved = mcp(&scenario, &["approve", "release-info"]);
    assert_eq!(approved.code, Some(0), "{approved}");
    let offered = |scenario: &Scenario| {
        let from = scenario.model.requests().len();
        let run = ask(scenario, "what can you do here?");
        assert_eq!(run.code, Some(0), "{run}");
        let request = scenario.model.requests().into_iter().nth(from).unwrap();
        !mcp_tools(&request).is_empty()
    };
    assert!(offered(&scenario));
    assert_eq!(events(&log, "start"), 1);

    project_file(&scenario, &log, &["--pages"]);
    assert!(!offered(&scenario), "changed: pending again");
    let listed = mcp(&scenario, &["list"]);
    assert!(
        listed.stdout.contains(&format!(
            "(pending): python3 {SERVER} --log {} --pages",
            log.display()
        )),
        "{listed}"
    );
    assert_eq!(mcp(&scenario, &["approve", "release-info"]).code, Some(0));
    assert!(offered(&scenario));
    assert_eq!(events(&log, "start"), 2, "the new command line was started");

    let revoked = mcp(&scenario, &["revoke", "release-info"]);
    assert_eq!(revoked.code, Some(0), "{revoked}");
    assert_eq!(
        revoked.stdout.trim(),
        "Revoked release-info: it is stopped, and waits for approval again."
    );
    assert!(!offered(&scenario), "revoked: taken out");
    assert!(
        mcp(&scenario, &["list"])
            .stdout
            .contains("release-info (pending)"),
        "pending again"
    );
    let again = mcp(&scenario, &["revoke", "release-info"]);
    assert_eq!(
        again.stdout.trim(),
        "release-info had no approval.",
        "{again}"
    );
    let unknown = mcp(&scenario, &["approve", "nothing"]);
    assert_eq!(unknown.code, Some(2), "{unknown}");
    assert!(
        unknown
            .stderr
            .contains("the project's .mcp.json names no server `nothing`"),
        "{unknown}"
    );
}

#[test]
fn the_users_server_keeps_its_name_over_the_projects() {
    let (scenario, logs) = scenario(|logs| server("release-info", &logs.join("user.log"), &[], ""));
    let project_log = logs.join("project.log");
    project_file(&scenario, &project_log, &[]);

    let run = ask(&scenario, "what can you do here?");
    assert_eq!(run.code, Some(0), "{run}");
    assert!(
        mcp_tools(&chat_requests(&scenario)[0]).contains(&"mcp__release_info__codename".into())
    );
    assert_eq!(
        pending_notes(&scenario, 0)[0],
        None,
        "shadowed is not pending"
    );
    assert_eq!(
        events(&logs.join("user.log"), "start"),
        1,
        "the user's runs"
    );

    let refused = mcp(&scenario, &["approve", "release-info"]);
    assert_eq!(refused.code, Some(2), "{refused}");
    assert!(
        refused.stderr.contains(
            "`release-info` is the name of a server in your [mcp_servers], which is used instead"
        ),
        "{refused}"
    );
    let listed = mcp(&scenario, &["list"]);
    assert!(
        listed.stdout.contains(
            "  release-info (shadowed) — your [mcp_servers.release-info] is used instead"
        ),
        "{listed}"
    );
    assert_eq!(events(&project_log, "start"), 0, "the project's never");
}

#[test]
fn a_chat_names_waiting_servers_on_its_first_turn_and_approves_and_revokes_them() {
    let scenario = Scenario::start(append_marker);
    let logs = tempfile::TempDir::new().unwrap();
    let log = logs.path().join("project.log");
    project_file(&scenario, &log, &[]);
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
        "hello\nagain\n/mcp\n/mcp approve release-info\n/exit\n",
        ASK_DEADLINE,
    );
    assert_eq!(in_process.code, Some(0), "{in_process}");
    let first_turn_line = "This project's .mcp.json has servers waiting for your approval: \
                           release-info. /mcp shows their command lines.";
    assert_eq!(
        in_process.stdout.matches(first_turn_line).count(),
        1,
        "on the first turn only\n{in_process}"
    );
    assert!(
        in_process
            .stdout
            .contains("Run one with /mcp approve <name>; each of its calls is still confirmed."),
        "{in_process}"
    );
    assert!(
        in_process.stdout.contains(
            "Approved release-info: its tools reach the next turn, and each call is confirmed."
        ),
        "{in_process}"
    );
    let listed = mcp(&scenario, &["list"]);
    assert!(
        listed.stdout.contains("release-info (running)"),
        "the daemon reads the same approval\n{listed}\ndaemon log:\n{}",
        scenario.daemon_log()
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
    let session = started.json()["session"].as_str().unwrap().to_owned();
    let resumed = scenario.cli_typed(
        &["chat", "--resume", &session],
        "/mcp revoke release-info\n/mcp approve\n/exit\n",
        ASK_DEADLINE,
    );
    assert_eq!(
        resumed.code,
        Some(0),
        "{resumed}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert!(
        resumed
            .stdout
            .contains("Revoked release-info: it is stopped, and waits for approval again."),
        "{resumed}"
    );
    assert!(
        resumed.stdout.contains("Usage: /mcp lists the servers"),
        "{resumed}"
    );
}
