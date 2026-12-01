//! A chat turn's runs of the project's own validation commands, kept as
//! checks of what the turn commits (I-081 decision 2).
//!
//! WHY the exact command line: the outcome is then the exit code of the
//! check koteli itself runs on a task's change; a narrower or different
//! command is the model's choice of what "passed" means, and is not kept
//! (option C1 of the [evidence graph] design).
//!
//! WHY the hashes of the files a run saw: the turn may edit a file after a
//! run, and that run then checked other bytes than the ones committed. A
//! run covers a committed file only when it ran on exactly what the commit
//! wrote, so a run before any edit covers nothing the turn changed.
//!
//! [evidence graph]: ../../../docs/semantic/evidence-graph.md

use std::collections::HashMap;
use std::sync::Mutex;

/// One run of a validation command in a chat turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnCheckRun {
    /// The validation check the command is (`Tests`, `TypeCheck`, `Lint`).
    pub check: String,
    /// The command line, trimmed, as the project's validation runs it.
    pub command: String,
    pub exit_code: i32,
    /// The hash ([`crate::repository::content_hash`]) of each file the run
    /// saw, by its turn-relative, `/`-separated path.
    pub files: HashMap<String, String>,
}

/// A run that checked files a commit wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptCheck {
    pub check: String,
    pub command: String,
    pub exit_code: i32,
    /// The project-relative, `/`-separated files the commit wrote with the
    /// bytes this run ran on, sorted.
    pub files: Vec<String>,
}

/// One chat turn's log of validation runs, shared by the turn's shell and
/// command tools (which record) and its repository (which reads it at
/// commit).
#[derive(Debug, Default)]
pub struct TurnChecks {
    /// Each validation check's name and command line.
    commands: Vec<(String, String)>,
    runs: Mutex<Vec<TurnCheckRun>>,
}

impl TurnChecks {
    /// A log for `commands`: each check's name and its exact command line.
    pub fn new(commands: Vec<(String, String)>) -> Self {
        Self {
            commands,
            runs: Mutex::new(Vec::new()),
        }
    }

    /// The check `command` runs, when it is, trimmed, exactly one of the
    /// project's validation command lines.
    pub fn check_of(&self, command: &str) -> Option<&str> {
        let command = command.trim();
        self.commands
            .iter()
            .find(|(_, line)| line == command)
            .map(|(check, _)| check.as_str())
    }

    /// The note a turn's shell adds when `command` narrows one of the
    /// project's validation commands (its program and subcommand, other
    /// arguments) and so is not kept as evidence (I-082 F14).
    ///
    /// WHY said: a model that ran `cargo test --lib util::tests` read its
    /// pass as checked, and nothing told it the run counts for nothing.
    pub fn narrowed_note(&self, command: &str) -> Option<String> {
        let command = command.trim();
        if self.check_of(command).is_some() {
            return None;
        }
        fn head(line: &str) -> Vec<&str> {
            line.split_whitespace().take(2).collect()
        }
        let words = head(command);
        self.commands
            .iter()
            .find(|(_, line)| words.len() == 2 && head(line) == words)
            .map(|(check, line)| {
                format!(
                    "koteli: `{command}` is not the project's {check} command (`{line}`), so its result is not kept as evidence; run `{line}` exactly to keep it."
                )
            })
    }

    /// Keep `run`.
    pub fn record(&self, run: TurnCheckRun) {
        match self.runs.lock() {
            Ok(mut runs) => runs.push(run),
            Err(_) => tracing::warn!("a chat turn's check log is poisoned; a run is not kept"),
        }
    }

    /// The runs kept so far, emptying the log.
    fn take(&self) -> Vec<TurnCheckRun> {
        match self.runs.lock() {
            Ok(mut runs) => std::mem::take(&mut *runs),
            Err(_) => Vec::new(),
        }
    }

