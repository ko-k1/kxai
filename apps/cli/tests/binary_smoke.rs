use std::process::Command;

fn binary() -> Command {
    Command::new(env!("CARGO_BIN_EXE_koteli-cli"))
}

/// Point the child at an empty home so the developer's own `~/.koteli`
/// cannot decide whether these assertions pass.
///
/// The working directory sits inside this home, so project-root discovery
/// stops there instead of walking out into the developer's own directories.
/// The project directory the child runs in, placed inside its isolated home
/// so the upward search for a project root cannot reach the real one.
fn workspace_dir(directory: &std::path::Path) -> std::path::PathBuf {
    let workspace = directory.join("home").join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    workspace
}

fn isolated_home(directory: &std::path::Path) -> [(&'static str, String); 2] {
    let home = directory.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let home = home.to_string_lossy().into_owned();
    [("HOME", home.clone()), ("USERPROFILE", home)]
}

fn normalized(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).replace("\r\n", "\n")
}

#[test]
fn help_output_matches_the_parser_snapshot() {
    let output = binary().arg("--help").output().unwrap();

    assert!(output.status.success());
    assert_eq!(
        normalized(&output.stdout),
        normalized(include_str!("../src/help_snapshot.txt").as_bytes())
    );
    assert!(output.stderr.is_empty());
}

#[test]
fn missing_required_argument_uses_clap_invalid_input_exit() {
    let output = binary().arg("trace").output().unwrap();

    assert_eq!(output.status.code(), Some(2));
    assert!(normalized(&output.stderr).contains("required arguments"));
}

#[test]
fn unsupported_command_is_not_reported_as_success() {
    let output = binary()
        .args(["--output", "json", "chat"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(4));
    assert!(normalized(&output.stderr).contains("does not support JSON output"));
}

#[test]
fn agent_inspect_refuses_an_invalid_id_before_connecting() {
    let directory = tempfile::tempdir().unwrap();
    let workspace = workspace_dir(directory.path());
    let output = binary()
        .current_dir(&workspace)
        .envs(isolated_home(directory.path()))
        .args(["agent", "inspect", "agent-placeholder"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2));
    assert!(normalized(&output.stderr).contains("invalid agent id"));
}

#[test]
fn config_validate_without_a_file_is_a_successful_noop() {
    let directory = tempfile::tempdir().unwrap();
    let workspace = workspace_dir(directory.path());
    let output = binary()
        .current_dir(&workspace)
        .envs(isolated_home(directory.path()))
        .args(["config", "validate"])
        .output()
        .unwrap();

    assert!(output.status.success());
    assert!(normalized(&output.stdout).contains("nothing to validate"));
}

#[test]
fn invalid_config_uses_the_invalid_input_exit_category() {
    let directory = tempfile::tempdir().unwrap();
    let workspace = workspace_dir(directory.path());
    let config_directory = workspace.join(".koteli");
    std::fs::create_dir(&config_directory).unwrap();
    std::fs::write(config_directory.join("koteli.toml"), "workers = \"many\"\n").unwrap();

    let output = binary()
        .current_dir(&workspace)
        .envs(isolated_home(directory.path()))
        .args(["config", "validate"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2));
    assert!(normalized(&output.stderr).contains("invalid"));
}

#[test]
fn json_config_output_is_one_parseable_document() {
    let directory = tempfile::tempdir().unwrap();
    let workspace = workspace_dir(directory.path());
    let output = binary()
        .current_dir(&workspace)
        .envs(isolated_home(directory.path()))
        .args(["--output", "json", "config", "validate"])
        .output()
        .unwrap();

    assert!(output.status.success());
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["valid"], true);
    assert_eq!(value["found"], false);
    assert!(output.stderr.is_empty());
}

