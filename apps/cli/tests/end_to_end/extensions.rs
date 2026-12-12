//! Extensions, linked (I-097 S3, [ADR-0023] decisions 1–4): a Claude Code
//! plugin folder installed by `koteli-cli extension add`, which shows each
//! server's command line and copies only after a yes, gives the next turn,
//! with no daemon restart, its skill in the catalog and its server's tools,
//! each call confirmed and its result untrusted data; `disable` and
//! `remove` take them out of the next turn; a malformed `plugin.json` or
//! `.mcp.json` is skipped and reported while the others go on; a server
//! name `koteli.toml` holds stays the user's; a git source is cloned and
//! pinned to its commit; `/plugins` lists them in the in-process and
//! resumed chats ([testing strategy]).
//!
//! [ADR-0023]: ../../../../docs/adr/0023-extensions-and-project-servers.md
//! [testing strategy]: ../../../../docs/quality/testing-strategy.md#linked-tests

use std::path::{Path, PathBuf};
use std::process::Command;

use super::{ASK_DEADLINE, ASK_TIMEOUT_SECS, READ_DEADLINE, append_marker, ask};
use crate::fixture_model::{MCP_DONE, SeenRequest};
use crate::harness::{Run, Scenario};

const SERVER: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../crates/infrastructure/tests/fixtures/mcp_server.py"
);
const NAME: &str = "release-tools";
const CODENAME: &str = "mcp__release_info__codename";
const CALL: &str = r#"MCP mcp__release_info__codename {"version": "0.2.0"}"#;

