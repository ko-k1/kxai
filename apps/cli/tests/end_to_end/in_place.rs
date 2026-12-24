//! A default chat turn's commands and writes in the project, linked (I-098
//! S4, ADR-0025 Decisions 1–4): `bash` runs in the project, so its git
//! repository and build output are there and a second build is warm; writes
//! land as they are made, and `/undo` takes back what a turn's command
//! wrote, refused after a later edit; an agent's command is held to its
//! part's files; with `run_coding_task` on, turns stage as before
//! ([testing strategy]).
//!
//! [testing strategy]: ../../../../docs/quality/testing-strategy.md#linked-tests

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime};

use super::fixture_model::{CHECKED_PREFIX, COMMAND_PREFIX, EDIT_PROMPT, PARTS_PROMPT, RUN_PROMPT};
use super::{MARKER, append_marker, ask, settled_session, turn};
use crate::harness::{Scenario, UTIL_RS};

/// Make the scenario's project a git repository whose one commit holds its
/// files, as a user's project is.
fn commit_all(scenario: &Scenario) {
    let commit: [&[&str]; 3] = [
        &["init", "--quiet"],
        &["add", "--all"],
        &[
            "-c",
            "user.name=fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "--quiet",
            "-m",
            "fixture",
        ],
    ];
    for args in commit {
        let status = Command::new("git")
            .args(args)
            .current_dir(scenario.project())
            .env("HOME", scenario.home())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .status()
            .expect("run git");
        assert!(status.success(), "git {args:?} failed");
    }
}

fn read(scenario: &Scenario, path: &str) -> Option<String> {
    std::fs::read_to_string(scenario.project().join(path)).ok()
}

/// I-103 S19: one `edit_file` call replaces text in several places of a
/// file. When one of its edits does not fit, the model is told which, and the
/// file is left as it was.
#[test]
fn an_edit_changes_a_file_in_all_its_places_or_in_none() {
    let scenario = Scenario::start(append_marker);
    let edit = |edits: serde_json::Value, says: &str| {
        let turn = ask(&scenario, &format!("{EDIT_PROMPT} src/util.rs {edits}"));
        assert!(
            turn.stdout.contains(says),
            "{turn}\ndaemon log:\n{}",
            scenario.daemon_log()
        );
        read(&scenario, "src/util.rs").expect("the file")
    };

    let made = edit(
        serde_json::json!([
            {"old_text": "x + 1", "new_text": "x + 2"},
            {"old_text": "helper", "new_text": "aid"},
        ]),
        "edited src/util.rs (2 replacements at lines 1, 1)",
    );
    assert_eq!(made, "pub fn aid(x: u32) -> u32 { x + 2 }\n");

    let refused = edit(
        serde_json::json!([
            {"old_text": "aid", "new_text": "helper"},
            {"old_text": "x + 1", "new_text": "x + 3"},
        ]),
        "old_text of edit 2 of 2 was not found in src/util.rs; no edit was made",
    );
    assert_eq!(refused, made);
}

/// ADR-0025 Decision 1: a command sees the project as it is, the turn's
/// earlier write and the project's git included, and what it builds stays
/// for the next command.
#[test]
fn a_command_runs_in_the_project_with_its_git_and_a_warm_build() {
    let scenario = Scenario::start(append_marker);
    commit_all(&scenario);
    let wrote = ask(&scenario, "WRITE: src/util.rs");
    assert_eq!(wrote.code, Some(0), "{wrote}");

    let status = ask(
        &scenario,
        &format!(
            "{RUN_PROMPT} git status --porcelain && CARGO_TARGET_DIR=target cargo build --offline --quiet && echo built"
        ),
    );
    assert!(
        status.stdout.contains(COMMAND_PREFIX)
            && status.stdout.contains("M src/util.rs")
            && status.stdout.contains("built"),
        "git in the project shows the write, and the build ran\n{status}\ndaemon log:\n{}",
        scenario.daemon_log()
    );

    let again = ask(
        &scenario,
        &format!("{RUN_PROMPT} CARGO_TARGET_DIR=target cargo build --offline -v"),
    );
    assert!(
        again.stdout.contains("Fresh fixture"),
        "the second build reuses the first's output\n{again}"
    );
}