#[test]
fn interactive_commands_reject_json_explicitly() {
    let output = binary()
        .args(["--output", "json", "chat"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(4));
    assert!(normalized(&output.stderr).contains("does not support JSON output"));
}

#[test]
fn self_contained_chat_bootstraps_and_exits_cleanly_on_eof() {
    let directory = tempfile::tempdir().unwrap();
    // WHY an isolated home: the developer's own `~/.koteli` must not decide
    // the outcome, nor be seeded by the run.
    let output = binary()
        .envs(isolated_home(directory.path()))
        .current_dir(workspace_dir(directory.path()))
        .args(["chat", "--provider", "mock", "--root", "."])
        .output()
        .unwrap();

    assert!(output.status.success());
    // Piped, the banner is its status rows alone, without styling, and
    // input is read as `> ` lines.
    let stdout = normalized(&output.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    let banner = lines
        .iter()
        .position(|line| line.starts_with("koteli cli v"))
        .unwrap_or_else(|| panic!("no banner row in {stdout:?}"));
    assert_eq!(
        lines[banner],
        format!("koteli cli v{}", env!("CARGO_PKG_VERSION"))
    );
    assert!(
        lines[banner + 1].starts_with("provider mock · model "),
        "{stdout:?}"
    );
    assert!(lines[banner + 2].starts_with("agent "), "{stdout:?}");
    assert!(lines[banner + 2].ends_with("workspace"), "{stdout:?}");
    assert!(
        lines[banner..=banner + 2]
            .iter()
            .all(|line| !line.contains('\x1b')),
        "{stdout:?}"
    );
    assert!(
        lines[banner + 3..]
            .iter()
            .any(|line| line.starts_with("> ")),
        "{stdout:?}"
    );
}

/// I-088 S2: with no model set up, `chat` shows its banner saying so, then
/// exits 3 (unavailable) with the setup line before the first prompt, where
/// it ran on `mock`; the provider error's raw form never reaches the user.
#[test]
fn chat_with_no_model_says_so_and_how_to_set_one_up() {
    let directory = tempfile::tempdir().unwrap();
    let output = binary()
        .envs(isolated_home(directory.path()))
        .current_dir(workspace_dir(directory.path()))
        .args(["chat", "--root", "."])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();

    let (stdout, stderr) = (normalized(&output.stdout), normalized(&output.stderr));
    assert_eq!(output.status.code(), Some(3), "{stdout:?} {stderr:?}");
    let lines: Vec<&str> = stdout.lines().collect();
    let banner = lines
        .iter()
        .position(|line| line.starts_with("koteli cli v"))
        .unwrap_or_else(|| panic!("no banner row in {stdout:?}"));
    assert_eq!(
        lines.get(banner + 1),
        Some(&"no model set up"),
        "{stdout:?}"
    );
    assert!(!stdout.contains("> "), "a prompt opened: {stdout:?}");
    // WHY "No model is": a provider key in the environment makes it "picked".
    let line = stderr
        .lines()
        .find(|line| line.contains("No model is"))
        .unwrap_or_else(|| panic!("no setup line in {stderr:?}"));
    assert!(line.starts_with("error: No model is"), "{line:?}");
    for part in ["/models", "--model <provider>/<model>"] {
        assert!(line.contains(part), "{line:?} lacks {part}");
    }
    assert!(!stderr.contains("Provider error"), "{stderr:?}");
}

#[test]
fn self_contained_config_validation_uses_invalid_input_exit() {
    let directory = tempfile::tempdir().unwrap();
    // WHY an isolated home: the developer's own `~/.koteli` must not decide
    // the outcome, nor be seeded by the run.
    let output = binary()
        .envs(isolated_home(directory.path()))
        .current_dir(workspace_dir(directory.path()))
        .args(["chat", "--provider", "mock", "--workers", "0"])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2));
    assert!(normalized(&output.stderr).contains("workers"));
}

