use std::process::Command;

fn binary() -> Command {
    Command::new(env!("CARGO_BIN_EXE_kxai-cli"))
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
        .args(["agent", "inspect", "agent-placeholder"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(4));
    assert!(normalized(&output.stderr).contains("agent inspect is unsupported"));
}

#[test]
fn config_validate_without_a_file_is_a_successful_noop() {
    let directory = tempfile::tempdir().unwrap();
    let output = binary()
        .current_dir(directory.path())
        .args(["config", "validate"])
        .output()
        .unwrap();

    assert!(output.status.success());
    assert!(normalized(&output.stdout).contains("nothing to validate"));
}

#[test]
fn invalid_config_uses_the_invalid_input_exit_category() {
    let directory = tempfile::tempdir().unwrap();
    let config_directory = directory.path().join(".kxai");
    std::fs::create_dir(&config_directory).unwrap();
    std::fs::write(config_directory.join("kxai.toml"), "workers = \"many\"\n").unwrap();

    let output = binary()
        .current_dir(directory.path())
        .args(["config", "validate"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2));
    assert!(normalized(&output.stderr).contains("invalid"));
}

#[test]
fn json_config_output_is_one_parseable_document() {
    let directory = tempfile::tempdir().unwrap();
    let output = binary()
        .current_dir(directory.path())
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
    let output = binary()
        .current_dir(directory.path())
        .args(["chat", "--provider", "mock", "--root", "."])
        .output()
        .unwrap();

    assert!(output.status.success());
    assert!(normalized(&output.stdout).contains("kxai chat"));
}

#[test]
fn self_contained_config_validation_uses_invalid_input_exit() {
    let directory = tempfile::tempdir().unwrap();
    let output = binary()
        .current_dir(directory.path())
        .args([
            "task",
            "create",
            "test",
            "--targets",
            "src/lib.rs",
            "--workers",
            "0",
        ])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2));
    assert!(normalized(&output.stderr).contains("workers"));
}