/// T-466: a process that a command leaves on its terminal, as a server
/// started in the background is, does not hold the turn, which ends once
/// nothing holds its event channel. With the terminal's echo off, only the
/// process's end let go of it.
#[cfg(unix)]
#[test]
fn a_process_a_command_leaves_running_does_not_hold_the_turn() {
    let scenario = Scenario::start(append_marker);
    let started = Instant::now();
    let asked = ask(
        &scenario,
        &format!("{RUN_PROMPT} stty -echo; trap '' HUP; sleep 20 & echo started"),
    );
    let took = started.elapsed();

    assert_eq!(asked.code, Some(0), "{asked}");
    assert!(asked.stdout.contains("started"), "{asked}");
    assert!(
        took < Duration::from_secs(15),
        "the turn was held for {took:?}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
}

/// ADR-0025 Decision 3: `/undo` takes back what a command wrote, from the
/// snapshots around it; a file edited since the turn makes it refuse before
/// anything is written.
#[test]
fn undo_takes_back_a_commands_writes_and_is_refused_after_a_later_edit() {
    let scenario = Scenario::start(append_marker);
    let conversation = "01a26000-0000-7000-8000-000000000981";
    let session = scenario.start_turn_session(turn(
        conversation,
        Vec::new(),
        &format!(
            "{RUN_PROMPT} mkdir -p notes && echo made > notes/made.txt && echo '// more' >> src/util.rs"
        ),
    ));
    settled_session(&scenario, 0);
    assert_eq!(read(&scenario, "notes/made.txt").as_deref(), Some("made\n"));
    let changed = read(&scenario, "src/util.rs").expect("src/util.rs");
    assert_eq!(changed, format!("{UTIL_RS}// more\n"), "the write landed");

    let util = scenario.project().join("src/util.rs");
    std::fs::write(&util, "// the user's edit\n").unwrap();
    let refused = scenario.undo_turn(conversation, &session);
    assert!(refused.is_err(), "an undo over a later edit is refused");
    assert_eq!(
        read(&scenario, "notes/made.txt").as_deref(),
        Some("made\n"),
        "a refused undo writes nothing"
    );

    std::fs::write(&util, &changed).unwrap();
    let undone = scenario
        .undo_turn(conversation, &session)
        .unwrap_or_else(|error| {
            panic!(
                "undo refused: {error}\ndaemon log:\n{}",
                scenario.daemon_log()
            )
        });
    assert_eq!(
        undone.not_taken_back,
        [
            "what its commands did to files .gitignore or the agent policy hides, such as .env or target/"
        ],
        "the undo names what no snapshot held (I-098 S7)"
    );
    assert_eq!(read(&scenario, "notes/made.txt"), None);
    assert_eq!(read(&scenario, "src/util.rs").as_deref(), Some(UTIL_RS));
    assert_eq!(
        stored_files(&scenario.home()),
        Vec::<PathBuf>::new(),
        "the undo copied the project into a store (I-098 S7)"
    );
}

/// Each file under a `store/` of `home`'s runtime directories: the content
/// store, which a turn in place and its `/undo` never write.
fn stored_files(home: &Path) -> Vec<PathBuf> {
    fn walk(path: &Path, files: &mut Vec<PathBuf>) {
        match std::fs::read_dir(path) {
            Ok(entries) => entries
                .flatten()
                .for_each(|entry| walk(&entry.path(), files)),
            Err(_) if path.is_file() => files.push(path.to_path_buf()),
            Err(_) => {}
        }
    }
    let mut files = Vec::new();
    for project in std::fs::read_dir(home.join(".koteli/runtime"))
        .into_iter()
        .flatten()
        .flatten()
    {
        walk(&project.path().join("store"), &mut files);
    }
    files
}

/// I-098 S7, the user's choice: in place, an agent's command that changed a
/// file outside its part keeps it, as nothing can tell its change from one
/// the user saved meanwhile; the agent is told, and the root's result names
/// the file.
#[test]
fn an_agents_command_outside_its_files_is_kept_and_named() {
    let scenario = Scenario::start(append_marker);

    let run = ask(
        &scenario,
        &format!("{PARTS_PROMPT} notes/a.md !notes/outside.md | notes/b.md"),
    );

    assert_eq!(
        run.code,
        Some(0),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert_eq!(read(&scenario, "notes/a.md").as_deref(), Some(MARKER));
    assert_eq!(read(&scenario, "notes/b.md").as_deref(), Some(MARKER));
    assert_eq!(
        read(&scenario, "notes/outside.md").as_deref(),
        Some("agent\n"),
        "the command's write outside the agent's files was kept"
    );
    let results: Vec<String> = scenario
        .model
        .requests()
        .into_iter()
        .flat_map(|request| request.tool_results)
        .collect();
    assert!(
        results.iter().any(|result| result.contains(
            "notes/outside.md changed while this command ran, outside the files this agent may \
             change (notes/a.md): kept as they are"
        )),
        "the agent was not told: {results:?}"
    );
    assert!(
        results.iter().any(|result| result.contains(
            "its commands also changed notes/outside.md, outside its files: kept as they are, \
             and /undo takes them back"
        )),
        "the root was not told: {results:?}"
    );
}

/// The user's choice for I-098 S4: with `run_coding_task` on, a chat
/// turn's command runs in a copy of the project as before, where the
/// project's git repository is not.
#[test]
fn with_run_coding_task_a_command_runs_in_a_copy_as_before() {
    let scenario = Scenario::delegating(append_marker);
    commit_all(&scenario);

    let status = ask(&scenario, &format!("{RUN_PROMPT} git status --porcelain"));

    assert!(
        status.stdout.contains(COMMAND_PREFIX) && status.stdout.contains("not a git repository"),
        "{status}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
}

/// ADR-0025 Decision 6: on the host, a `build` turn's command that names a
/// path the agent policy hides is asked first, and without `--yes` it is
/// denied and reads nothing; a command naming the project's own files runs
/// unasked.
#[test]
fn a_command_naming_a_hidden_path_is_asked_first() {
    let scenario = Scenario::start(append_marker);
    std::fs::write(
        scenario.project().join(".env"),
        "FIXTURE_ONLY=hidden-value\n",
    )
    .unwrap();
    let unconfirmed = |command: &str| {
        scenario.cli(
            &[
                "ask",
                "--timeout",
                super::ASK_TIMEOUT_SECS,
                "--agent",
                "build",
                &format!("{RUN_PROMPT} {command}"),
            ],
            super::ASK_DEADLINE,
        )
    };

    let own = unconfirmed("cat src/util.rs");
    assert_eq!(own.code, Some(0), "{own}");
    assert!(!own.stderr.contains("denied bash"), "{own}");
    assert!(own.stdout.contains(COMMAND_PREFIX), "{own}");

    let hidden = unconfirmed("cat .env");
    assert_eq!(hidden.code, Some(0), "{hidden}");
    assert!(
        hidden
            .stderr
            .contains("denied bash: rerun with --yes to allow it"),
        "a command naming .env ran unasked\n{hidden}"
    );
    assert!(!hidden.stdout.contains("hidden-value"), "{hidden}");
}

/// ADR-0025 Decision 1: `[agent_shell] mode = "transactional_host"` is
/// read as `host`, so commands still run in the project, and the daemon
/// and `config validate` name the new value.
#[test]
fn the_old_shell_mode_name_runs_in_the_project_with_a_warning() {
    let scenario = Scenario::configured(
        append_marker,
        "[agent_shell]\nmode = \"transactional_host\"\n",
    );
    commit_all(&scenario);
    let warning = "[agent_shell] mode = \"transactional_host\" is now \"host\"";

    let status = ask(
        &scenario,
        &format!("{RUN_PROMPT} git rev-parse --is-inside-work-tree"),
    );
    let validate = scenario.cli(&["config", "validate"], super::READ_DEADLINE);

    assert!(
        status.stdout.contains(COMMAND_PREFIX) && status.stdout.contains("true"),
        "the command did not run in the project's git repository\n{status}"
    );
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

/// Each file under `dir` but cargo's locks, which every run takes, with
/// when it was last written.
fn modified_times(dir: &Path) -> BTreeMap<PathBuf, SystemTime> {
    let mut found = BTreeMap::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(next) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&next) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else if entry.file_name().to_string_lossy().starts_with(".cargo-") {
                continue;
            } else if let Ok(modified) = entry.metadata().and_then(|meta| meta.modified()) {
                found.insert(path, modified);
            }
        }
    }
    found
}

/// Whether some directory under `dir` is a warm slot's build output.
fn holds_a_slot_build(dir: &Path) -> bool {
    modified_times(dir).keys().any(|path| {
        path.components()
            .collect::<Vec<_>>()
            .windows(3)
            .any(|names| {
                names[0].as_os_str() == "validation"
                    && names[1].as_os_str() == "slot-0"
                    && names[2].as_os_str() == "target"
            })
    })
}

/// ADR-0025 Decision 5: `run_checks` builds where `bash` runs, in the
/// project with its own build output, so a check after the model's own
/// identical build finds it fresh and rebuilds nothing; no warm slot is
/// built.
#[test]
fn run_checks_builds_in_the_project_warm_after_the_models_own_build() {
    let scenario = Scenario::start(append_marker);
    let built = ask(
        &scenario,
        &format!("{RUN_PROMPT} cargo check --workspace --quiet && echo built"),
    );
    assert!(
        built.stdout.contains(COMMAND_PREFIX) && built.stdout.contains("built"),
        "{built}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    let output = scenario.project().join("target/debug");
    let before = modified_times(&output);
    assert!(
        !before.is_empty(),
        "the model's build left no output in the project\n{built}"
    );

    let checked = ask(&scenario, "verify the workspace builds");

    assert!(
        checked
            .stdout
            .contains(&format!("{CHECKED_PREFIX}Result: every check passed.")),
        "{checked}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    let after = modified_times(&output);
    let rebuilt: Vec<_> = before
        .iter()
        .filter(|(path, modified)| after.get(*path) != Some(*modified))
        .map(|(path, _)| path.display().to_string())
        .collect();
    assert!(
        rebuilt.is_empty(),
        "the check rebuilt what the model's build made: {rebuilt:?}"
    );
    assert!(
        !holds_a_slot_build(&scenario.home()),
        "run_checks built in a warm slot"
    );
}
