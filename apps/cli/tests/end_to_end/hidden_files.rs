//! What the project's `.agentignore` hides stays hidden from a turn started
//! below the project's root, linked (I-104 S2): its reads, its searches, and
//! the words of its commands; and what a git repository's hides, from a chat
//! without a daemon started below its top (I-104 S5) ([testing strategy]).
//!
//! [testing strategy]: ../../../../docs/quality/testing-strategy.md#linked-tests

use std::path::Path;

use super::fixture_model::{COMMAND_PREFIX, GREP_PROMPT, READ_PROMPT, RUN_PROMPT};
use super::{ASK_DEADLINE, ASK_TIMEOUT_SECS, append_marker};
use crate::harness::{Run, Scenario};

/// What the hidden and the shown files hold.
const WORDS: &str = "WORDS_OF_A_FILE";

fn ask_in(scenario: &Scenario, folder: &Path, prompt: &str) -> Run {
    // WHY no `--yes`: a command that names a hidden path is asked about, and
    // `ask` then denies it.
    let args = ["ask", "--timeout", ASK_TIMEOUT_SECS, prompt];
    let run = scenario.cli_in(folder, &args, ASK_DEADLINE);
    assert_eq!(run.code, Some(0), "{run}\n{}", scenario.daemon_log());
    run
}

#[test]
fn a_turn_below_the_projects_root_keeps_its_hidden_files_hidden() {
    let scenario = Scenario::start(append_marker);
    let project = scenario.project();
    let worktree = ".claude/worktrees/one";
    for file in [
        "sub/private.txt",
        "sub/shown.txt",
        &format!("{worktree}/private.txt"),
    ] {
        let path = project.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, format!("{WORDS}\n")).unwrap();
    }
    std::fs::write(project.join(".agentignore"), "private.txt\n/sub/other/\n").unwrap();

    // The same from the root and from the folder.
    for (folder, prefix) in [("", "sub/"), ("sub", "")] {
        let folder = project.join(folder);
        let read = |name: &str| {
            let asked = format!("{READ_PROMPT} {prefix}{name}");
            ask_in(&scenario, &folder, &asked).stdout
        };
        assert!(read("shown.txt").contains(WORDS));
        let hidden = read("private.txt");
        assert!(
            hidden.contains("path is unavailable") && !hidden.contains(WORDS),
            "from {folder:?}: {hidden}"
        );

        let found = ask_in(&scenario, &folder, &format!("{GREP_PROMPT} {WORDS}")).stdout;
        assert!(
            found.contains(&format!("{COMMAND_PREFIX}1 match"))
                && found.contains(&format!("{prefix}shown.txt:1:")),
            "from {folder:?}: {found}"
        );
        let command = format!("{RUN_PROMPT} cat {prefix}private.txt");
        let command = ask_in(&scenario, &folder, &command);
        assert!(
            !command.stdout.contains(WORDS),
            "from {folder:?}: {command}"
        );
    }

    // The project hides the whole worktree, so only its own rules hold there.
    let asked = format!("{READ_PROMPT} private.txt");
    let read = ask_in(&scenario, &project.join(worktree), &asked);
    assert!(read.stdout.contains(WORDS), "{read}");
}

/// A plain `chat` has no daemon, so the folder it starts in is its project.
#[test]
fn a_plain_chat_below_a_repositorys_top_keeps_its_hidden_files_hidden() {
    let scenario = Scenario::start(append_marker);
    let project = scenario.project();
    let sub = project.join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::create_dir(project.join(".git")).unwrap();
    std::fs::write(project.join(".agentignore"), "/sub/private.txt\n").unwrap();
    let base_url = scenario.model.base_url();
    let read = |name: &str| {
        std::fs::write(sub.join(name), format!("{WORDS}\n")).unwrap();
        let args = [
            "chat",
            "--provider",
            "stub",
            "--base-url",
            &base_url,
            "--model",
            "stub",
            "--api-key",
            "stub-key",
        ];
        let typed = format!("{READ_PROMPT} {name}\n/exit\n");
        let run = scenario.cli_typed_in(&sub, &args, &typed, ASK_DEADLINE);
        assert_eq!(run.code, Some(0), "{run}");
        run
    };

    let shown = read("shown.txt");
    assert!(shown.stdout.contains(WORDS), "{shown}");
    let hidden = read("private.txt");
    let printed = format!("{}{}", hidden.stdout, hidden.stderr);
    assert!(
        printed.contains("path is unavailable") && !printed.contains(WORDS),
        "{hidden}"
    );
}
