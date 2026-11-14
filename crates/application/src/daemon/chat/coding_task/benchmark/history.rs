//! Task set 2 of the live benchmark: past multi-file koteli changes, each
//! replayed on a scratch checkout of its parent commit with the real code
//! graph and the real typecheck and lint, so a plan's steps and joined
//! targets come from real coupling (I-024 S3).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use koteli_core::repository::Repository;
use koteli_core::validation::ChangeCheck;
use koteli_infrastructure::repository::FilesystemRepository;
use koteli_infrastructure::validation::{CommandValidationPipeline, ValidationConfig};

use super::{Delegation, Workspace};
use crate::code_graph::CodeGraphService;

/// One past change: the commit that made it, what it was asked to do (its
/// commit message), and the Rust files it changed, which become the
/// delegation's targets. It is replayed on the commit's parent.
pub(super) struct PastChange {
    pub(super) commit: &'static str,
    pub(super) name: &'static str,
    pub(super) description: &'static str,
    pub(super) targets: &'static [&'static str],
}

/// Task set 2: six changes from one crate up to four, chosen by the user
/// on 2026-11-14.
pub(super) const TASK_SET_2: &[PastChange] = &[
    PastChange {
        commit: "6c44e97",
        name: "split retry charged its children (2 files, 1 crate)",
        description: "A split task's retry is charged what its children spent. \
            TaskSpend records a coordinator attempt (no meter) with its gateway tokens and \
            links each child to it as the child's attempt is built, the joined step of a \
            re-plan too. attempts_used rolls those children's spend and reviews into the \
            parent. A worker's own sub-tasks are not linked: their shares are reserved in \
            its meter, so they count once.",
        targets: &[
            "crates/application/src/agent/factory.rs",
            "crates/application/src/agent/spend.rs",
        ],
    },
    PastChange {
        commit: "58c1b5f",
        name: "split retry on one worker (3 files, 3 crates)",
        description: "A split task's retry runs on one worker instead of re-running every \
            step. The runtime retries a task only after its validated change failed softly, \
            so a coordinator's steps have all merged by then. Its retry re-ran every step as \
            a new worker, each seeing only its own files. task_policy now runs a task \
            carrying retry feedback on one worker with every target \
            (PolicyReason::IntegrationRetry), which also asks no gateway. task retry starts \
            a clean task, planned afresh.",
        targets: &[
            "crates/agents/src/coordinator.rs",
            "crates/application/src/agent/factory.rs",
            "crates/core/src/task_policy.rs",
        ],
    },
    PastChange {
        commit: "549a46e",
        name: "route tasks by risk (3 files, 2 crates)",
        description: "Route delegated tasks to a model by their risk. Optional `low-risk`, \
            `elevated-risk`, and `high-risk` profiles in agents.toml run delegated tasks of \
            that assessed risk (worker, coupling question, and a review without a `reviewer` \
            profile) on their provider, model, and context window; the prompt and tools stay \
            the task's profile's. A risk profile that cannot be built fails the attempt \
            instead of running the task on another model. Without these profiles nothing \
            changes.",
        targets: &[
            "crates/application/src/agent/factory.rs",
            "crates/application/src/agent/reviewer.rs",
            "crates/infrastructure/src/agent_profiles.rs",
        ],
    },
    PastChange {
        commit: "b039064",
        name: "audit refused command values (3 files, 2 crates)",
        description: "The audit trail records command tool values it refuses. A value the \
            model gives an operator command tool's parameter that the tool refuses before \
            running (NUL, leading - or @, absolute or parent path, over 4096 characters) \
            publishes a SecurityDecision with the new point command_value, subject \
            <tool>.<parameter>, and the failed check as reason, never the value. Malformed \
            calls are not recorded; the refusal the model sees is unchanged. The tool \
            records through its turn executor's recorder, so daemon turns record and \
            standalone chat does not.",
        targets: &[
            "crates/infrastructure/src/tools/command_tool.rs",
            "crates/infrastructure/src/tools/workspace_bash.rs",
            "crates/shared/src/event.rs",
        ],
    },
    PastChange {
        commit: "027d8a6",
        name: "interrupted tasks keep timing (4 files, 1 crate)",
        description: "Interrupted tasks keep their checks and timing across a restart. \
            Shutdown now saves each unfinished task's record, still unfinished, with its \
            checks and timing so far, just before cancelling it. On restart such a record \
            restores the checks and the timing, with the attempt that was running marked \
            failed (interrupted); a record without timing restores as before. No record \
            schema change.",
        targets: &[
            "crates/core/src/execution/task_record.rs",
            "crates/core/src/runtime/lifecycle.rs",
            "crates/core/src/runtime/mod.rs",
            "crates/core/src/runtime/timing.rs",
        ],
    },
    PastChange {
        commit: "0b5d6f9",
        name: "shared config may only tighten (7 files, 4 crates)",
        description: "A shared .koteli/koteli.toml may tighten but not relax. With state out \
            of the project, .koteli/ can be committed, and a cloned repository must not \
            switch confirmations off. The TUI now resolves allow_destructive from \
            ~/.koteli/koteli.toml, the shared project file, and a personal \
            .koteli/koteli.local.toml, each over the one before; from the shared file only \
            false applies, and a true there is ignored with a notice naming the file when a \
            chat starts. \"Allow for this directory\" writes the personal file instead of the \
            shared one, and /init writes a .koteli/.gitignore that keeps the personal file \
            and commit staging out.",
        targets: &[
            "apps/tui/src/app/chat/session.rs",
            "apps/tui/src/app/chat_runtime.rs",
            "apps/tui/src/app/config.rs",
            "crates/application/src/daemon/config.rs",
            "crates/application/src/daemon/mod.rs",
            "crates/infrastructure/src/agent_profiles.rs",
            "crates/shared/src/config_dir.rs",
        ],
    },
];