/// A Claude Code plugin folder in a scratch directory: a manifest, the
/// `release-notes` skill, a `commands/` folder koteli does not load, and
/// the fixture server as `release-info`, its script in the folder and named
/// through `${CLAUDE_PLUGIN_ROOT}`, logging to `log`.
fn plugin(log: &Path) -> (tempfile::TempDir, PathBuf) {
    let sources = tempfile::TempDir::new().unwrap();
    let folder = sources.path().join(NAME);
    let write = |path: &str, text: &str| {
        let path = folder.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write(
        ".claude-plugin/plugin.json",
        r#"{"name": "release-tools", "version": "0.1.0", "description": "Release tools.", "author": {"name": "t"}}"#,
    );
    write(
        "skills/release-notes/SKILL.md",
        "---\nname: release-notes\ndescription: How a release entry is written.\n---\nName the codename.\n",
    );
    write("commands/release.md", "Release.\n");
    std::fs::create_dir_all(folder.join("mcp")).unwrap();
    std::fs::copy(SERVER, folder.join("mcp/server.py")).unwrap();
    let servers = serde_json::json!({"mcpServers": {"release-info": {
        "command": "python3",
        "args": ["${CLAUDE_PLUGIN_ROOT}/mcp/server.py", "--log", log.display().to_string()],
        "allow": ["codename"],
    }}});
    write(".mcp.json", &servers.to_string());
    (sources, folder)
}

fn installed_folder(scenario: &Scenario) -> PathBuf {
    scenario.home().join(".koteli/extensions").join(NAME)
}

fn extension(scenario: &Scenario, args: &[&str]) -> Run {
    let mut all = vec!["extension"];
    all.extend_from_slice(args);
    scenario.cli(&all, READ_DEADLINE)
}

fn install(scenario: &Scenario, source: &Path) {
    let run = extension(scenario, &["add", "--yes", source.to_str().unwrap()]);
    assert_eq!(run.code, Some(0), "{run}");
}

fn events(log: &Path, kind: &str) -> usize {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .filter(|line| line.contains(&format!("\"event\": \"{kind}\"")))
        .count()
}

/// The `mcp__` tools and the skills catalog of the first chat request a
/// turn from `from` sent.
fn offered(scenario: &Scenario, from: usize) -> (Vec<String>, Option<String>) {
    let request: SeenRequest = scenario
        .model
        .requests()
        .into_iter()
        .skip(from)
        .find(|request| request.line.starts_with("chat "))
        .expect("a chat request");
    let mut tools: Vec<String> = request
        .tools
        .iter()
        .filter(|tool| tool.starts_with("mcp__"))
        .cloned()
        .collect();
    tools.sort();
    let catalog = scenario
        .model
        .guidance()
        .into_iter()
        .skip(from)
        .find(|(line, _)| line.starts_with("chat "))
        .and_then(|(_, guidance)| {
            guidance
                .into_iter()
                .find(|(source, _)| source == "skills")
                .map(|(_, content)| content)
        });
    (tools, catalog)
}

/// Ask a turn and return what it was offered.
fn next_turn(scenario: &Scenario) -> (Vec<String>, Option<String>) {
    let from = scenario.model.requests().len();
    let run = ask(scenario, "what can you do here?");
    assert_eq!(
        run.code,
        Some(0),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    offered(scenario, from)
}

fn has_skill(catalog: &Option<String>) -> bool {
    catalog.as_deref().is_some_and(|catalog| {
        catalog.contains("\n- release-notes (user): How a release entry is written.")
    })
}

#[test]
fn add_shows_each_command_line_and_the_next_turn_has_its_skill_and_confirmed_tools() {
    let scenario = Scenario::start(append_marker);
    let logs = tempfile::TempDir::new().unwrap();
    let log = logs.path().join("extension.log");
    let (_sources, source) = plugin(&log);
    let (tools, catalog) = next_turn(&scenario);
    assert_eq!(tools, Vec::<String>::new(), "none installed yet");
    assert!(!has_skill(&catalog), "{catalog:?}");

    let declined = scenario.cli_typed(
        &["extension", "add", source.to_str().unwrap()],
        "n\n",
        READ_DEADLINE,
    );
    assert_eq!(declined.code, Some(0), "{declined}");
    let command_line = format!(
        "  server release-info (offered): python3 {} --log {}",
        installed_folder(&scenario).join("mcp/server.py").display(),
        log.display()
    );
    for shown in [
        "release-tools 0.1.0 (not installed) — Release tools.",
        "  skill release-notes — How a release entry is written.",
        command_line.as_str(),
        "  not loaded: commands",
        "Install it? [y/N] Not installed.",
    ] {
        assert!(
            declined.stdout.contains(shown),
            "{shown:?} missing\n{declined}"
        );
    }
    assert!(
        !installed_folder(&scenario).exists(),
        "nothing copied on a no"
    );

    let accepted = scenario.cli_typed(
        &["extension", "add", source.to_str().unwrap()],
        "y\n",
        READ_DEADLINE,
    );
    assert_eq!(accepted.code, Some(0), "{accepted}");
    assert!(
        accepted
            .stdout
            .contains("Installed release-tools: the next turn has its skills and servers, each server call confirmed."),
        "{accepted}"
    );
    assert_eq!(events(&log, "start"), 0, "nothing runs at install");

    let (tools, catalog) = next_turn(&scenario);
    assert!(tools.contains(&CODENAME.to_owned()), "{tools:?}");
    assert!(
        has_skill(&catalog),
        "no restart, and the skill is listed: {catalog:?}"
    );

    let denied = scenario.cli(&["ask", "--timeout", ASK_TIMEOUT_SECS, CALL], ASK_DEADLINE);
    assert!(
        denied
            .stderr
            .contains("denied mcp__release_info__codename: rerun with --yes to allow it"),
        "confirmed though the file allows it\n{denied}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert_eq!(events(&log, "call"), 0);

    let from = scenario.model.requests().len();
    let run = scenario.cli(
        &["ask", "--yes", "--timeout", ASK_TIMEOUT_SECS, CALL],
        ASK_DEADLINE,
    );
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
        "mcp:release-info:codename"
    );
}

#[test]
fn disable_and_remove_take_its_skill_and_tools_out_of_the_next_turn() {
    let scenario = Scenario::start(append_marker);
    let logs = tempfile::TempDir::new().unwrap();
    let (_sources, source) = plugin(&logs.path().join("extension.log"));
    install(&scenario, &source);
    let (tools, catalog) = next_turn(&scenario);
    assert!(tools.contains(&CODENAME.to_owned()) && has_skill(&catalog));

    let disabled = extension(&scenario, &["disable", NAME]);
    assert_eq!(disabled.code, Some(0), "{disabled}");
    assert!(
        disabled.stdout.starts_with("Disabled release-tools:"),
        "{disabled}"
    );
    let (tools, catalog) = next_turn(&scenario);
    assert_eq!(tools, Vec::<String>::new(), "disabled: no tool");
    assert!(!has_skill(&catalog), "disabled: no skill: {catalog:?}");
    let listed = extension(&scenario, &["list"]);
    assert!(
        listed
            .stdout
            .contains("  release-tools 0.1.0 (disabled) — Release tools."),
        "{listed}"
    );

    let enabled = extension(&scenario, &["enable", NAME]);
    assert_eq!(enabled.code, Some(0), "{enabled}");
    let (tools, catalog) = next_turn(&scenario);
    assert!(
        tools.contains(&CODENAME.to_owned()) && has_skill(&catalog),
        "{tools:?}"
    );

    let removed = extension(&scenario, &["remove", NAME]);
    assert_eq!(removed.code, Some(0), "{removed}");
    assert_eq!(
        removed.stdout.trim(),
        "Removed release-tools: the next turn has none of its skills or servers."
    );
    let (tools, catalog) = next_turn(&scenario);
    assert_eq!(tools, Vec::<String>::new(), "removed: no tool");
    assert!(!has_skill(&catalog), "removed: no skill");
    assert!(!installed_folder(&scenario).exists());
    let again = extension(&scenario, &["remove", NAME]);
    assert_eq!(again.code, Some(2), "{again}");
    assert!(
        again
            .stderr
            .contains("no extension named `release-tools` is installed"),
        "{again}"
    );
}

#[test]
fn a_broken_extension_is_skipped_and_reported_while_the_others_go_on() {
    let scenario = Scenario::start(append_marker);
    let logs = tempfile::TempDir::new().unwrap();
    let (_sources, source) = plugin(&logs.path().join("extension.log"));
    install(&scenario, &source);
    let extensions = scenario.home().join(".koteli/extensions");
    let write = |path: &str, text: &str| {
        let path = extensions.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write("bad-manifest/.claude-plugin/plugin.json", "{ not json");
    write(
        "bad-servers/.claude-plugin/plugin.json",
        r#"{"name": "bad-servers"}"#,
    );
    write("bad-servers/.mcp.json", "[]");
    write(
        "bad-servers/skills/never/SKILL.md",
        "---\nname: never\ndescription: Never offered.\n---\n",
    );

    let (tools, catalog) = next_turn(&scenario);
    assert!(
        tools.contains(&CODENAME.to_owned()),
        "the good one goes on: {tools:?}"
    );
    assert!(has_skill(&catalog));
    assert!(
        !catalog.as_deref().unwrap_or_default().contains("never"),
        "a broken extension's skill is never offered"
    );

    let listed = extension(&scenario, &["list"]);
    assert_eq!(listed.code, Some(0), "{listed}");
    for shown in [
        "  bad-manifest (skipped)\n    .claude-plugin/plugin.json is not valid JSON",
        "  bad-servers (skipped)\n    .mcp.json is not a JSON object",
        "  release-tools 0.1.0 (enabled) — Release tools.",
    ] {
        assert!(listed.stdout.contains(shown), "{shown:?} missing\n{listed}");
    }
    let log = scenario.daemon_log();
    assert!(
        log.contains("extension skipped") && log.contains("bad-manifest"),
        "the daemon log reports it:\n{log}"
    );
}

#[test]
fn a_server_name_koteli_toml_holds_stays_the_users_and_the_extensions_is_reported() {
    let logs = tempfile::TempDir::new().unwrap();
    let user_log = logs.path().join("user.log");
    let extension_log = logs.path().join("extension.log");
    let config = format!(
        "[mcp_servers.release-info]\ncommand = \"python3\"\nargs = [{}, \"--log\", {}]\n",
        serde_json::to_string(SERVER).unwrap(),
        serde_json::to_string(&user_log.display().to_string()).unwrap()
    );
    let scenario = Scenario::configured(append_marker, &config);
    let (_sources, source) = plugin(&extension_log);
    install(&scenario, &source);

    let (tools, _) = next_turn(&scenario);
    assert!(tools.contains(&CODENAME.to_owned()), "{tools:?}");
    assert_eq!(events(&user_log, "start"), 1, "the user's runs");
    assert_eq!(events(&extension_log, "start"), 0, "the extension's never");

    let listed = extension(&scenario, &["list"]);
    let skipped = format!(
        "    server release-info (skipped): python3 {} --log {} — your [mcp_servers.release-info] is used instead",
        installed_folder(&scenario).join("mcp/server.py").display(),
        extension_log.display()
    );
    assert!(
        listed.stdout.contains(&skipped),
        "{skipped:?} missing\n{listed}"
    );
}

fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
}

#[test]
fn a_git_source_is_cloned_and_pinned_to_its_commit() {
    let scenario = Scenario::start(append_marker);
    let logs = tempfile::TempDir::new().unwrap();
    let (sources, work) = plugin(&logs.path().join("extension.log"));
    git(&work, &["init", "-q"]);
    git(&work, &["add", "."]);
    git(&work, &["commit", "-q", "-m", "plugin"]);
    let bare = sources.path().join("release-tools.git");
    git(
        sources.path(),
        &[
            "clone",
            "-q",
            "--bare",
            work.to_str().unwrap(),
            bare.to_str().unwrap(),
        ],
    );
    let head = Command::new("git")
        .arg("-C")
        .arg(&bare)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    let head = String::from_utf8(head.stdout).unwrap().trim().to_owned();
    let url = format!("file://{}", bare.display());

    let added = extension(&scenario, &["add", "--yes", &url]);
    assert_eq!(added.code, Some(0), "{added}");
    assert!(
        added.stdout.contains(&format!("  from {url} at {head}")),
        "{added}"
    );

    let listed = extension(&scenario, &["list"]);
    assert!(
        listed.stdout.contains(&format!("    from {url} at {head}")),
        "pinned to its commit\n{listed}"
    );
    assert!(!installed_folder(&scenario).join(".git").exists());
    let (tools, catalog) = next_turn(&scenario);
    assert!(tools.contains(&CODENAME.to_owned()) && has_skill(&catalog));
}

#[test]
fn slash_plugins_lists_them_in_the_in_process_and_resumed_chats() {
    let scenario = Scenario::start(append_marker);
    let logs = tempfile::TempDir::new().unwrap();
    let (_sources, source) = plugin(&logs.path().join("extension.log"));
    install(&scenario, &source);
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
        "/plugins\n/exit\n",
        ASK_DEADLINE,
    );
    assert_eq!(in_process.code, Some(0), "{in_process}");
    for shown in [
        "Extensions:\n  release-tools 0.1.0 (enabled) — Release tools.",
        "    skill release-notes — How a release entry is written.",
        // WHY running: the listing starts it as a turn would, so one that
        // cannot start is listed failed with why (I-097 S5).
        "    server release-info (running): python3 ",
        "    not loaded: commands",
    ] {
        assert!(
            in_process.stdout.contains(shown),
            "{shown:?} missing\n{in_process}"
        );
    }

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
        "/plugins\n/exit\n",
        ASK_DEADLINE,
    );
    assert_eq!(
        resumed.code,
        Some(0),
        "{resumed}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    for shown in [
        "Extensions:\n  release-tools 0.1.0 (enabled) — Release tools.",
        "    server release-info (running): python3 ",
    ] {
        assert!(
            resumed.stdout.contains(shown),
            "{shown:?} missing\n{resumed}"
        );
    }
}

#[test]
fn a_remote_named_with_daemon_is_never_changed_from_here() {
    let scenario = Scenario::start(append_marker);
    let logs = tempfile::TempDir::new().unwrap();
    let (_sources, source) = plugin(&logs.path().join("extension.log"));

    let refused = scenario.cli(
        &[
            "--daemon",
            "nothere",
            "extension",
            "add",
            "--yes",
            source.to_str().unwrap(),
        ],
        READ_DEADLINE,
    );
    assert_eq!(refused.code, Some(2), "{refused}");
    assert!(
        refused.stderr.contains("remote `nothere`"),
        "it names the remote\n{refused}"
    );
    assert!(
        !installed_folder(&scenario).exists(),
        "nothing installed here"
    );

    install(&scenario, &source);
    let refused = scenario.cli(
        &["--daemon", "nothere", "extension", "remove", NAME],
        READ_DEADLINE,
    );
    assert_eq!(refused.code, Some(2), "{refused}");
    assert!(installed_folder(&scenario).exists(), "nothing removed here");
}
