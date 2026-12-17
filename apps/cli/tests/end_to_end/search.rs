//! A default chat turn's `grep_code` over the whole project, linked (I-099
//! S1, S1b): the search reads every file the agent policy lets the turn
//! read, not the first 100 of the sorted listing, finds a match only the
//! last of them holds, and reads none of the paths the policy hides or the
//! project's `.gitignore` ignores ([testing strategy]).
//!
//! [testing strategy]: ../../../../docs/quality/testing-strategy.md#linked-tests

use super::fixture_model::{COMMAND_PREFIX, GREP_PROMPT};
use super::{append_marker, ask};
use crate::harness::Scenario;

/// What only the last file of the sorted listing holds, and what each
/// hidden path holds too.
const NEEDLE: &str = "NEEDLE_ONLY_HERE";

/// I-099 S1: a project of 1,200 files whose one match sorts last is
/// searched whole; `.env`, `target/`, `node_modules/`, and `.git/` hold the
/// same text and are never named. S1b: neither is `build/`, which the
/// project's `.gitignore` ignores, though a `!` rule names a file in it.
#[test]
fn a_turns_search_reads_the_whole_project_and_no_hidden_path() {
    let scenario = Scenario::start(append_marker);
    let project = scenario.project();
    std::fs::create_dir_all(project.join("notes")).unwrap();
    for index in 0..1200 {
        std::fs::write(
            project.join(format!("notes/n{index:04}.md")),
            format!("note {index}\n"),
        )
        .unwrap();
    }
    std::fs::create_dir_all(project.join("zz")).unwrap();
    std::fs::write(
        project.join("zz/last.rs"),
        format!("const {NEEDLE}: u8 = 1;\n"),
    )
    .unwrap();
    // WHY the `!` rule: git never re-includes a file under a directory it
    // excludes, and neither may the search (I-099 S3).
    std::fs::write(project.join(".gitignore"), "build/\n!build/out.js\n").unwrap();
    for hidden in [
        "build/out.js",
        ".env",
        "target/debug/build.rs",
        "node_modules/pkg/index.js",
        ".git/notes.txt",
    ] {
        let path = project.join(hidden);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, format!("{NEEDLE}\n")).unwrap();
    }

    let searched = ask(&scenario, &format!("{GREP_PROMPT} {NEEDLE}"));

    assert_eq!(searched.code, Some(0), "{searched}");
    assert!(
        searched
            .stdout
            .contains(&format!("{COMMAND_PREFIX}1 match; searched all"))
            && searched
                .stdout
                .contains(&format!("zz/last.rs:1: const {NEEDLE}: u8 = 1;")),
        "the one match, in the last file, after every file was searched\n{searched}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert!(
        searched
            .stdout
            .contains("1 file not searched: ignored by .gitignore."),
        "the ignored build output is counted\n{searched}"
    );
    for hidden in ["build/", ".env", "target/", "node_modules/", ".git/"] {
        assert!(
            !searched.stdout.contains(hidden),
            "{hidden} is hidden from the turn and never searched\n{searched}"
        );
    }
}