/// The koteli repository this crate is built from.
pub(super) fn koteli_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("the workspace root exists")
}

/// The checks task set 2 runs: typecheck and lint, not tests.
///
/// WHY no tests: a workspace `cargo test` of koteli runs longer than the
/// warm check limit, so every task would fail on time, not on its change.
pub(super) fn validation_config() -> ValidationConfig {
    ValidationConfig {
        run_tests: false,
        ..ValidationConfig::default()
    }
}

/// Extract the tree of `commit`'s parent in the git repository at
/// `repository` into `into`, and check that each target is a file there.
///
/// WHY `git archive`: it writes nothing into the repository's git metadata,
/// and the checkout holds no `.git` a worker could read or change.
pub(super) fn checkout(
    repository: &Path,
    commit: &str,
    targets: &[&str],
    into: &Path,
) -> Result<(), String> {
    std::fs::create_dir_all(into).map_err(|error| format!("{}: {error}", into.display()))?;
    let parent = format!("{commit}^");
    let mut archive = Command::new("git")
        .args(["archive", "--format=tar", &parent])
        .current_dir(repository)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("git archive {parent}: {error}"))?;
    let tar = Command::new("tar")
        .args(["-x", "-C"])
        .arg(into)
        .stdin(archive.stdout.take().expect("piped stdout"))
        .output()
        .map_err(|error| format!("tar: {error}"))?;
    let archived = archive
        .wait_with_output()
        .map_err(|error| format!("git archive {parent}: {error}"))?;
    if !archived.status.success() {
        return Err(format!(
            "commit {commit} has no parent tree here: {}",
            String::from_utf8_lossy(&archived.stderr).trim()
        ));
    }
    if !tar.status.success() {
        return Err(format!(
            "extracting {parent}: {}",
            String::from_utf8_lossy(&tar.stderr).trim()
        ));
    }
    let missing: Vec<&str> = targets
        .iter()
        .copied()
        .filter(|target| !into.join(target).is_file())
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "the parent of {commit} has no {}",
            missing.join(", ")
        ));
    }
    Ok(())
}

/// Build the workspace's dependencies once into the slot's target directory
/// with the commands validation runs, so the first task's checks do not
/// spend its deadline on a cold build. Returns how long it took.
pub(super) fn warm_up(checkout: &Path, slot: &Path) -> Result<Duration, String> {
    let started = Instant::now();
    for args in [
        &["check", "--quiet"][..],
        &["clippy", "--quiet", "--no-deps"][..],
    ] {
        let status = Command::new("cargo")
            .args(args)
            .current_dir(checkout)
            .env("CARGO_TARGET_DIR", slot.join("target"))
            .stdout(Stdio::null())
            .status()
            .map_err(|error| format!("cargo {}: {error}", args.join(" ")))?;
        // WHY not a refusal on a failed build: the parent commit built when
        // it was made; a lint newer than it fails here and in validation
        // alike, and that is the change's starting point, not the run's.
        if !status.success() {
            println!("warm-up: `cargo {}` exited {status}", args.join(" "));
        }
    }
    Ok(started.elapsed())
}