#[test]
fn task_create_is_removed_with_guidance_and_invalid_input_exit() {
    // Old scripts keep their flags; every invocation learns what to do
    // instead (ADR-0012), for one migration release.
    let directory = tempfile::tempdir().unwrap();
    let output = binary()
        .current_dir(directory.path())
        .args([
            "task",
            "create",
            "test",
            "--targets",
            "src/lib.rs",
            "--connect",
        ])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2));
    let stderr = normalized(&output.stderr);
    assert!(stderr.contains("was removed"), "{stderr}");
    assert!(stderr.contains("tasks are created by agents"), "{stderr}");
}

#[test]
fn start_is_removed_with_guidance_and_invalid_input_exit() {
    // `start` ran a runtime no client could reach; old invocations, with
    // their flags, are told to run `kotelid` for one migration release.
    let directory = tempfile::tempdir().unwrap();
    let mut child = binary()
        .current_dir(workspace_dir(directory.path()))
        .envs(isolated_home(directory.path()))
        .args(["start", "--workers", "2", "--llm-provider", "mock"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    // WHY a deadline: the removed command ran until Ctrl+C.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while child.try_wait().unwrap().is_none() {
        if std::time::Instant::now() > deadline {
            child.kill().unwrap();
            panic!("`koteli-cli start` still runs instead of refusing");
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let output = child.wait_with_output().unwrap();

    assert_eq!(output.status.code(), Some(2));
    let stderr = normalized(&output.stderr);
    assert!(stderr.contains("was removed"), "{stderr}");
    assert!(stderr.contains("kotelid"), "{stderr}");
}

#[test]
fn metrics_runs_status_and_says_it_is_now_status() {
    // WHY an unknown remote: both fail looking it up in the isolated home,
    // before any connection, so the test never reaches a real daemon; the
    // old name adds only its notice.
    let directory = tempfile::tempdir().unwrap();
    let run = |command: &str| {
        binary()
            .current_dir(workspace_dir(directory.path()))
            .envs(isolated_home(directory.path()))
            .env_remove("KOTELI_DAEMON")
            .args(["--daemon", "nowhere", command])
            .output()
            .unwrap()
    };
    let (metrics, status) = (run("metrics"), run("status"));

    assert_eq!(metrics.status.code(), status.status.code());
    assert_eq!(metrics.status.code(), Some(2));
    assert_eq!(
        normalized(&metrics.stderr),
        format!(
            "koteli-cli metrics is now koteli-cli status; the old name works until the next \
             release\n{}",
            normalized(&status.stderr)
        )
    );
}

#[test]
fn log_runs_trace_and_says_it_is_now_trace() {
    // WHY a malformed id: both refuse it before connecting to any daemon;
    // the old name adds only its notice.
    let directory = tempfile::tempdir().unwrap();
    let run = |command: &str| {
        binary()
            .current_dir(workspace_dir(directory.path()))
            .envs(isolated_home(directory.path()))
            .env_remove("KOTELI_DAEMON")
            .args([command, "not-a-task-id"])
            .output()
            .unwrap()
    };
    let (log, trace) = (run("log"), run("trace"));

    assert_eq!(log.status.code(), trace.status.code());
    assert_eq!(log.status.code(), Some(2));
    assert_eq!(
        normalized(&log.stderr),
        format!(
            "koteli-cli log is now koteli-cli trace; the old name works until the next \
             release\n{}",
            normalized(&trace.stderr)
        )
    );
}

#[test]
fn ask_refuses_an_empty_prompt_before_reaching_a_daemon() {
    let directory = tempfile::tempdir().unwrap();
    let output = binary()
        .current_dir(workspace_dir(directory.path()))
        .envs(isolated_home(directory.path()))
        .args(["ask", "   "])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2));
    assert!(normalized(&output.stderr).contains("the prompt is empty"));
}

#[test]
fn ask_refuses_a_missing_root_before_reaching_a_daemon() {
    let directory = tempfile::tempdir().unwrap();
    let output = binary()
        .current_dir(workspace_dir(directory.path()))
        .envs(isolated_home(directory.path()))
        .args(["ask", "tidy", "--root", "no-such-directory"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2));
    assert!(normalized(&output.stderr).contains("invalid root"));
}