    /// The runs that checked what a commit wrote, emptying the log.
    ///
    /// `written` holds each committed file's turn-relative path and the
    /// hash it now holds (`None`: deleted); `project_path` names a path as
    /// the world does. A run is kept for the files whose committed hash is
    /// the one it saw, and dropped when there are none.
    pub fn kept_for(
        &self,
        written: &[(String, Option<String>)],
        project_path: impl Fn(&str) -> String,
    ) -> Vec<KeptCheck> {
        self.take()
            .into_iter()
            .filter_map(|run| {
                let mut files: Vec<String> = written
                    .iter()
                    .filter(|(path, hash)| {
                        hash.as_ref()
                            .is_some_and(|hash| run.files.get(path) == Some(hash))
                    })
                    .map(|(path, _)| project_path(path))
                    .collect();
                if files.is_empty() {
                    tracing::info!(check = %run.check, "a chat turn's check ran on other bytes than it committed; not kept");
                    return None;
                }
                files.sort();
                Some(KeptCheck {
                    check: run.check,
                    command: run.command,
                    exit_code: run.exit_code,
                    files,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checks() -> TurnChecks {
        TurnChecks::new(vec![
            ("TypeCheck".into(), "cargo check --quiet".into()),
            ("Tests".into(), "cargo test --quiet".into()),
        ])
    }

    /// F14: a narrower form of a validation command is told it is not kept;
    /// the exact command and an unrelated one get no note.
    #[test]
    fn a_narrowed_validation_command_is_told_it_is_not_kept() {
        let checks = checks();

        let note = checks
            .narrowed_note("cargo test --lib util::tests")
            .expect("a narrowed run is told");
        assert!(
            note.contains("not the project's Tests command (`cargo test --quiet`)"),
            "{note}"
        );
        assert_eq!(checks.narrowed_note(" cargo test --quiet "), None);
        assert_eq!(checks.narrowed_note("cargo fmt"), None);
        assert_eq!(checks.narrowed_note("ls src"), None);
    }

    fn run(exit_code: i32, files: &[(&str, &str)]) -> TurnCheckRun {
        TurnCheckRun {
            check: "Tests".into(),
            command: "cargo test --quiet".into(),
            exit_code,
            files: files
                .iter()
                .map(|(path, hash)| ((*path).to_owned(), (*hash).to_owned()))
                .collect(),
        }
    }

    fn written(files: &[(&str, Option<&str>)]) -> Vec<(String, Option<String>)> {
        files
            .iter()
            .map(|(path, hash)| ((*path).to_owned(), hash.map(str::to_owned)))
            .collect()
    }

    #[test]
    fn only_the_exact_validation_command_line_is_a_check() {
        let checks = checks();
        assert_eq!(checks.check_of("  cargo test --quiet\n"), Some("Tests"));
        assert_eq!(checks.check_of("cargo check --quiet"), Some("TypeCheck"));
        assert_eq!(checks.check_of("cargo test --quiet -p x"), None);
        assert_eq!(checks.check_of("cargo test"), None);
        assert_eq!(checks.check_of("ls"), None);
    }

    #[test]
    fn a_run_on_the_committed_bytes_is_kept_for_those_files() {
        let checks = checks();
        checks.record(run(0, &[("src/util.rs", "h2"), ("src/lib.rs", "l1")]));
        let kept = checks.kept_for(&written(&[("src/util.rs", Some("h2"))]), |path| {
            format!("crate/{path}")
        });
        assert_eq!(
            kept,
            [KeptCheck {
                check: "Tests".into(),
                command: "cargo test --quiet".into(),
                exit_code: 0,
                files: vec!["crate/src/util.rs".into()],
            }]
        );
        assert!(
            checks
                .kept_for(&written(&[("src/util.rs", Some("h2"))]), str::to_owned)
                .is_empty()
        );
    }

    #[test]
    fn a_run_its_later_edits_made_out_of_date_is_dropped() {
        let checks = checks();
        // Before any edit, then after a first edit the turn changed again.
        checks.record(run(1, &[("src/util.rs", "h0")]));
        checks.record(run(0, &[("src/util.rs", "h1")]));
        let kept = checks.kept_for(&written(&[("src/util.rs", Some("h2"))]), str::to_owned);
        assert!(kept.is_empty(), "{kept:?}");
    }

    #[test]
    fn a_run_covers_only_the_files_it_saw_as_committed() {
        let checks = checks();
        checks.record(run(1, &[("src/a.rs", "a2"), ("src/b.rs", "b1")]));
        let kept = checks.kept_for(
            &written(&[
                ("src/a.rs", Some("a2")),
                ("src/b.rs", Some("b2")),
                ("src/c.rs", None),
            ]),
            str::to_owned,
        );
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].files, ["src/a.rs"]);
        assert_eq!(kept[0].exit_code, 1);
    }
}