/// The workspace one change runs in: the checkout as a filesystem
/// repository with its store in `store`, the real code graph, and the
/// command validation building in the warm slot at `slot`.
pub(super) fn workspace(checkout: &Path, store: &Path, slot: &Path) -> Workspace {
    let repository: Arc<dyn Repository> = Arc::new(
        FilesystemRepository::try_create_with_store(checkout.into(), store.into(), None)
            .expect("the checkout opens as a repository"),
    );
    let pipeline = Arc::new(
        CommandValidationPipeline::new(checkout.into(), validation_config()).with_warm_slot(slot),
    );
    let change_check = pipeline
        .checks_changes()
        .then(|| pipeline.clone() as Arc<dyn ChangeCheck>);
    Workspace {
        repository,
        validation: pipeline,
        code_graph: Some(CodeGraphService::new(checkout.into())),
        change_check,
        staging: true,
        root: checkout.into(),
    }
}

/// The delegation for `change`: its commit message and its files, with the
/// scripted human allowing.
pub(super) fn delegation(change: &PastChange) -> Delegation {
    Delegation {
        description: change.description.into(),
        targets: change
            .targets
            .iter()
            .map(|target| (*target).into())
            .collect(),
        criteria: Vec::new(),
        human_allows: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A git repository with two commits: `a.rs` is `one` and then `two`,
    /// and the second commit adds `b.rs`. Returns the second commit.
    fn two_commits(dir: &Path) -> String {
        let git = |args: &[&str]| {
            let output = Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
                .args(["-c", "commit.gpgsign=false"])
                .args(args)
                .current_dir(dir)
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE")
                .output()
                .unwrap();
            assert!(output.status.success(), "git {args:?}: {output:?}");
            String::from_utf8(output.stdout).unwrap()
        };
        git(&["init", "-q"]);
        std::fs::write(dir.join("a.rs"), "one").unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "first"]);
        std::fs::write(dir.join("a.rs"), "two").unwrap();
        std::fs::write(dir.join("b.rs"), "new").unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "second"]);
        git(&["rev-parse", "HEAD"]).trim().to_owned()
    }

    #[test]
    fn checkout_extracts_the_parent_tree_without_git_metadata() {
        let repository = tempfile::tempdir().unwrap();
        let commit = two_commits(repository.path());
        let into = tempfile::tempdir().unwrap();

        checkout(repository.path(), &commit, &["a.rs"], into.path()).unwrap();

        assert_eq!(
            std::fs::read_to_string(into.path().join("a.rs")).unwrap(),
            "one"
        );
        assert!(!into.path().join("b.rs").exists());
        assert!(!into.path().join(".git").exists());
    }

    #[test]
    fn checkout_refuses_an_unknown_commit() {
        let repository = tempfile::tempdir().unwrap();
        two_commits(repository.path());
        let into = tempfile::tempdir().unwrap();

        let error = checkout(repository.path(), "0123abc", &["a.rs"], into.path()).unwrap_err();

        assert!(error.contains("0123abc"), "{error}");
    }

    #[test]
    fn checkout_refuses_missing_target() {
        let repository = tempfile::tempdir().unwrap();
        let commit = two_commits(repository.path());
        let into = tempfile::tempdir().unwrap();

        let error =
            checkout(repository.path(), &commit, &["a.rs", "b.rs"], into.path()).unwrap_err();

        assert!(error.contains("b.rs"), "{error}");
        assert!(!error.contains("a.rs"), "{error}");
    }

    #[test]
    fn task_set_2_validation_runs_typecheck_and_lint_not_tests() {
        let config = validation_config();

        assert!(config.run_typecheck);
        assert!(config.run_lint);
        assert!(!config.run_tests);
        assert_eq!(config.timeout, ValidationConfig::default().timeout);
    }

    #[test]
    fn task_set_2_lists_each_change_once_with_several_rust_targets() {
        let mut commits: Vec<&str> = TASK_SET_2.iter().map(|change| change.commit).collect();
        commits.sort();
        commits.dedup();

        assert_eq!(commits.len(), 6);
        for change in TASK_SET_2 {
            assert!(change.targets.len() >= 2, "{}", change.name);
            assert!(
                change.targets.iter().all(|target| target.ends_with(".rs")),
                "{}",
                change.name
            );
        }
    }
}
