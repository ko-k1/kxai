use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use crate::tools::{Invocation, WorkspaceExecutor};
use async_trait::async_trait;
use koteli_core::criteria::{self, Checkable, Outcome, PublicItems};
use koteli_core::message::WaitClock;
use koteli_core::repository::{content_hash, is_reserved_repository_path, validate_workspace_path};
pub use koteli_core::validation::{
    ChangeCheck, CheckRun, ProjectCheck, ProjectCheckRun, ProjectChecks, ValidationPipeline,
    ValidationReport, ValidationResult, ValidationStatus, WorkspaceView,
};
use koteli_shared::error::SystemError;
use koteli_shared::event::ChangeType;
use koteli_shared::task::Task;
use tempfile::TempDir;
use tokio::process::Command;

use crate::process::{
    BuildContainer, ContainerMount, MAX_PROCESS_STREAM_BYTES, OciSandboxRunner, ProcessError,
    run_bounded_output,
};
use crate::project_path::is_reparse_point;

mod test_failures;
use test_failures::TestFailures;

const MAX_MATERIALIZED_FILE_BYTES: u64 = 16 * 1024 * 1024;

/// The whole stdout and stderr of a check's command that finished and
/// failed, which its result holds only the first lines of.
struct CapturedOutput {
    stdout: String,
    stderr: String,
}

/// Baseline validator used when no materialized project checkout is available.
///
/// It validates hash binding while reporting unavailable external checks as
/// skipped rather than claiming they passed.
pub struct BaselineValidationPipeline;

#[async_trait]
impl ValidationPipeline for BaselineValidationPipeline {
    async fn validate(
        &self,
        workspace: &WorkspaceView,
        task: &Task,
        _waits: &WaitClock,
    ) -> Result<ValidationReport, SystemError> {
        let checkable = criteria::checkable(&task.brief.acceptance_criteria);
        Ok(ValidationReport {
            results: [
                ValidationResult::skipped("TypeCheck", true, "no materialized project checkout"),
                ValidationResult::skipped("Lint", false, "no materialized project checkout"),
                ValidationResult::skipped("Tests", false, "no materialized project checkout"),
                ValidationResult::skipped("Semantic", false, "semantic validation is unavailable"),
            ]
            .into_iter()
            // WHY recorded as skipped: a criterion the system could not
            // check must keep the task below `VERIFIED`, not vanish.
            .chain(criteria::check(&criteria::all_unchecked(
                &checkable,
                "no materialized project checkout",
            )))
            .collect(),
            validated_hashes: workspace.expected_hashes().clone(),
        })
    }
}

#[derive(Clone)]
pub struct ValidationConfig {
    pub run_ast: bool,
    pub run_typecheck: bool,
    pub run_lint: bool,
    pub run_source_policy: bool,
    pub run_tests: bool,
    pub run_semantic: bool,
    pub timeout: Duration,
    /// The limit per check while a warm slot has no finished build: its
    /// first build compiles every dependency.
    pub cold_timeout: Duration,
}

/// `cargo`'s arguments for each command check validation runs: what a
/// chat turn's run must equal to count as that check (I-081 S3).
///
/// WHY `--workspace` in every one (I-085 S1): at the root of a workspace
/// that is itself a package, cargo selects only that package, so a member
/// the root does not depend on was never compiled, linted, or tested, and a
/// change that broke it passed every check. In a virtual workspace the flag
/// selects what cargo already did.
const TYPECHECK_ARGS: &[&str] = &["check", "--workspace", "--quiet"];
const LINT_ARGS: &[&str] = &[
    "clippy",
    "--workspace",
    "--quiet",
    "--no-deps",
    "--",
    "-D",
    "warnings",
];
/// Lint on a project the change creates: clippy's warnings do not fail it.
const NEW_PROJECT_LINT_ARGS: &[&str] = &["clippy", "--workspace", "--quiet", "--no-deps"];
/// WHY `--no-fail-fast` (I-085 S2): cargo stops at the first test binary
/// that fails, so a test failing before the change hid every later one,
/// and a run without the change could not be compared with it.
const TESTS_ARGS: &[&str] = &["test", "--workspace", "--quiet", "--no-fail-fast"];

/// Cargo's color setting in every check, wherever it runs.
///
/// WHY never: the checks read cargo's output, pairing each failed test with
/// the target named on a `to rerun pass` line, and send its failures to the
/// model as text. Colored by `CARGO_TERM_COLOR=always` in the daemon's
/// environment, as CI sets it, or by a project's `[term] color`, those lines
/// matched nothing and the model read escape codes. The variable overrides
/// cargo's configuration.
const PLAIN_CARGO_OUTPUT: (&str, &str) = ("CARGO_TERM_COLOR", "never");

/// [`PLAIN_CARGO_OUTPUT`] as an owned variable, for a sandbox's environment.
fn plain_cargo_output() -> (String, String) {
    (
        PLAIN_CARGO_OUTPUT.0.to_owned(),
        PLAIN_CARGO_OUTPUT.1.to_owned(),
    )
}

/// Lint's arguments for `changes`: without `-D warnings` when they create
/// the manifest of `project`, a new project.
///
/// WHY (I-083 S6, the user's choice of 2026-12-02): live, a new crate a
/// real model wrote failed on style lints (`io::Error::other`, a redundant
/// closure) attempt after attempt while it compiled and ran; an existing
/// project keeps its own bar.
fn lint_args(
    changes: &[koteli_shared::event::FileChange],
    project: &CargoProject,
) -> &'static [&'static str] {
    let creates_project = changes.iter().any(|change| {
        change.path == project.manifest()
            && change.change_type == koteli_shared::event::ChangeType::Create
    });
    if creates_project {
        NEW_PROJECT_LINT_ARGS
    } else {
        LINT_ARGS
    }
}

/// `result` of a `TypeCheck` that passed, failed when `changes` create a Rust
/// file no module in the checkout at `root` declares: `cargo check` passed
/// without compiling it.
///
/// WHY (I-084 R3): live, a split step's new `src/csv.rs` passed `TypeCheck`
/// in 111 ms because nothing declared it, its sibling's worker removed the
/// declaration, and the task merged `VERIFIED` with the module out of the
/// crate. Naming the declaring file lets a split parent re-plan the step
/// with the sibling that owns it.
fn with_undeclared_modules(
    result: ValidationResult,
    root: &Path,
    changes: &[koteli_shared::event::FileChange],
) -> ValidationResult {
    if result.status != ValidationStatus::Passed {
        return result;
    }
    let undeclared: Vec<String> = changes
        .iter()
        .filter(|change| matches!(change.change_type, ChangeType::Create | ChangeType::Rename))
        .filter_map(|change| undeclared_module(root, &change.path.replace('\\', "/")))
        .collect();
    if undeclared.is_empty() {
        return result;
    }
    ValidationResult::failed("TypeCheck", true, undeclared.join("\n"))
}

/// Why the new file `path` (`/`-separated, relative to `root`) is not part of
/// its crate, or `None` when a module declares it or none needs to: a file
/// outside a package's `src/`, a crate root, a file the manifest names, or a
/// package using `#[path]` or `include!`, which no text search can follow.
fn undeclared_module(root: &Path, path: &str) -> Option<String> {
    let stem = path.strip_suffix(".rs")?;
    let (directory, file) = stem.rsplit_once('/')?;
    // The nearest package above the file, and the file's path inside it.
    let package = std::iter::successors(Some(directory), |current| {
        current.rsplit_once('/').map(|(parent, _)| parent)
    })
    .chain([""])
    .find(|candidate| root.join(candidate).join("Cargo.toml").is_file())?;
    let inside = match package {
        "" => path,
        package => path.strip_prefix(package)?.strip_prefix('/')?,
    };
    let source = inside.strip_prefix("src/")?;
    let root_file = matches!(source, "lib.rs" | "main.rs")
        || source
            .strip_prefix("bin/")
            .is_some_and(|binary| !binary.contains('/') || binary.ends_with("/main.rs"));
    let manifest = fs::read_to_string(root.join(package).join("Cargo.toml")).unwrap_or_default();
    if root_file || manifest.contains(&format!("\"{inside}\"")) {
        return None;
    }
    let sources = root.join(package).join("src");
    if escapes_text_search(&sources) {
        return None;
    }
    // `D/x/mod.rs` is module `x` of `D`, as `D/x.rs` is.
    let (name, declaring) = match file {
        "mod" => match directory.rsplit_once('/') {
            Some((parent, module)) => (module, parent),
            None => return None,
        },
        module => (module, directory),
    };
    let mut candidates: Vec<String> = fs::read_dir(root.join(declaring))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|entry| entry.ends_with(".rs"))
        .map(|entry| format!("{declaring}/{entry}"))
        .filter(|candidate| candidate != path)
        .collect();
    if root.join(format!("{declaring}.rs")).is_file() {
        candidates.push(format!("{declaring}.rs"));
    }
    candidates.sort();
    let declaration = regex::Regex::new(&format!(
        r"(?m)(?:^|[^A-Za-z0-9_])mod\s+(?:r#)?{}\s*;",
        regex::escape(name)
    ))
    .ok()?;
    if candidates.iter().any(|candidate| {
        fs::read_to_string(root.join(candidate)).is_ok_and(|content| declaration.is_match(&content))
    }) {
        return None;
    }
    // WHY the usual declaring files first: they are where a model should
    // add the line, and the sibling step owning one is what a re-plan joins.
    let usual: Vec<&String> = candidates
        .iter()
        .filter(|candidate| {
            ["lib.rs", "main.rs", "mod.rs"]
                .iter()
                .any(|usual| candidate.ends_with(&format!("/{usual}")))
                || **candidate == format!("{declaring}.rs")
        })
        .collect();
    let named = if usual.is_empty() {
        candidates.iter().collect::<Vec<_>>()
    } else {
        usual
    };
    let place = if named.is_empty() {
        format!("a new `{declaring}/mod.rs` or `{declaring}.rs`")
    } else {
        named
            .iter()
            .map(|candidate| candidate.as_str())
            .collect::<Vec<_>>()
            .join(" or ")
    };
    Some(format!(
        "{path} is a new Rust file no module declares, so the build did not compile it: \
         declare it with `mod {name};` in {place}"
    ))
}

/// Whether a `.rs` file under `sources` uses `#[path` or `include!(`, which
/// can place a module where a text search for `mod x;` would not find it.
fn escapes_text_search(sources: &Path) -> bool {
    let mut pending = vec![sources.to_path_buf()];
    while let Some(directory) = pending.pop() {
        let Ok(entries) = fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|extension| extension == "rs")
                && fs::read_to_string(&path).is_ok_and(|content| {
                    content.contains("#[path") || content.contains("include!(")
                })
            {
                return true;
            }
        }
    }
    false
}

/// The Cargo project a change's checks build.
#[derive(Debug, PartialEq, Eq)]
enum CargoProject {
    /// The root `Cargo.toml`.
    Root,
    /// No root manifest: the one nearest above the changed files, as a
    /// root-relative path.
    Nested(String),
    /// No Cargo project to build, and why.
    None(&'static str),
}

impl CargoProject {
    /// Find it for `changes` in the checkout at `root`.
    ///
    /// WHY a crate below the root (I-083 F30): live, a real model made its
    /// new tool as `clipq/` with no root manifest, every cargo check was
    /// skipped, and code that did not compile merged.
    fn of(root: &Path, changes: &[koteli_shared::event::FileChange]) -> Self {
        if root.join("Cargo.toml").is_file() {
            return Self::Root;
        }
        let mut found: Vec<String> = Vec::new();
        for change in changes {
            let mut dir = Path::new(&change.path).parent();
            while let Some(current) = dir.filter(|dir| !dir.as_os_str().is_empty()) {
                let manifest = current.join("Cargo.toml");
                if root.join(&manifest).is_file() {
                    let manifest = manifest.to_string_lossy().replace('\\', "/");
                    if !found.contains(&manifest) {
                        found.push(manifest);
                    }
                    break;
                }
                dir = current.parent();
            }
        }
        match found.as_slice() {
            [] => Self::None("no Cargo.toml: not a Rust workspace"),
            [manifest] => Self::Nested(manifest.clone()),
            // WHY no pick: checking one of them would pass the others unchecked.
            _ => Self::None("no root Cargo.toml, and the change spans several crates"),
        }
    }

    /// Cargo's arguments for this project: `args` itself at the root (the
    /// exact line a chat turn's run must match), else with `--manifest-path`
    /// after the subcommand.
    fn args<'a>(&'a self, args: &[&'a str]) -> Vec<&'a str> {
        match (self, args.split_first()) {
            (Self::Nested(manifest), Some((subcommand, rest))) => {
                let mut with = vec![*subcommand, "--manifest-path", manifest.as_str()];
                with.extend_from_slice(rest);
                with
            }
            _ => args.to_vec(),
        }
    }

    /// The manifest's root-relative path.
    fn manifest(&self) -> &str {
        match self {
            Self::Nested(manifest) => manifest,
            _ => "Cargo.toml",
        }
    }
}

impl ValidationConfig {
    /// Each enabled command check's name and its command line, as this
    /// validation runs it on a Rust workspace.
    ///
    /// WHY from the same constants `validate` runs: a chat turn's run counts
    /// as a check only when it is exactly the project's own (I-081 S3).
    pub fn commands(&self) -> Vec<(String, String)> {
        [
            (self.run_typecheck, "TypeCheck", TYPECHECK_ARGS),
            (self.run_lint, "Lint", LINT_ARGS),
            (self.run_tests, "Tests", TESTS_ARGS),
        ]
        .into_iter()
        .filter(|(enabled, _, _)| *enabled)
        .map(|(_, name, args)| (name.to_owned(), format!("cargo {}", args.join(" "))))
        .collect()
    }
}

impl Default for ValidationConfig {
    fn default() -> Self {
        Self {
            run_ast: true,
            run_typecheck: true,
            run_lint: true,
            run_source_policy: true,
            run_tests: true,
            run_semantic: true,
            timeout: Duration::from_secs(120),
            cold_timeout: Duration::from_secs(900),
        }
    }
}

pub struct CommandValidationPipeline {
    repo_path: PathBuf,
    config: ValidationConfig,
    cargo_available: bool,
    slot: Option<WarmSlot>,
    /// Run cargo checks in this sandbox instead of on the host.
    container: Option<OciSandboxRunner>,
    /// Reads Rust items for `pub:` criteria; without one they are unchecked.
    public_items: Option<Arc<dyn PublicItems>>,
    /// Each task's signed grant token; none hands none to commands.
    grants: Option<Arc<dyn koteli_core::authority::GrantTokens>>,
    /// Run cargo checks in a Firecracker microVM instead (I-058 S3).
    firecracker: Option<crate::process::firecracker::FirecrackerRunner>,
}

/// A persistent checkout and build directory that validations take turns
/// in, so each build reuses the last one's work.
struct WarmSlot {
    /// The slot's own directory: outside the checkout, so a fetch started
    /// here reads none of the change's cargo configuration.
    root: PathBuf,
    checkout: PathBuf,
    target: PathBuf,
    /// Dependencies fetched for container builds, which have no network.
    cargo_home: PathBuf,
    /// Held for a whole validation; `true` once a build finished here.
    built: tokio::sync::Mutex<bool>,
    /// How long a change check waits for the lock.
    check_wait: Duration,
}

/// Where one validation's commands run.
struct BuildSite<'a> {
    root: &'a Path,
    target: PathBuf,
    timeout: Duration,
    /// The target directory outlives the validation, so a build stopped at
    /// its limit can be resumed.
    resumable: bool,
    /// The warm slot's directory and dependency home, which a container
    /// build needs; `None` outside a slot.
    slot: Option<(&'a Path, &'a Path)>,
    /// The task's signed grant, handed to its commands as `KOTELI_GRANT`
    /// and never shown in their output (I-058 S2).
    grant: Option<String>,
}

/// The name a task's commands find their signed grant under.
pub const GRANT_ENV: &str = "KOTELI_GRANT";

/// `text` with `secret` replaced, so a token never reaches a check's
/// message, the retry's feedback, or evidence.
fn redact(text: String, secret: Option<&str>) -> String {
    match secret.filter(|secret| !secret.is_empty()) {
        Some(secret) => text.replace(secret, "[REDACTED]"),
        None => text,
    }
}

/// How many more times a timed-out check runs in a warm slot. Each run
/// resumes the build, since cargo keeps every crate it finished.
const RESUMES_AFTER_TIMEOUT: u32 = 2;

/// Output lines a failed validation check reports.
const REPORT_LINES: usize = 8;

/// Diagnostic lines a change check returns: enough for several errors in
/// cargo's one-line format, bounded so a broken build cannot flood the
/// agent's context.
const CHANGE_CHECK_LINES: usize = 40;

/// Longest the start-up probe of a container's toolchain may take.
const CONTAINER_PROBE_LIMIT: Duration = Duration::from_secs(60);

/// Longest a change check waits for the slot a validation holds.
///
/// WHY bounded and not marked as a wait: the check runs inside the agent's
/// tool loop, which has no wait clock to mark; an unbounded wait would be
/// charged to the task's deadline.
const CHANGE_CHECK_SLOT_WAIT: Duration = Duration::from_secs(30);

impl CommandValidationPipeline {
    pub fn new(repo_path: PathBuf, config: ValidationConfig) -> Self {
        let cargo_available = Self::probe_cargo();
        Self {
            repo_path,
            config,
            cargo_available,
            slot: None,
            container: None,
            public_items: None,
            grants: None,
            firecracker: None,
        }
    }

    /// Hand each task's commands its signed grant from `grants` (I-058 S2).
    pub fn with_grant_tokens(
        mut self,
        grants: Arc<dyn koteli_core::authority::GrantTokens>,
    ) -> Self {
        self.grants = Some(grants);
        self
    }

    /// `task`'s grant token, when grants are handed out.
    fn grant_of(&self, task: &Task) -> Option<String> {
        self.grants.as_ref()?.token_for(task.id)
    }

    /// Decide `pub:` acceptance criteria with `reader`.
    pub fn with_public_items(mut self, reader: Arc<dyn PublicItems>) -> Self {
        self.public_items = Some(reader);
        self
    }

    /// Run the cargo checks in `runner`'s sandbox: dependencies are fetched
    /// on the host into the slot, and every build runs offline in the
    /// container. Needs a warm slot; without one each cargo check fails.
    /// Run each cargo check in a fresh Firecracker microVM (I-058 S3).
    pub fn with_firecracker(
        mut self,
        runner: crate::process::firecracker::FirecrackerRunner,
    ) -> Self {
        self.firecracker = Some(runner);
        self
    }

    /// `program args` in a microVM at `site`, as a check's result.
    #[allow(clippy::too_many_arguments)]
    async fn run_in_microvm(
        &self,
        runner: &crate::process::firecracker::FirecrackerRunner,
        site: &BuildSite<'_>,
        name: &str,
        program: &str,
        args: &[&str],
        hard: bool,
        max_lines: usize,
    ) -> ValidationResult {
        let command: Vec<String> = std::iter::once(program.to_owned())
            .chain(args.iter().map(|arg| (*arg).to_owned()))
            .collect();
        let env: Vec<(String, String)> = std::iter::once(plain_cargo_output())
            .chain(
                site.grant
                    .iter()
                    .map(|grant| (GRANT_ENV.to_owned(), grant.clone())),
            )
            .collect();
        let started = std::time::Instant::now();
        match runner.run(site.root, &command, &env, site.timeout).await {
            Ok(output) if output.exit_code == 0 => ValidationResult::passed(name, hard)
                .with_run(CheckRun::new(started.elapsed(), false)),
            Ok(output) => ValidationResult::failed(
                name,
                hard,
                redact(
                    first_lines(&output.output, max_lines),
                    site.grant.as_deref(),
                ),
            )
            .with_run(CheckRun::new(started.elapsed(), false)),
            // WHY hard whatever the check: the change was never checked,
            // as when a container cannot start.
            Err(reason) => ValidationResult::failed(
                name,
                true,
                format!("the microVM could not run the check: {reason}"),
            )
            .with_run(CheckRun::new(started.elapsed(), false)),
        }
    }

    pub fn with_container(mut self, runner: OciSandboxRunner) -> Self {
        self.container = Some(runner);
        self
    }

    /// Whether the container can build: its image answers for cargo and
    /// clippy. Run once at start, so a missing toolchain stops the daemon
    /// instead of failing every task.
    pub async fn check_container(&self) -> Result<(), String> {
        let Some(runner) = &self.container else {
            return Ok(());
        };
        let probe = tempfile::tempdir().map_err(|error| error.to_string())?;
        for program in [
            vec!["cargo".to_owned(), "--version".into()],
            vec!["cargo".to_owned(), "clippy".into(), "--version".into()],
        ] {
            let output = runner
                .run_build(
                    probe.path(),
                    &program,
                    &BuildContainer::default(),
                    CONTAINER_PROBE_LIMIT,
                )
                .await
                .map_err(|error| format!("`{}` in the image: {error}", program.join(" ")))?;
            if output.exit_code != 0 {
                return Err(format!(
                    "the image cannot run `{}` (exit {}): {}",
                    program.join(" "),
                    output.exit_code,
                    first_lines(&String::from_utf8_lossy(&output.stderr), REPORT_LINES)
                ));
            }
        }
        Ok(())
    }

    /// Validate in a warm slot kept in `directory` instead of a fresh
    /// temporary build each time. One validation uses the slot at a time;
    /// the others wait, and their wait is marked on their clock.
    pub fn with_warm_slot(mut self, directory: impl Into<PathBuf>) -> Self {
        let directory = directory.into();
        self.slot = Some(WarmSlot {
            checkout: directory.join("checkout"),
            target: directory.join("target"),
            cargo_home: directory.join("cargo-home"),
            root: directory,
            built: tokio::sync::Mutex::new(false),
            check_wait: CHANGE_CHECK_SLOT_WAIT,
        });
        self
    }

    /// Whether [`ChangeCheck`] can answer: it needs cargo and a warm slot,
    /// since without one every check is a full cold build.
    /// With a container it builds there, as validation does.
    pub fn checks_changes(&self) -> bool {
        self.cargo_available && self.slot.is_some()
    }

    /// The checks this pipeline runs and their limits.
    pub fn config(&self) -> &ValidationConfig {
        &self.config
    }

    fn probe_cargo() -> bool {
        std::process::Command::new("cargo")
            .arg("--version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    }

    /// Run one cargo check, resuming it in a warm slot when it stops at its
    /// limit.
    ///
    /// WHY a timeout is not a failure: it says nothing about the change, and
    /// a soft failure would re-run the whole agent to meet the same limit. A
    /// soft check that never finishes is skipped with the reason; a hard one
    /// still blocks the commit, saying validation could not finish.
    async fn run_check(
        &self,
        site: &BuildSite<'_>,
        name: &str,
        program: &str,
        args: &[&str],
        hard: bool,
    ) -> ValidationResult {
        self.run_check_capturing(site, name, program, args, hard, REPORT_LINES)
            .await
            .0
    }

    /// [`Self::run_check`], reporting up to `max_lines` of a failure, with
    /// what a run that finished and failed printed
    /// ([`Self::run_command_capturing`]).
    async fn run_check_capturing(
        &self,
        site: &BuildSite<'_>,
        name: &str,
        program: &str,
        args: &[&str],
        hard: bool,
        max_lines: usize,
    ) -> (ValidationResult, Option<CapturedOutput>) {
        let mut runs = 1;
        let mut spent = 0;
        let (mut result, mut output) = self
            .run_command_capturing(site, name, program, args, hard, max_lines)
            .await;
        while site.resumable && result.timed_out() && runs <= RESUMES_AFTER_TIMEOUT {
            spent += result.run.as_ref().map_or(0, |run| run.duration_ms);
            runs += 1;
            (result, output) = self
                .run_command_capturing(site, name, program, args, hard, max_lines)
                .await;
        }
        let Some(run) = result.run.clone().filter(|run| run.timed_out) else {
            return (result, output);
        };
        let total = CheckRun {
            duration_ms: spent + run.duration_ms,
            timed_out: true,
            ..run
        };
        let limit = format!(
            "did not finish within {}s ({runs} run{})",
            site.timeout.as_secs(),
            if runs == 1 { "" } else { "s" }
        );
        let result = if hard {
            ValidationResult::failed(name, true, format!("validation could not finish: {limit}"))
                .with_run(total)
        } else {
            ValidationResult::skipped(name, false, format!("{limit}; not a verdict on the change"))
                .with_run(total)
        };
        (result, None)
    }

    async fn run_command(
        &self,
        site: &BuildSite<'_>,
        name: &str,
        program: &str,
        args: &[&str],
        hard: bool,
        max_lines: usize,
    ) -> ValidationResult {
        self.run_command_capturing(site, name, program, args, hard, max_lines)
            .await
            .0
    }

    /// [`Self::run_command`], with the whole stdout and stderr of a command
    /// that finished and failed on the host or in the container, whose
    /// result holds only their first lines. `None` otherwise: the microVM
    /// returns one stream, interleaved.
    async fn run_command_capturing(
        &self,
        site: &BuildSite<'_>,
        name: &str,
        program: &str,
        args: &[&str],
        hard: bool,
        max_lines: usize,
    ) -> (ValidationResult, Option<CapturedOutput>) {
        if let Some(runner) = &self.firecracker {
            let result = self
                .run_in_microvm(runner, site, name, program, args, hard, max_lines)
                .await;
            return (result, None);
        }
        if let Some(runner) = &self.container {
            return match self
                .run_in_container(runner, site, name, program, args, hard, max_lines)
                .await
            {
                Ok(outcome) => outcome,
                // WHY hard whatever the check: the change was never
                // checked, and a soft failure would send it back to the
                // agent as if it were the change's fault.
                Err(failure) => (failure.into_hard_failure(name), None),
            };
        }
        let mut command = Command::new(program);
        command
            .args(args)
            .current_dir(site.root)
            .env("CARGO_TARGET_DIR", &site.target)
            .env(PLAIN_CARGO_OUTPUT.0, PLAIN_CARGO_OUTPUT.1)
            .kill_on_drop(true)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        scrub_secrets(&mut command);
        // WHY after the scrub: the grant is the one credential the task's
        // own commands are meant to hold.
        if let Some(grant) = &site.grant {
            command.env(GRANT_ENV, grant);
        }
        let started = std::time::Instant::now();
        let output = match run_bounded_output(command, site.timeout, MAX_PROCESS_STREAM_BYTES).await
        {
            Ok(output) => output,
            Err(error) => {
                // WHY from the variant: whether a check ran out of time is
                // data for retry decisions (S3), never read from its text.
                let timed_out = matches!(error, ProcessError::Timeout(_));
                let result = ValidationResult::failed(name, hard, error.to_string())
                    .with_run(CheckRun::new(started.elapsed(), timed_out));
                return (result, None);
            }
        };
        let run = CheckRun::new(started.elapsed(), false);

        if output.status.success() {
            (ValidationResult::passed(name, hard).with_run(run), None)
        } else {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let stdout = String::from_utf8_lossy(&output.stdout);
            let message = redact(
                failure_message(&stderr, &stdout, max_lines),
                site.grant.as_deref(),
            );
            let captured = CapturedOutput {
                stdout: redact(stdout.into_owned(), site.grant.as_deref()),
                stderr: redact(stderr.into_owned(), site.grant.as_deref()),
            };
            (
                ValidationResult::failed(name, hard, message).with_run(run),
                Some(captured),
            )
        }
    }

    /// [`Self::run_command`] in the container: the checkout, the slot's
    /// target directory, and its fetched dependencies, with no network and
    /// no host variable. `Err` when the container could not run the check,
    /// which says nothing about the change.
    #[allow(clippy::too_many_arguments)]
    async fn run_in_container(
        &self,
        runner: &OciSandboxRunner,
        site: &BuildSite<'_>,
        name: &str,
        program: &str,
        args: &[&str],
        hard: bool,
        max_lines: usize,
    ) -> Result<(ValidationResult, Option<CapturedOutput>), ContainerFailure> {
        let build = Self::container_build(site)?;
        let command: Vec<String> = std::iter::once(program.to_owned())
            .chain(args.iter().map(|arg| (*arg).to_owned()))
            .collect();
        let started = std::time::Instant::now();
        let output = match runner
            .run_build(site.root, &command, &build, site.timeout)
            .await
        {
            Ok(output) => output,
            Err(error @ ProcessError::Timeout(_)) => {
                let result = ValidationResult::failed(name, hard, error.to_string())
                    .with_run(CheckRun::new(started.elapsed(), true));
                return Ok((result, None));
            }
            Err(error) => {
                return Err(ContainerFailure {
                    reason: format!("container runtime failed: {error}"),
                    run: Some(CheckRun::new(started.elapsed(), false)),
                });
            }
        };
        let run = CheckRun::new(started.elapsed(), false);
        if output.exit_code == 0 {
            return Ok((ValidationResult::passed(name, hard).with_run(run), None));
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let message = failure_message(&stderr, &stdout, max_lines);
        let captured = CapturedOutput {
            stdout: stdout.into_owned(),
            stderr: stderr.into_owned(),
        };
        Ok((
            ValidationResult::failed(name, hard, message).with_run(run),
            Some(captured),
        ))
    }

    /// The outcome of each criterion of `checkable`, in order, given the
    /// status of the `Tests` check this validation ran and the tests that
    /// failed in it (`failing`, when it passed over failures that were
    /// there before the change). `file:`, `no file:`, and `pub:` read the
    /// checkout these checks built, so they hold for the project with the
    /// change applied.
    async fn criteria_outcomes(
        &self,
        site: &BuildSite<'_>,
        project: &CargoProject,
        checkable: &[(String, Checkable)],
        tests: Option<ValidationStatus>,
        failing: &[String],
    ) -> Vec<(String, Outcome)> {
        let wants_tests = checkable
            .iter()
            .any(|(_, form)| matches!(form, Checkable::Test(_)));
        let listing = match wants_tests {
            true => self.list_tests(site, project, tests).await,
            false => Ok(Default::default()),
        };
        checkable
            .iter()
            .map(|(text, form)| {
                let outcome = match form {
                    Checkable::Test(name) => match &listing {
                        Ok((listed, ignored)) => criteria::failing_test_outcome(name, failing)
                            .unwrap_or_else(|| criteria::test_outcome(name, listed, ignored)),
                        Err(reason) => Outcome::Unchecked(reason.clone()),
                    },
                    Checkable::File(path) => match path_exists(site.root, path) {
                        Ok(exists) => criteria::file_outcome(path, true, exists),
                        Err(reason) => Outcome::Unchecked(reason),
                    },
                    Checkable::NoFile(path) => match path_exists(site.root, path) {
                        Ok(exists) => criteria::file_outcome(path, false, exists),
                        Err(reason) => Outcome::Unchecked(reason),
                    },
                    Checkable::Pub { file, item } => self.pub_outcome(site.root, file, item),
                };
                (text.clone(), outcome)
            })
            .collect()
    }

    /// Every test `cargo test` lists, and the ignored ones.
    ///
    /// WHY only after `Tests` passed: a listed test passed only if the
    /// suite that runs it passed; otherwise a `test:` criterion is
    /// unchecked, not unmet, since the evidence is missing rather than
    /// against it.
    async fn list_tests(
        &self,
        site: &BuildSite<'_>,
        project: &CargoProject,
        tests: Option<ValidationStatus>,
    ) -> Result<(Vec<String>, Vec<String>), String> {
        match tests {
            Some(ValidationStatus::Passed) => {}
            Some(ValidationStatus::Failed) => return Err("`Tests` failed".into()),
            Some(ValidationStatus::Skipped) | None => return Err("`Tests` did not run".into()),
        }
        // WHY `Tests`' own arguments: the list then covers exactly the tests
        // that ran (every member's, I-085 S1), and reuses the build it just
        // made; on the same manifest, so a crate below the root lists its own.
        let listed = self
            .capture_stdout(
                site,
                &project.args(&[TESTS_ARGS, &["--", "--list"]].concat()),
            )
            .await;
        let ignored = self
            .capture_stdout(
                site,
                &project.args(&[TESTS_ARGS, &["--", "--list", "--ignored"]].concat()),
            )
            .await;
        match (listed, ignored) {
            (Ok(listed), Ok(ignored)) => Ok((
                criteria::listed_tests(&listed),
                criteria::listed_tests(&ignored),
            )),
            (Err(error), _) | (_, Err(error)) => {
                Err(format!("the tests could not be listed: {error}"))
            }
        }
    }

    /// Whether `file` in the checkout at `root` declares the public item
    /// `item`, read with the configured reader.
    fn pub_outcome(&self, root: &Path, file: &str, item: &str) -> Outcome {
        let exists = match path_exists(root, file) {
            Ok(exists) => exists,
            Err(reason) => return Outcome::Unchecked(reason),
        };
        if !exists {
            return criteria::pub_outcome(file, item, None);
        }
        let Some(reader) = &self.public_items else {
            return Outcome::Unchecked("no Rust item reader is configured".into());
        };
        // INVARIANT: `path_exists` accepted `file`, so it validates again.
        let path = match validate_workspace_path(Path::new(file)) {
            Ok(relative) => root.join(relative),
            Err(error) => return Outcome::Unchecked(format!("`{file}`: {error}")),
        };
        let source = match fs::metadata(&path) {
            Ok(metadata) if metadata.len() > MAX_MATERIALIZED_FILE_BYTES => {
                return Outcome::Unchecked(format!("`{file}` is too large to read"));
            }
            Ok(_) => match fs::read(&path) {
                Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
                Err(error) => return Outcome::Unchecked(format!("`{file}`: {error}")),
            },
            Err(error) => return Outcome::Unchecked(format!("`{file}`: {error}")),
        };
        match reader.public_items(&source) {
            Some(items) => criteria::pub_outcome(file, item, Some(&items)),
            None => Outcome::Unchecked(format!("`{file}` does not parse")),
        }
    }

    /// The standard output of `cargo <args>` at `site`, in the container
    /// when one is configured; `Err` with the reason when it did not exit
    /// successfully within the site's limit.
    async fn capture_stdout(&self, site: &BuildSite<'_>, args: &[&str]) -> Result<String, String> {
        // WHY never on the host under a microVM: the user chose to keep the
        // change's code off it (I-058 S3).
        if let Some(runner) = &self.firecracker {
            let command: Vec<String> = std::iter::once("cargo".to_owned())
                .chain(args.iter().map(|arg| (*arg).to_owned()))
                .collect();
            let output = runner
                .run(site.root, &command, &[plain_cargo_output()], site.timeout)
                .await?;
            return if output.exit_code == 0 {
                Ok(output.output)
            } else {
                Err(first_lines(&output.output, REPORT_LINES))
            };
        }
        let (succeeded, stdout, stderr) = if let Some(runner) = &self.container {
            let build = Self::container_build(site).map_err(|failure| failure.reason)?;
            let command: Vec<String> = std::iter::once("cargo".to_owned())
                .chain(args.iter().map(|arg| (*arg).to_owned()))
                .collect();
            let output = runner
                .run_build(site.root, &command, &build, site.timeout)
                .await
                .map_err(|error| error.to_string())?;
            (output.exit_code == 0, output.stdout, output.stderr)
        } else {
            let mut command = Command::new("cargo");
            command
                .args(args)
                .current_dir(site.root)
                .env("CARGO_TARGET_DIR", &site.target)
                .env(PLAIN_CARGO_OUTPUT.0, PLAIN_CARGO_OUTPUT.1)
                .kill_on_drop(true)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            scrub_secrets(&mut command);
            let output = run_bounded_output(command, site.timeout, MAX_PROCESS_STREAM_BYTES)
                .await
                .map_err(|error| error.to_string())?;
            (output.status.success(), output.stdout, output.stderr)
        };
        if succeeded {
            Ok(String::from_utf8_lossy(&stdout).into_owned())
        } else {
            Err(first_lines(&String::from_utf8_lossy(&stderr), REPORT_LINES))
        }
    }

    /// How a container build at `site` is set up: the slot's target
    /// directory and its fetched dependencies, with no network and no host
    /// variable.
    fn container_build(site: &BuildSite<'_>) -> Result<BuildContainer, ContainerFailure> {
        let Some((slot_root, cargo_home)) = site.slot else {
            return Err(ContainerFailure::new(
                "container validation needs the warm validation slot",
            ));
        };
        let tmp = site.target.join("tmp");
        if let Err(error) = fs::create_dir_all(&tmp).and_then(|()| fs::create_dir_all(cargo_home)) {
            return Err(ContainerFailure::new(format!(
                "container validation: {error}"
            )));
        }
        Ok(BuildContainer {
            mounts: vec![
                ContainerMount {
                    source: site.target.clone(),
                    target: "/target".into(),
                    read_only: false,
                },
                ContainerMount {
                    source: cargo_home.to_path_buf(),
                    target: "/cargo-home".into(),
                    read_only: true,
                },
            ],
            env: vec![
                ("CARGO_HOME".into(), "/cargo-home".into()),
                ("CARGO_TARGET_DIR".into(), "/target".into()),
                ("CARGO_NET_OFFLINE".into(), "true".into()),
                plain_cargo_output(),
                // WHY not /tmp: doctests compile into the temporary
                // directory and run from it, and the sandbox's /tmp is
                // mounted noexec.
                ("TMPDIR".into(), "/target/tmp".into()),
            ],
            user: host_user(slot_root),
        })
    }

    /// Fetch the checkout's dependencies on the host into the slot's own
    /// cargo home, for a container build that has no network.
    ///
    /// WHY from the slot's directory with `--manifest-path`: cargo reads
    /// configuration from its working directory up, so started outside the
    /// checkout it ignores a `.cargo/config.toml` the change wrote, which
    /// could name a program to run. Fetching compiles nothing.
    async fn fetch_dependencies(
        &self,
        site: &BuildSite<'_>,
        project: &CargoProject,
    ) -> Result<(), String> {
        let Some((slot_root, cargo_home)) = site.slot else {
            return Err("container validation needs the warm validation slot".into());
        };
        let mut command = Command::new("cargo");
        command
            .args(["fetch", "--quiet", "--manifest-path"])
            .arg(site.root.join(project.manifest()))
            .current_dir(slot_root)
            .env("CARGO_HOME", cargo_home)
            .env(PLAIN_CARGO_OUTPUT.0, PLAIN_CARGO_OUTPUT.1)
            .kill_on_drop(true)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        scrub_secrets(&mut command);
        let output = run_bounded_output(command, site.timeout, MAX_PROCESS_STREAM_BYTES)
            .await
            .map_err(|error| error.to_string())?;
        if output.status.success() {
            Ok(())
        } else {
            Err(first_lines(
                &String::from_utf8_lossy(&output.stderr),
                REPORT_LINES,
            ))
        }
    }

    fn utf8_validation(&self, workspace: &WorkspaceView) -> ValidationResult {
        for change in workspace.changes() {
            if change.change_type != ChangeType::Delete
                && std::str::from_utf8(&change.new_content).is_err()
            {
                return ValidationResult::failed(
                    "UTF-8",
                    true,
                    format!("{} is not valid UTF-8 text", change.path),
                );
            }
        }
        ValidationResult::passed("UTF-8", true)
    }

    fn source_policy_validation(&self, workspace: &WorkspaceView) -> ValidationResult {
        // WHY no `std::process::Command` (I-083 F32, the user's choice of
        // 2026-12-02): a tool may run commands; processes are confined by
        // the sandbox and the task's grants, not by this text match.
        let forbidden = ["unsafe {", "OPENAI_API_KEY", "ANTHROPIC_API_KEY"];
        for change in workspace.changes() {
            if change.change_type == ChangeType::Delete {
                continue;
            }
            let content = String::from_utf8_lossy(&change.new_content);
            for pattern in forbidden {
                if content.contains(pattern) {
                    return ValidationResult::failed(
                        "SourcePolicy",
                        true,
                        format!("{} contains forbidden pattern '{pattern}'", change.path),
                    );
                }
            }
        }
        ValidationResult::passed("SourcePolicy", true)
    }

    fn semantic_validation(&self, task: &Task, workspace: &WorkspaceView) -> ValidationResult {
        for change in workspace.changes() {
            let path = PathBuf::from(&change.path);
            if !task.can_write_path(&path) {
                return ValidationResult::failed(
                    "Semantic",
                    true,
                    format!("out-of-scope write attempted: {}", change.path),
                );
            }
        }
        ValidationResult::passed("Semantic", true)
    }

    fn unavailable_result(&self, name: &str, hard: bool) -> ValidationResult {
        if hard {
            ValidationResult::failed(
                name,
                true,
                "required cargo executable is not available on PATH",
            )
        } else {
            ValidationResult::skipped(
                name,
                false,
                "optional check skipped because cargo is not available on PATH",
            )
        }
    }

    fn disabled_result(&self, name: &str, hard: bool) -> ValidationResult {
        ValidationResult::skipped(name, hard, "check disabled by validation configuration")
    }

    /// Whether the project as it is, without the change, fails
    /// `cargo clippy -- -D warnings`: then that is not the project's bar.
    ///
    /// WHY (I-083 F37, the user's choice of 2026-12-03): live, a crate an
    /// earlier task of the same turn created already had warnings, and a
    /// compiling 148-line change to it was rejected for one style lint; its
    /// retry started from the base and brought back fixed compile errors.
    /// Run only after Lint failed, so a clean change costs nothing more.
    async fn base_denies_warnings(
        &self,
        site: &BuildSite<'_>,
        project: &CargoProject,
        change_root: &Path,
        task: &Task,
    ) -> Result<bool, SystemError> {
        let args = project.args(LINT_ARGS);
        let Some((result, _)) = self
            .run_on_base(site, project, change_root, task, "Lint", &args)
            .await?
        else {
            return Ok(false);
        };
        Ok(result.is_failed() && !result.timed_out())
    }

    /// Run `args` as the check `name` on the project as it was, without
    /// the change: in the warm slot's checkout, given the base and then the
    /// change again, or in a fresh checkout of the base. `None` when the
    /// base has no manifest for `project` (the change creates the project).
    async fn run_on_base(
        &self,
        site: &BuildSite<'_>,
        project: &CargoProject,
        change_root: &Path,
        task: &Task,
        name: &str,
        args: &[&str],
    ) -> Result<Option<(ValidationResult, Option<CapturedOutput>)>, SystemError> {
        let empty = WorkspaceView::try_new(Vec::new())
            .map_err(|error| SystemError::Internal(format!("empty workspace: {error}")))?;
        let base = self.materialize(&empty).await?;
        if !base.root().join(project.manifest()).is_file() {
            return Ok(None);
        }
        let outcome = match site.slot {
            // INVARIANT: the slot's checkout holds the change again before
            // any later check builds it.
            Some(_) => {
                mirror_into(base.root(), site.root).await?;
                let outcome = self
                    .run_check_capturing(site, name, "cargo", args, false, REPORT_LINES)
                    .await;
                mirror_into(change_root, site.root).await?;
                outcome
            }
            None => {
                let base_site = BuildSite {
                    root: base.root(),
                    target: base.root().join("target"),
                    timeout: site.timeout,
                    resumable: false,
                    slot: None,
                    grant: self.grant_of(task),
                };
                self.run_check_capturing(&base_site, name, "cargo", args, false, REPORT_LINES)
                    .await
            }
        };
        Ok(Some(outcome))
    }

    /// `Tests`' `result` judged by what the change broke (I-085 S2), with
    /// the paths of the tests that failed, which a `test:` criterion must
    /// not count as met.
    ///
    /// WHY: a test failing outside a task's targets sent every change back
    /// as a soft failure its worker could not fix, until the retries ran
    /// out; this repository's own workspace build has one. When `Tests`
    /// failed and its output names the failed tests by target, the same
    /// command runs on the project without the change, and only the tests
    /// that failed with the change and not without it fail it. Anything
    /// that cannot be compared keeps its verdict. Run only after `Tests`
    /// failed, so a passing suite runs once.
    #[allow(clippy::too_many_arguments)]
    async fn tests_against_base(
        &self,
        site: &BuildSite<'_>,
        project: &CargoProject,
        change_root: &Path,
        task: &Task,
        result: ValidationResult,
        output: Option<CapturedOutput>,
    ) -> Result<(ValidationResult, Vec<String>), SystemError> {
        if !result.is_failed() || result.timed_out() {
            return Ok((result, Vec::new()));
        }
        let Some(with_change) = output
            .as_ref()
            .and_then(|output| TestFailures::parse(&output.stdout, &output.stderr))
        else {
            return Ok((result, Vec::new()));
        };
        let args = project.args(TESTS_ARGS);
        let Some((base_result, base_output)) = self
            .run_on_base(site, project, change_root, task, "Tests", &args)
            .await?
        else {
            return Ok((result, Vec::new()));
        };
        let base = if base_result.status == ValidationStatus::Passed {
            TestFailures::default()
        } else {
            match base_output
                .as_ref()
                .filter(|_| !base_result.timed_out())
                .and_then(|output| TestFailures::parse(&output.stdout, &output.stderr))
            {
                Some(base) => base,
                None => return Ok((result, Vec::new())),
            }
        };
        let (new, old) = with_change.split_by(&base);
        if old.is_empty() {
            // Every failure is the change's: the verdict and message as before.
            return Ok((result, Vec::new()));
        }
        let failing = with_change.names();
        if new.is_empty() {
            let mut passed = ValidationResult::passed("Tests", false);
            passed.run = result.run;
            passed.message = Some(format!(
                "already failing without this change, so they do not fail it: {}",
                old.listing()
            ));
            return Ok((passed, failing));
        }
        let mut lines = vec![format!("failed with this change: {}", new.listing())];
        lines.extend(new.printed(REPORT_LINES));
        lines.push(format!("already failing without it: {}", old.listing()));
        let mut failed = result;
        failed.message = Some(lines.join("\n"));
        Ok((failed, failing))
    }

    /// Where checks of the checkout at `materialized` build, with `grant`
    /// for their commands: the warm slot, its checkout mirrored from
    /// `materialized` and its lock returned for the caller to hold until it
    /// is done, or `materialized` itself. Time waiting for the lock is
    /// marked on `waits`.
    async fn build_site<'a>(
        &'a self,
        materialized: &'a Path,
        grant: Option<String>,
        waits: &WaitClock,
    ) -> Result<(BuildSite<'a>, Option<tokio::sync::MutexGuard<'a, bool>>), SystemError> {
        let Some(slot) = &self.slot else {
            let site = BuildSite {
                root: materialized,
                target: materialized.join("target"),
                timeout: self.config.timeout,
                resumable: false,
                slot: None,
                grant,
            };
            return Ok((site, None));
        };
        let guard = {
            let _waiting = waits.waiting();
            slot.built.lock().await
        };
        mirror_into(materialized, &slot.checkout).await?;
        let timeout = if *guard {
            self.config.timeout
        } else {
            self.config.cold_timeout
        };
        touch_last_used(&slot.checkout);
        let site = BuildSite {
            root: &slot.checkout,
            target: slot.target.clone(),
            timeout,
            resumable: true,
            slot: Some((&slot.root, &slot.cargo_home)),
            grant,
        };
        Ok((site, Some(guard)))
    }

    async fn materialize(
        &self,
        workspace: &WorkspaceView,
    ) -> Result<MaterializedWorkspace, SystemError> {
        let base = self.repo_path.clone();
        let workspace = workspace.clone();
        tokio::task::spawn_blocking(move || MaterializedWorkspace::create(&base, &workspace))
            .await
            .map_err(|error| {
                SystemError::Internal(format!("workspace materialization task failed: {error}"))
            })?
    }
}

#[async_trait]
impl ValidationPipeline for CommandValidationPipeline {
    async fn validate(
        &self,
        workspace: &WorkspaceView,
        task: &Task,
        waits: &WaitClock,
    ) -> Result<ValidationReport, SystemError> {
        let materialized = self.materialize(workspace).await?;
        // WHY Phase-1 generalization: non-Rust work (notes, reports, data)
        // has no Cargo project. Cargo checks skip instead of failing; content
        // checks still run so the change is validated.
        let project = CargoProject::of(materialized.root(), workspace.changes());
        let is_rust = !matches!(project, CargoProject::None(_));
        let not_rust = match project {
            CargoProject::None(reason) => reason,
            _ => "",
        };

        // INVARIANT: the slot's lock is held until the hashes are taken, so
        // no other validation changes the checkout these checks build.
        let (site, built) = self
            .build_site(materialized.root(), self.grant_of(task), waits)
            .await?;

        // WHY before any cargo check: the container has no network, so a
        // dependency it lacks fails every build for a reason that is not
        // the code.
        let fetch_failure = if self.container.is_some()
            && is_rust
            && self.cargo_available
            && (self.config.run_typecheck || self.config.run_lint || self.config.run_tests)
        {
            self.fetch_dependencies(&site, &project).await.err()
        } else {
            None
        };
        let unfetched = |name: &str, hard: bool| {
            let reason = fetch_failure.as_deref().unwrap_or_default();
            if hard {
                ValidationResult::failed(
                    name,
                    true,
                    format!("dependencies could not be fetched: {reason}"),
                )
            } else {
                ValidationResult::skipped(name, false, "not run: dependencies could not be fetched")
            }
        };

        let mut results = Vec::new();
        results.push(if self.config.run_ast {
            self.utf8_validation(workspace)
        } else {
            self.disabled_result("UTF-8", true)
        });
        results.push(if self.config.run_typecheck {
            if !is_rust {
                ValidationResult::skipped("TypeCheck", false, not_rust)
            } else if fetch_failure.is_some() {
                unfetched("TypeCheck", true)
            } else if self.cargo_available {
                let checked = self
                    .run_check(
                        &site,
                        "TypeCheck",
                        "cargo",
                        &project.args(TYPECHECK_ARGS),
                        true,
                    )
                    .await;
                with_undeclared_modules(checked, site.root, workspace.changes())
            } else {
                self.unavailable_result("TypeCheck", true)
            }
        } else {
            self.disabled_result("TypeCheck", true)
        });
        results.push(if self.config.run_lint {
            if !is_rust {
                ValidationResult::skipped("Lint", false, not_rust)
            } else if fetch_failure.is_some() {
                unfetched("Lint", false)
            } else if self.cargo_available {
                let args = lint_args(workspace.changes(), &project);
                let result = self
                    .run_check(&site, "Lint", "cargo", &project.args(args), false)
                    .await;
                if result.is_failed()
                    && !result.timed_out()
                    && args == LINT_ARGS
                    && self
                        .base_denies_warnings(&site, &project, materialized.root(), task)
                        .await?
                {
                    let mut lenient = self
                        .run_check(
                            &site,
                            "Lint",
                            "cargo",
                            &project.args(NEW_PROJECT_LINT_ARGS),
                            false,
                        )
                        .await;
                    let note = "the project already fails `cargo clippy -- -D warnings` \
                                without this change, so its warnings do not fail it";
                    lenient.message = Some(match lenient.message.take() {
                        Some(message) => format!("{note}\n{message}"),
                        None => note.to_owned(),
                    });
                    lenient
                } else {
                    result
                }
            } else {
                self.unavailable_result("Lint", false)
            }
        } else {
            self.disabled_result("Lint", false)
        });
        results.push(if self.config.run_source_policy {
            self.source_policy_validation(workspace)
        } else {
            self.disabled_result("SourcePolicy", true)
        });
        let mut failing_tests = Vec::new();
        results.push(if self.config.run_tests {
            if !is_rust {
                ValidationResult::skipped("Tests", false, not_rust)
            } else if fetch_failure.is_some() {
                unfetched("Tests", false)
            } else if self.cargo_available {
                let (result, output) = self
                    .run_check_capturing(
                        &site,
                        "Tests",
                        "cargo",
                        &project.args(TESTS_ARGS),
                        false,
                        REPORT_LINES,
                    )
                    .await;
                let (result, failing) = self
                    .tests_against_base(&site, &project, materialized.root(), task, result, output)
                    .await?;
                failing_tests = failing;
                result
            } else {
                self.unavailable_result("Tests", false)
            }
        } else {
            self.disabled_result("Tests", false)
        });
        results.push(if self.config.run_semantic {
            self.semantic_validation(task, workspace)
        } else {
            self.disabled_result("Semantic", true)
        });
        let checkable = criteria::checkable(&task.brief.acceptance_criteria);
        if !checkable.is_empty() {
            let tests = results.iter().find(|result| result.check_name == "Tests");
            let tests = tests.map(|result| result.status);
            let outcomes = self
                .criteria_outcomes(&site, &project, &checkable, tests, &failing_tests)
                .await;
            results.extend(criteria::check(&outcomes));
        }

        let validated_hashes = hashes_in(site.root, workspace)?;
        if let Some(mut built) = built
            && results
                .iter()
                .any(|result| result.run.as_ref().is_some_and(|run| !run.timed_out))
        {
            // WHY any finished command: it built every dependency it needed,
            // so later builds here are incremental and get the normal limit.
            *built = true;
        }
        Ok(ValidationReport {
            results,
            validated_hashes,
        })
    }
}

#[async_trait]
impl ProjectCheck for CommandValidationPipeline {
    /// WHY validation's own commands and slot: the answer is what a
    /// delegated change's checks would meet, and each reuses the other's
    /// build. WHY no baseline runs: with no change, the project without it
    /// is the project itself.
    async fn check_project(
        &self,
        staged: &WorkspaceView,
        directory: Option<&str>,
    ) -> Result<ProjectChecks, SystemError> {
        let enabled = project_checks_enabled(&self.config);
        let unrun = |manifest: Option<String>, result: &dyn Fn(&str, bool) -> ValidationResult| {
            unrun_project_checks(&enabled, manifest, result)
        };
        let materialized = self.materialize(staged).await?;
        let project = match project_to_check(materialized.root(), staged, directory) {
            Ok(project) => project,
            Err(reason) => {
                return Ok(unrun(None, &|name, hard| {
                    ValidationResult::skipped(name, hard, reason.clone())
                }));
            }
        };
        let manifest = Some(project.manifest().to_owned());
        if !self.cargo_available {
            return Ok(unrun(manifest, &|name, hard| {
                self.unavailable_result(name, hard)
            }));
        }
        // WHY no grant: a grant is a task's, and this runs for none.
        let (site, built) = self
            .build_site(materialized.root(), None, &WaitClock::default())
            .await?;
        if self.container.is_some()
            && !enabled.is_empty()
            && let Err(reason) = self.fetch_dependencies(&site, &project).await
        {
            return Ok(unrun(manifest, &|name, _| {
                ValidationResult::failed(
                    name,
                    false,
                    format!("dependencies could not be fetched: {reason}"),
                )
            }));
        }
        let mut checks = Vec::new();
        for (name, hard, args) in &enabled {
            let args = project.args(args);
            let (mut result, _) = self
                .run_check_capturing(&site, name, "cargo", &args, *hard, CHANGE_CHECK_LINES)
                .await;
            if let Some(run) = result.run.clone().filter(|run| run.timed_out) {
                // WHY reworded: the limit's message speaks of a change.
                result = ValidationResult::skipped(
                    *name,
                    *hard,
                    "did not finish within its time limit, so it says nothing about the project",
                )
                .with_run(run);
            }
            checks.push(ProjectCheckRun {
                command: Some(format!("cargo {}", args.join(" "))),
                result,
            });
        }
        if let Some(mut built) = built
            && checks
                .iter()
                .any(|check| check.result.run.as_ref().is_some_and(|run| !run.timed_out))
        {
            *built = true;
        }
        Ok(ProjectChecks { manifest, checks })
    }
}

/// The project checks `config` enables: each one's name, whether it is
/// hard, and its cargo arguments at a project's root.
fn project_checks_enabled(
    config: &ValidationConfig,
) -> Vec<(&'static str, bool, &'static [&'static str])> {
    [
        (config.run_typecheck, "TypeCheck", true, TYPECHECK_ARGS),
        (config.run_lint, "Lint", false, LINT_ARGS),
        (config.run_tests, "Tests", false, TESTS_ARGS),
    ]
    .into_iter()
    .filter(|(enabled, ..)| *enabled)
    .map(|(_, name, hard, args)| (name, hard, args))
    .collect()
}

/// Each of `enabled` with `result` and no command, for checks that ran none.
fn unrun_project_checks(
    enabled: &[(&'static str, bool, &'static [&'static str])],
    manifest: Option<String>,
    result: &dyn Fn(&str, bool) -> ValidationResult,
) -> ProjectChecks {
    ProjectChecks {
        manifest,
        checks: enabled
            .iter()
            .map(|(name, hard, _)| ProjectCheckRun {
                command: None,
                result: result(name, *hard),
            })
            .collect(),
    }
}

/// [`ProjectCheck`] where a chat turn's `bash` runs (ADR-0025 Decision 5):
/// each enabled check through the turn's executor, in the project with its
/// own build output on the host, or in the container under `oci`.
///
/// WHY not the warm slot: a turn in place has no staged writes for a copy
/// to apply, and the project's own build output is warm after the model's
/// own `cargo test`; the slot serves only `run_coding_task`'s validation.
pub struct InPlaceProjectCheck {
    config: ValidationConfig,
    executor: Arc<WorkspaceExecutor>,
    root: PathBuf,
}

impl InPlaceProjectCheck {
    /// Run `config`'s enabled checks through `executor`, whose commands run
    /// in `root`.
    pub fn new(config: ValidationConfig, executor: Arc<WorkspaceExecutor>, root: PathBuf) -> Self {
        Self {
            config,
            executor,
            root,
        }
    }
}

#[async_trait]
impl ProjectCheck for InPlaceProjectCheck {
    async fn check_project(
        &self,
        staged: &WorkspaceView,
        directory: Option<&str>,
    ) -> Result<ProjectChecks, SystemError> {
        let enabled = project_checks_enabled(&self.config);
        let project = match project_to_check(&self.root, staged, directory) {
            Ok(project) => project,
            Err(reason) => {
                return Ok(unrun_project_checks(&enabled, None, &|name, hard| {
                    ValidationResult::skipped(name, hard, reason.clone())
                }));
            }
        };
        // WHY the cold limit: the project's own build output may be cold or
        // absent, and only a build that ran tells.
        let timeout = self.config.cold_timeout.max(self.config.timeout);
        let mut checks = Vec::new();
        for (name, hard, args) in &enabled {
            let args: Vec<String> = project.args(args).into_iter().map(str::to_owned).collect();
            let command = format!("cargo {}", args.join(" "));
            let started = std::time::Instant::now();
            let ran = self
                .executor
                .execute_with_staging(
                    Invocation::Check {
                        program: "cargo".into(),
                        args,
                    },
                    None,
                    timeout,
                    None,
                    None,
                )
                .await;
            let elapsed = started.elapsed();
            let result = match ran {
                Ok(executed) if executed.output.exit_code == 0 => {
                    ValidationResult::passed(*name, *hard).with_run(CheckRun::new(elapsed, false))
                }
                Ok(executed) => ValidationResult::failed(
                    *name,
                    *hard,
                    failure_message(
                        &String::from_utf8_lossy(&executed.output.stderr),
                        &String::from_utf8_lossy(&executed.output.stdout),
                        CHANGE_CHECK_LINES,
                    ),
                )
                .with_run(CheckRun::new(elapsed, false)),
                // WHY from the time it took: the executor reports a run it
                // stopped as text, and a run stopped at its limit lasted it.
                Err(_) if elapsed >= timeout => ValidationResult::skipped(
                    *name,
                    *hard,
                    "did not finish within its time limit, so it says nothing about the project",
                )
                .with_run(CheckRun::new(elapsed, true)),
                Err(error) => {
                    ValidationResult::skipped(*name, *hard, format!("could not run: {error}"))
                }
            };
            checks.push(ProjectCheckRun {
                command: Some(command),
                result,
            });
        }
        Ok(ProjectChecks {
            manifest: Some(project.manifest().to_owned()),
            checks,
        })
    }
}

/// The Cargo project a project check builds in the checkout at `root`, or
/// why there is none: the root's, else the crate `directory` names, else
/// the one `staged` changes are in.
fn project_to_check(
    root: &Path,
    staged: &WorkspaceView,
    directory: Option<&str>,
) -> Result<CargoProject, String> {
    if root.join("Cargo.toml").is_file() {
        return Ok(CargoProject::Root);
    }
    if let Some(directory) = directory {
        let directory = directory.trim_end_matches('/');
        // WHY components: the name comes from a model; the checkout holds no
        // links (materialization refuses them), so a plain relative path
        // stays inside it.
        let inside = !directory.is_empty()
            && Path::new(directory)
                .components()
                .all(|component| matches!(component, Component::Normal(_)));
        if !inside {
            return Err(format!(
                "`{directory}` is not a directory inside the project"
            ));
        }
        let manifest = format!("{directory}/Cargo.toml");
        if root.join(&manifest).is_file() {
            return Ok(CargoProject::Nested(manifest));
        }
        return Err(format!(
            "`{directory}` has no Cargo.toml; {}",
            crates_hint(root)
        ));
    }
    match CargoProject::of(root, staged.changes()) {
        CargoProject::None(_) => Err(format!(
            "the project root has no Cargo.toml; {}",
            crates_hint(root)
        )),
        project => Ok(project),
    }
}

/// Where the crates below `root` are, for a check that found none to build.
fn crates_hint(root: &Path) -> String {
    const LISTED: usize = 10;
    let found = crates_below(root);
    if found.is_empty() {
        return "no directory up to two levels below it has one either: not a Rust project".into();
    }
    let mut listed = found
        .iter()
        .take(LISTED)
        .map(|directory| format!("`{directory}`"))
        .collect::<Vec<_>>()
        .join(", ");
    if found.len() > LISTED {
        listed.push_str(&format!(" and {} more", found.len() - LISTED));
    }
    format!("crates below it: {listed}; check one by naming its directory")
}

/// The directories up to two levels below `root` that hold a `Cargo.toml`,
/// sorted; a crate's own subdirectories are not searched.
fn crates_below(root: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut level = vec![PathBuf::new()];
    for _ in 0..2 {
        let mut next = Vec::new();
        for relative in level {
            let Ok(entries) = fs::read_dir(root.join(&relative)) else {
                continue;
            };
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with('.')
                    || name == "target"
                    || !entry.file_type().is_ok_and(|kind| kind.is_dir())
                {
                    continue;
                }
                let child = relative.join(&name);
                if root.join(&child).join("Cargo.toml").is_file() {
                    found.push(child.to_string_lossy().replace('\\', "/"));
                } else {
                    next.push(child);
                }
            }
        }
        level = next;
    }
    found.sort();
    found
}

#[async_trait]
impl ChangeCheck for CommandValidationPipeline {
    /// WHY the content checks first: validation builds before it checks
    /// source policy and scope; an agent's own check builds nothing the
    /// commit would refuse anyway.
    async fn check_change(
        &self,
        workspace: &WorkspaceView,
        task: &Task,
    ) -> Result<ValidationResult, SystemError> {
        const NAME: &str = "TypeCheck";
        for refusal in [
            self.utf8_validation(workspace),
            self.source_policy_validation(workspace),
            self.semantic_validation(task, workspace),
        ] {
            if refusal.is_failed() {
                return Ok(refusal);
            }
        }
        let Some(slot) = self.slot.as_ref().filter(|_| self.cargo_available) else {
            return Ok(ValidationResult::skipped(
                NAME,
                true,
                "no warm build slot with cargo; validation checks the change when you finish",
            ));
        };
        let materialized = self.materialize(workspace).await?;
        let project = CargoProject::of(materialized.root(), workspace.changes());
        if let CargoProject::None(reason) = project {
            return Ok(ValidationResult::skipped(NAME, true, reason));
        }
        let Ok(mut built) = tokio::time::timeout(slot.check_wait, slot.built.lock()).await else {
            return Ok(ValidationResult::skipped(
                NAME,
                true,
                "the build slot stayed busy; validation checks the change when you finish",
            ));
        };
        mirror_into(materialized.root(), &slot.checkout).await?;
        touch_last_used(&slot.checkout);
        // WHY the normal limit even for a first build and no resume: the
        // agent's deadline pays for this wait, and validation still runs.
        let site = BuildSite {
            root: &slot.checkout,
            target: slot.target.clone(),
            timeout: self.config.timeout,
            resumable: false,
            slot: Some((&slot.root, &slot.cargo_home)),
            grant: self.grant_of(task),
        };
        // WHY `--workspace`: the check `TypeCheck` will run (I-085 S1).
        const CHECK_ARGS: &[&str] = &["check", "--workspace", "--quiet", "--message-format=short"];
        let args = project.args(CHECK_ARGS);
        let result = match &self.container {
            None => {
                self.run_command(&site, NAME, "cargo", &args, true, CHANGE_CHECK_LINES)
                    .await
            }
            Some(runner) => {
                // WHY a failed fetch is an answer: the change's manifest
                // names what cannot be fetched, which the agent can fix.
                if let Err(reason) = self.fetch_dependencies(&site, &project).await {
                    return Ok(ValidationResult::failed(
                        NAME,
                        true,
                        format!("dependencies could not be fetched: {reason}"),
                    ));
                }
                match self
                    .run_in_container(
                        runner,
                        &site,
                        NAME,
                        "cargo",
                        &args,
                        true,
                        CHANGE_CHECK_LINES,
                    )
                    .await
                {
                    Ok((result, _)) => result,
                    // WHY no verdict, not a failure: the check is a hint
                    // and the container, not the change, failed; validation
                    // still checks the change.
                    Err(failure) => {
                        return Ok(ValidationResult::skipped(
                            NAME,
                            true,
                            format!(
                                "{}; validation checks the change when you finish",
                                failure.reason
                            ),
                        ));
                    }
                }
            }
        };
        let Some(run) = result.run.clone() else {
            return Ok(result);
        };
        if run.timed_out {
            return Ok(ValidationResult::skipped(
                NAME,
                true,
                format!(
                    "did not finish within {}s; validation checks the change when you finish",
                    site.timeout.as_secs()
                ),
            )
            .with_run(run));
        }
        // WHY even when it failed: a finished build compiled every
        // dependency, as for validation's own checks.
        *built = true;
        Ok(result)
    }
}

/// A container that could not run a check: nothing was learned about the
/// change.
struct ContainerFailure {
    reason: String,
    run: Option<CheckRun>,
}

impl ContainerFailure {
    fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
            run: None,
        }
    }

    fn into_hard_failure(self, name: &str) -> ValidationResult {
        let result = ValidationResult::failed(name, true, self.reason);
        match self.run {
            Some(run) => result.with_run(run),
            None => result,
        }
    }
}

/// `uid:gid` of the user owning `slot`, the daemon's own, for a container
/// that writes into it; `None` where ids do not apply.
fn host_user(slot: &Path) -> Option<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        fs::metadata(slot)
            .ok()
            .map(|metadata| format!("{}:{}", metadata.uid(), metadata.gid()))
    }
    #[cfg(not(unix))]
    {
        let _ = slot;
        None
    }
}

/// The first `max` lines of `text`.
/// Whether the project path `path` exists in the checkout at `root`;
/// `Err` with the reason when it is no project path or runs through a link.
///
/// WHY links refused: a criterion is the delegating model's text, and a link
/// could point the check at a file outside the project.
fn path_exists(root: &Path, path: &str) -> Result<bool, String> {
    let relative = validate_workspace_path(Path::new(path))
        .map_err(|error| format!("`{path}` is not a project path: {error}"))?;
    let mut current = root.to_path_buf();
    for component in relative.components() {
        current.push(component);
        match fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() || is_reparse_point(&metadata) => {
                return Err(format!("`{path}` runs through a link"));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(format!("`{path}`: {error}")),
        }
    }
    Ok(true)
}

fn first_lines(text: &str, max: usize) -> String {
    text.lines().take(max).collect::<Vec<_>>().join("\n")
}

/// `stderr` without its `warning` diagnostics when it holds an `error` one;
/// a diagnostic runs from a line that starts with `warning` or `error` to
/// the next such line.
///
/// WHY: rustc and cargo print warnings before errors, so the first lines of
/// a failed compile held only a warning, and the retry's feedback, the
/// chat, and the user never saw why it failed (I-083, seen live).
fn without_warnings_when_errors(stderr: &str) -> String {
    let starts = |line: &str, word: &str| {
        line.strip_prefix(word)
            .is_some_and(|rest| rest.starts_with(':') || rest.starts_with('['))
    };
    if !stderr.lines().any(|line| starts(line, "error")) {
        return stderr.to_owned();
    }
    let mut kept = Vec::new();
    let mut in_warning = false;
    for line in stderr.lines() {
        if starts(line, "warning") {
            in_warning = true;
        } else if starts(line, "error") {
            in_warning = false;
        }
        if !in_warning {
            kept.push(line);
        }
    }
    kept.join("\n")
}

/// A failed command's message: its stderr's first `max` lines, else its
/// stdout's; when stdout holds a test harness's `failures:` section, that
/// section's lines (at most `max`) come first.
///
/// WHY: `cargo test` prints which test failed and its assertion to stdout
/// and only `error: test failed, to rerun pass --lib` to stderr, so the
/// retry's feedback and the project memory lost both.
fn failure_message(stderr: &str, stdout: &str, max: usize) -> String {
    let base = if stderr.trim().is_empty() {
        first_lines(stdout, max)
    } else {
        first_lines(&without_warnings_when_errors(stderr), max)
    };
    let failures: Vec<&str> = stdout
        .lines()
        .skip_while(|line| line.trim() != "failures:")
        .skip(1)
        .take_while(|line| line.trim() != "failures:")
        .filter(|line| !line.trim().is_empty() && !line.starts_with("note: run with"))
        .take(max)
        .collect();
    if failures.is_empty() || stderr.trim().is_empty() {
        return base;
    }
    format!("{}\n{base}", failures.join("\n"))
}

/// The environment of a project check on the host: no credentials
/// ([`scrub_secrets`]), and cargo's color off.
pub(crate) fn check_env(command: &mut Command) {
    scrub_secrets(command);
    command.env(PLAIN_CARGO_OUTPUT.0, PLAIN_CARGO_OUTPUT.1);
}

/// Keep credentials out of checks that run code the agent wrote: a build
/// script can print any variable it reads into the output the agent sees.
fn scrub_secrets(command: &mut Command) {
    for (name, _) in std::env::vars_os() {
        if name.to_str().is_some_and(is_secret_env_name) {
            command.env_remove(name);
        }
    }
}

/// Whether a variable named `name` likely holds a credential.
///
/// WHY cargo's registry tokens are kept: cargo needs them to fetch from a
/// private registry, and a check without them fails for a reason that has
/// nothing to do with the change.
fn is_secret_env_name(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    if name.starts_with("CARGO_REGISTRY_") || name.starts_with("CARGO_REGISTRIES_") {
        return false;
    }
    ["SECRET", "PASSWORD", "TOKEN", "API_KEY", "CREDENTIAL"]
        .iter()
        .any(|marker| name.contains(marker))
        || name.ends_with("_KEY")
}

/// Make `destination` hold exactly the files of `source`: write the ones
/// whose bytes differ, delete the ones `source` lacks, and leave the rest
/// untouched so cargo's freshness checks still see them as unchanged.
async fn mirror_into(source: &Path, destination: &Path) -> Result<(), SystemError> {
    let (source, destination) = (source.to_path_buf(), destination.to_path_buf());
    tokio::task::spawn_blocking(move || mirror_tree(&source, &destination))
        .await
        .map_err(|error| SystemError::Internal(format!("validation slot sync failed: {error}")))?
}

fn mirror_tree(source: &Path, destination: &Path) -> Result<(), SystemError> {
    let io = |what: &str, path: &Path, error: std::io::Error| {
        SystemError::Internal(format!(
            "validation slot: {what} {}: {error}",
            path.display()
        ))
    };
    let mut wanted = std::collections::HashSet::new();
    let mut pending = vec![source.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(&directory).map_err(|e| io("reading", &directory, e))? {
            let entry = entry.map_err(|e| io("reading", &directory, e))?;
            let path = entry.path();
            let relative = path
                .strip_prefix(source)
                .map_err(|error| SystemError::Internal(error.to_string()))?
                .to_path_buf();
            let kind = entry.file_type().map_err(|e| io("inspecting", &path, e))?;
            if kind.is_dir() {
                pending.push(path);
                continue;
            }
            let bytes = fs::read(&path).map_err(|e| io("reading", &path, e))?;
            let target = destination.join(&relative);
            if fs::read(&target).ok().as_deref() != Some(bytes.as_slice()) {
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent).map_err(|e| io("creating", parent, e))?;
                }
                fs::write(&target, &bytes).map_err(|e| io("writing", &target, e))?;
            }
            wanted.insert(relative);
        }
    }
    remove_unwanted(destination, destination, &wanted)
}

/// Delete every file under `directory` not in `wanted`, and directories
/// left empty. WHY: cargo discovers `tests/*.rs` and modules by location, so
/// a file the change deleted must not linger.
fn remove_unwanted(
    root: &Path,
    directory: &Path,
    wanted: &std::collections::HashSet<PathBuf>,
) -> Result<(), SystemError> {
    let io = |what: &str, path: &Path, error: std::io::Error| {
        SystemError::Internal(format!(
            "validation slot: {what} {}: {error}",
            path.display()
        ))
    };
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(io("reading", directory, error)),
    };
    for entry in entries {
        let entry = entry.map_err(|e| io("reading", directory, e))?;
        let path = entry.path();
        let kind = entry.file_type().map_err(|e| io("inspecting", &path, e))?;
        if kind.is_dir() {
            remove_unwanted(root, &path, wanted)?;
            if fs::read_dir(&path)
                .map_err(|e| io("reading", &path, e))?
                .next()
                .is_none()
            {
                fs::remove_dir(&path).map_err(|e| io("removing", &path, e))?;
            }
            continue;
        }
        let relative = path
            .strip_prefix(root)
            .map_err(|error| SystemError::Internal(error.to_string()))?;
        if !wanted.contains(relative) {
            fs::remove_file(&path).map_err(|e| io("removing", &path, e))?;
        }
    }
    Ok(())
}

/// The file in a slot whose timestamp says when it was last used.
const LAST_USED_FILE: &str = "last-used";

/// Mark the slot holding `checkout` as used now.
fn touch_last_used(checkout: &Path) {
    let Some(slot) = checkout.parent() else {
        return;
    };
    // WHY only logged: the mark feeds eviction alone; a slot without it is
    // evicted as idle, which costs a cold build, never a wrong verdict.
    if let Err(error) = fs::write(slot.join(LAST_USED_FILE), b"") {
        tracing::warn!(slot = %slot.display(), %error, "could not mark the validation slot used");
    }
}

/// Delete the validation slots under `runtime_root` (`~/.koteli/runtime`)
/// not used for `idle`, and return them. A slot is
/// `<project-hash>/validation/slot-<n>`; one whose `last-used` mark is
/// missing counts as idle.
pub fn evict_idle_slots(runtime_root: &Path, idle: Duration) -> Vec<PathBuf> {
    let mut evicted = Vec::new();
    let Ok(projects) = fs::read_dir(runtime_root) else {
        return evicted;
    };
    for project in projects.flatten() {
        let Ok(slots) = fs::read_dir(project.path().join("validation")) else {
            continue;
        };
        for slot in slots.flatten() {
            let path = slot.path();
            if !slot.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            let used = fs::metadata(path.join(LAST_USED_FILE))
                .and_then(|metadata| metadata.modified())
                .ok();
            // WHY a mark from the future is recent: a skewed clock must
            // not delete a slot another daemon may be using.
            let is_idle = match used {
                None => true,
                Some(used) => used.elapsed().is_ok_and(|age| age > idle),
            };
            if !is_idle {
                continue;
            }
            match fs::remove_dir_all(&path) {
                Ok(()) => evicted.push(path),
                Err(error) => {
                    tracing::warn!(slot = %path.display(), %error, "could not evict a validation slot");
                }
            }
        }
    }
    evicted
}

/// The content hash of each path `workspace` changes, as `root` holds it.
fn hashes_in(
    root: &Path,
    workspace: &WorkspaceView,
) -> Result<BTreeMap<PathBuf, Option<String>>, SystemError> {
    let mut hashes = BTreeMap::new();
    for path in workspace.expected_hashes().keys() {
        let materialized_path = root.join(path);
        let hash = if materialized_path.exists() {
            let content = fs::read(&materialized_path).map_err(|error| {
                SystemError::Internal(format!(
                    "failed to hash validated file {}: {error}",
                    materialized_path.display()
                ))
            })?;
            Some(content_hash(&content))
        } else {
            None
        };
        hashes.insert(path.clone(), hash);
    }
    Ok(hashes)
}

struct MaterializedWorkspace {
    _directory: TempDir,
    root: PathBuf,
}

impl MaterializedWorkspace {
    fn create(base: &Path, workspace: &WorkspaceView) -> Result<Self, SystemError> {
        let canonical_base = base.canonicalize().map_err(|error| {
            SystemError::Internal(format!(
                "failed to canonicalize repository root {}: {error}",
                base.display()
            ))
        })?;
        let directory = tempfile::Builder::new()
            .prefix("koteli-validation-")
            .tempdir()
            .map_err(|error| {
                SystemError::Internal(format!("failed to create validation workspace: {error}"))
            })?;
        let root = directory.path().join("workspace");
        fs::create_dir(&root).map_err(|error| {
            SystemError::Internal(format!("failed to create validation root: {error}"))
        })?;
        copy_repository_tree(&canonical_base, &canonical_base, &root)?;
        apply_workspace_changes(&root, workspace)?;
        Ok(Self {
            _directory: directory,
            root,
        })
    }

    fn root(&self) -> &Path {
        &self.root
    }
}

fn copy_repository_tree(
    base: &Path,
    current: &Path,
    destination: &Path,
) -> Result<(), SystemError> {
    for entry in fs::read_dir(current).map_err(|error| {
        SystemError::Internal(format!("failed to read {}: {error}", current.display()))
    })? {
        let entry = entry.map_err(|error| {
            SystemError::Internal(format!("failed to read repository entry: {error}"))
        })?;
        let source = entry.path();
        let relative = source.strip_prefix(base).map_err(|error| {
            SystemError::Internal(format!(
                "failed to derive repository-relative path: {error}"
            ))
        })?;
        if should_skip_materialized_path(relative) {
            continue;
        }
        let metadata = fs::symlink_metadata(&source).map_err(|error| {
            SystemError::Internal(format!("failed to inspect {}: {error}", source.display()))
        })?;
        if metadata.file_type().is_symlink() || is_reparse_point(&metadata) {
            return Err(SystemError::Internal(format!(
                "validation workspace refuses symbolic link or reparse point {}",
                source.display()
            )));
        }

        let target = destination.join(entry.file_name());
        if metadata.is_dir() {
            fs::create_dir(&target).map_err(|error| {
                SystemError::Internal(format!("failed to create {}: {error}", target.display()))
            })?;
            copy_repository_tree(base, &source, &target)?;
        } else if metadata.is_file() {
            if metadata.len() > MAX_MATERIALIZED_FILE_BYTES {
                return Err(SystemError::Internal(format!(
                    "repository file {} exceeds materialization limit of {} bytes",
                    source.display(),
                    MAX_MATERIALIZED_FILE_BYTES
                )));
            }
            fs::copy(&source, &target).map_err(|error| {
                SystemError::Internal(format!(
                    "failed to copy {} to {}: {error}",
                    source.display(),
                    target.display()
                ))
            })?;
        }
    }
    Ok(())
}

fn should_skip_materialized_path(relative: &Path) -> bool {
    relative.starts_with(".git")
        || relative.starts_with("target")
        || is_reserved_repository_path(relative)
}

fn apply_workspace_changes(root: &Path, workspace: &WorkspaceView) -> Result<(), SystemError> {
    for change in workspace.changes() {
        let destination = root.join(&change.path);
        match change.change_type {
            ChangeType::Create => {
                if destination.exists() {
                    return Err(SystemError::Internal(format!(
                        "create change targets existing file {}",
                        change.path
                    )));
                }
                write_materialized_file(&destination, &change.new_content)?;
            }
            ChangeType::Modify => {
                if !destination.is_file() {
                    return Err(SystemError::Internal(format!(
                        "modify change targets missing file {}",
                        change.path
                    )));
                }
                verify_original_hash(&destination, change.old_hash.as_deref(), &change.path)?;
                write_materialized_file(&destination, &change.new_content)?;
            }
            ChangeType::Delete => {
                if !destination.is_file() {
                    return Err(SystemError::Internal(format!(
                        "delete change targets missing file {}",
                        change.path
                    )));
                }
                verify_original_hash(&destination, change.old_hash.as_deref(), &change.path)?;
                fs::remove_file(&destination).map_err(|error| {
                    SystemError::Internal(format!(
                        "failed to delete materialized file {}: {error}",
                        destination.display()
                    ))
                })?;
            }
            ChangeType::Rename => unreachable!("workspace view rejects rename changes"),
        }
    }
    Ok(())
}

fn verify_original_hash(
    path: &Path,
    expected: Option<&str>,
    relative: &str,
) -> Result<(), SystemError> {
    let expected = expected.ok_or_else(|| {
        SystemError::Internal(format!(
            "workspace change for {relative} is missing its original content hash"
        ))
    })?;
    let content = fs::read(path).map_err(|error| {
        SystemError::Internal(format!(
            "failed to read original materialized file {}: {error}",
            path.display()
        ))
    })?;
    let actual = content_hash(&content);
    if actual != expected {
        return Err(SystemError::Internal(format!(
            "workspace base hash mismatch for {relative}: expected {expected}, found {actual}"
        )));
    }
    Ok(())
}

fn write_materialized_file(destination: &Path, content: &[u8]) -> Result<(), SystemError> {
    if content.len() as u64 > MAX_MATERIALIZED_FILE_BYTES {
        return Err(SystemError::Internal(format!(
            "workspace file {} exceeds materialization limit of {} bytes",
            destination.display(),
            MAX_MATERIALIZED_FILE_BYTES
        )));
    }
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent).map_err(|error| {
            SystemError::Internal(format!(
                "failed to create materialized directory {}: {error}",
                parent.display()
            ))
        })?;
    }
    fs::write(destination, content).map_err(|error| {
        SystemError::Internal(format!(
            "failed to write materialized file {}: {error}",
            destination.display()
        ))
    })
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    #[tokio::test]
    async fn under_a_microvm_a_check_runs_in_the_guest_not_on_the_host() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let binary = dir.path().join("firecracker");
        let kept_config = dir.path().join("kept-config.json");
        // WHY keep the config: it is the only way the guest gets its
        // environment, so the test reads what the microVM would boot with.
        std::fs::write(
            &binary,
            format!(
                "#!/bin/sh\ncp \"$3\" '{}'\necho KOTELI_OUTPUT_BEGIN\necho 'test add_works failed in the guest'\necho KOTELI_OUTPUT_END\necho KOTELI_EXIT=101\n",
                kept_config.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
        for file in ["vmlinux", "rootfs.ext4", "kvm"] {
            std::fs::write(dir.path().join(file), b"").unwrap();
        }
        let runner = crate::process::firecracker::FirecrackerRunner::detect(
            crate::process::firecracker::FirecrackerSettings {
                binary,
                kernel: dir.path().join("vmlinux"),
                rootfs: dir.path().join("rootfs.ext4"),
                vcpus: 1,
                memory_mib: 256,
            },
            &dir.path().join("kvm"),
        )
        .unwrap();
        let pipeline = super::CommandValidationPipeline::new(
            dir.path().to_path_buf(),
            super::ValidationConfig::default(),
        )
        .with_firecracker(runner);
        let host_marker = dir.path().join("ran-on-host");
        let site = super::BuildSite {
            root: dir.path(),
            target: dir.path().join("target"),
            timeout: std::time::Duration::from_secs(10),
            resumable: false,
            slot: None,
            grant: None,
        };

        let result = pipeline
            .run_command(
                &site,
                "Tests",
                "touch",
                &[host_marker.to_str().unwrap()],
                false,
                20,
            )
            .await;

        assert!(!host_marker.exists(), "nothing ran on the host");
        assert!(result.is_failed());
        assert_eq!(
            result.message.as_deref(),
            Some("test add_works failed in the guest")
        );
        // The guest's cargo writes plain output, as on the host.
        let config: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&kept_config).unwrap()).unwrap();
        let boot_args = config["boot-source"]["boot_args"].as_str().unwrap();
        let hex = boot_args
            .split_whitespace()
            .find_map(|arg| arg.strip_prefix("koteli.env="))
            .unwrap();
        let bytes: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
            .collect();
        let env: Vec<(String, String)> = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            env,
            vec![("CARGO_TERM_COLOR".to_owned(), "never".to_owned())]
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_task_s_commands_hold_its_grant_and_never_show_it() {
        let root = tempfile::tempdir().unwrap();
        let pipeline = super::CommandValidationPipeline::new(
            root.path().to_path_buf(),
            super::ValidationConfig::default(),
        );
        let token = "abc123token";
        let site = super::BuildSite {
            root: root.path(),
            target: root.path().join("target"),
            timeout: std::time::Duration::from_secs(10),
            resumable: false,
            slot: None,
            grant: Some(token.into()),
        };
        let seen = root.path().join("seen");
        let script = format!(
            "printf %s \"$KOTELI_GRANT\" > {}; echo \"grant $KOTELI_GRANT\" >&2; exit 1",
            seen.display()
        );

        let result = pipeline
            .run_command(&site, "Tests", "sh", &["-c", &script], true, 20)
            .await;

        assert_eq!(
            std::fs::read_to_string(&seen).unwrap(),
            token,
            "the command holds it"
        );
        let message = result.message.unwrap();
        assert!(!message.contains(token), "{message}");
        assert!(message.contains("grant [REDACTED]"), "{message}");
    }

    #[test]
    fn a_cargo_test_failure_keeps_the_failed_test_and_its_assertion() {
        let stdout = "running 1 test\ntest tests::add_works ... FAILED\n\nfailures:\n\n\
            ---- tests::add_works stdout ----\n\nthread 'tests::add_works' panicked at \
            src/lib.rs:6:22:\nassertion `left == right` failed\n  left: 4\n right: 5\n\
            note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace\n\n\n\
            failures:\n    tests::add_works\n\ntest result: FAILED. 0 passed; 1 failed\n";
        let stderr = "error: test failed, to rerun pass `--lib`\n";

        assert_eq!(
            super::failure_message(stderr, stdout, 20),
            "---- tests::add_works stdout ----\nthread 'tests::add_works' panicked at \
             src/lib.rs:6:22:\nassertion `left == right` failed\n  left: 4\n right: 5\n\
             error: test failed, to rerun pass `--lib`"
        );
        assert_eq!(
            super::failure_message(stderr, stdout, 2).lines().count(),
            3,
            "bounded"
        );
        assert_eq!(
            super::failure_message("error[E0308]: mismatched types\n", "", 20),
            "error[E0308]: mismatched types",
            "any other failure is as before"
        );
        assert_eq!(
            super::failure_message("", "lint: 2 problems\n", 20),
            "lint: 2 problems"
        );
    }

    /// I-083 S6: a change that creates the root manifest is linted without
    /// `-D warnings`; any other keeps the project's bar.
    #[test]
    fn a_new_project_is_linted_without_failing_on_warnings() {
        use koteli_shared::event::{ChangeType, FileChange};
        let change = |path: &str, change_type| FileChange {
            path: path.into(),
            old_hash: None,
            new_content: Vec::new(),
            change_type,
        };

        let root = super::CargoProject::Root;
        assert_eq!(
            super::lint_args(
                &[
                    change("Cargo.toml", ChangeType::Create),
                    change("src/main.rs", ChangeType::Create),
                ],
                &root
            ),
            ["clippy", "--workspace", "--quiet", "--no-deps"]
        );
        for existing in [
            vec![change("Cargo.toml", ChangeType::Modify)],
            vec![change("tools/x/Cargo.toml", ChangeType::Create)],
            vec![change("src/lib.rs", ChangeType::Create)],
        ] {
            assert_eq!(super::lint_args(&existing, &root), super::LINT_ARGS);
        }
        // I-083 F30: a new crate below a root with no manifest is new too.
        let nested = super::CargoProject::Nested("clipq/Cargo.toml".into());
        assert_eq!(
            super::lint_args(&[change("clipq/Cargo.toml", ChangeType::Create)], &nested),
            ["clippy", "--workspace", "--quiet", "--no-deps"]
        );
        assert_eq!(
            super::lint_args(&[change("clipq/src/main.rs", ChangeType::Modify)], &nested),
            super::LINT_ARGS
        );
    }

    /// I-083 F37: an existing project whose own code already fails
    /// `-D warnings` judges a change on clippy's errors only; a project that
    /// lints clean keeps `-D warnings`.
    #[tokio::test]
    async fn a_project_that_already_warns_lints_a_change_without_denying_warnings() {
        // `needless_return` is a clippy warning, not an error.
        const WARNS: &[u8] = b"pub fn value() -> u8 { return 1; }\n";
        const WARNS_TOO: &[u8] = b"pub fn value() -> u8 { return 2; }\n";
        let lint_only = ValidationConfig {
            run_typecheck: false,
            run_lint: true,
            ..typecheck_only()
        };
        let lint_of = |report: &koteli_core::validation::ValidationReport| {
            report
                .results
                .iter()
                .find(|result| result.check_name == "Lint")
                .unwrap()
                .clone()
        };
        let modify = |base: &[u8], content: &[u8]| {
            WorkspaceView::try_new(vec![FileChange {
                path: "src/lib.rs".into(),
                old_hash: Some(content_hash(base)),
                new_content: content.to_vec(),
                change_type: ChangeType::Modify,
            }])
            .unwrap()
        };

        // A clean project keeps the bar: the change's warning fails Lint.
        let clean = rust_project();
        let pipeline =
            CommandValidationPipeline::new(clean.path().to_path_buf(), lint_only.clone());
        let report = pipeline
            .validate(
                &modify(b"pub fn value() -> u8 { 1 }\n", WARNS_TOO),
                &task(),
                &WaitClock::default(),
            )
            .await
            .unwrap();
        assert!(lint_of(&report).is_failed(), "{report:?}");

        // A project that warns already: the same kind of warning passes,
        // with and without a warm slot.
        for warm in [false, true] {
            let warning = rust_project();
            fs::write(warning.path().join("src/lib.rs"), WARNS).unwrap();
            let slot = tempfile::tempdir().unwrap();
            let mut pipeline =
                CommandValidationPipeline::new(warning.path().to_path_buf(), lint_only.clone());
            if warm {
                pipeline = pipeline.with_warm_slot(slot.path());
            }
            let report = pipeline
                .validate(&modify(WARNS, WARNS_TOO), &task(), &WaitClock::default())
                .await
                .unwrap();
            let lint = lint_of(&report);
            assert!(!lint.is_failed(), "warm {warm}: {lint:?}");
            assert!(
                lint.message
                    .as_deref()
                    .is_some_and(|message| message.contains("already fails")),
                "warm {warm}: {lint:?}"
            );
        }
    }

    /// I-083 F30: which manifest a change's checks build, and their line.
    #[test]
    fn the_checks_build_the_root_manifest_else_the_nearest_one_above_the_change() {
        use super::CargoProject;
        use koteli_shared::event::{ChangeType, FileChange};
        let changes = |paths: &[&str]| -> Vec<FileChange> {
            paths
                .iter()
                .map(|path| FileChange {
                    path: (*path).into(),
                    old_hash: None,
                    new_content: Vec::new(),
                    change_type: ChangeType::Create,
                })
                .collect()
        };
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        for manifest in ["a/Cargo.toml", "a/inner/Cargo.toml", "b/Cargo.toml"] {
            fs::create_dir_all(root.join(manifest).parent().unwrap()).unwrap();
            fs::write(root.join(manifest), "").unwrap();
        }
        let nested = |manifest: &str| CargoProject::Nested(manifest.into());
        let cases = [
            (vec!["a/src/main.rs"], nested("a/Cargo.toml")),
            (
                vec!["a/Cargo.toml", "a/src/main.rs"],
                nested("a/Cargo.toml"),
            ),
            (vec!["a/inner/src/lib.rs"], nested("a/inner/Cargo.toml")),
            (vec!["notes.md", "a/src/x.rs"], nested("a/Cargo.toml")),
            (
                vec!["notes.md"],
                CargoProject::None("no Cargo.toml: not a Rust workspace"),
            ),
            (
                vec!["a/src/main.rs", "b/src/main.rs"],
                CargoProject::None("no root Cargo.toml, and the change spans several crates"),
            ),
        ];
        for (paths, expected) in cases {
            assert_eq!(
                CargoProject::of(root, &changes(&paths)),
                expected,
                "{paths:?}"
            );
        }
        assert_eq!(
            nested("a/Cargo.toml").args(super::LINT_ARGS),
            [
                "clippy",
                "--manifest-path",
                "a/Cargo.toml",
                "--workspace",
                "--quiet",
                "--no-deps",
                "--",
                "-D",
                "warnings"
            ]
        );

        fs::write(root.join("Cargo.toml"), "").unwrap();
        assert_eq!(
            CargoProject::of(root, &changes(&["a/src/main.rs"])),
            CargoProject::Root
        );
        assert_eq!(
            CargoProject::Root.args(super::TYPECHECK_ARGS),
            super::TYPECHECK_ARGS
        );
    }

    /// I-083: `cargo check` prints warnings before errors, and the first
    /// lines held only a warning, so the worker's retry, the chat, and the
    /// user saw "unused import" for a change that did not compile.
    #[test]
    fn a_compile_failure_shows_its_errors_before_its_warnings() {
        let stderr = "warning: unused import: `std::str::Bytes`\n --> src/calc.rs:1:5\n  |\n\
            1 | use std::str::Bytes;\n  |     ^^^^^^^^^^^^^^^\n  |\n  = note: on by default\n\n\
            error[E0425]: cannot find value `hostname` in this scope\n --> src/ip.rs:9:5\n  |\n\
            9 |     hostname\n  |     ^^^^^^^^ not found in this scope\n\n\
            warning: `tq` (bin \"tq\") generated 1 warning\n\
            error: could not compile `tq` (bin \"tq\") due to 1 previous error; 1 warning emitted\n";

        let message = super::failure_message(stderr, "", 8);

        assert!(
            message.starts_with("error[E0425]: cannot find value `hostname`"),
            "{message}"
        );
        assert!(!message.contains("unused import"), "{message}");
        assert!(message.lines().count() <= 8, "bounded: {message}");
        assert_eq!(
            super::failure_message("warning: unused import\n --> a.rs:1:1\n", "", 8),
            "warning: unused import\n --> a.rs:1:1",
            "warnings alone are kept"
        );
    }

    use koteli_core::message::WaitClock;
    use std::fs;
    use std::path::PathBuf;
    use std::time::Duration;

    use chrono::Utc;
    use koteli_core::repository::content_hash;
    use koteli_core::validation::{ValidationPipeline, ValidationStatus, WorkspaceView};
    use koteli_shared::event::{ChangeType, FileChange};
    use koteli_shared::id::TaskId;
    use koteli_shared::task::{
        ContextKind, ContextRef, Scope, Task, TaskBudget, TaskState, ToolPermissions,
    };

    use super::{BaselineValidationPipeline, CommandValidationPipeline, ValidationConfig};

    fn task() -> Task {
        Task {
            id: TaskId::new(),
            description: "test".into(),
            kind: "implement".into(),
            state: TaskState::Queued,
            priority: 0,
            dependencies: vec![],
            owner: None,
            context_refs: vec![ContextRef {
                kind: ContextKind::File,
                id: "src/lib.rs".into(),
                scope: Scope::ReadWrite,
            }],
            budget: TaskBudget::default(),
            created_at: Utc::now(),
            deadline: None,
            agent_profile: None,
            model: None,
            model_profile: None,
            tool_permissions: ToolPermissions::default(),
            retry_feedback: Vec::new(),
            brief: Default::default(),
            session: None,
            parent: None,
            resumes: None,
        }
    }

    fn change(content: &[u8]) -> WorkspaceView {
        WorkspaceView::try_new(vec![FileChange {
            path: "src/lib.rs".into(),
            old_hash: Some(content_hash(b"pub fn value() -> u8 { 1 }\n")),
            new_content: content.to_vec(),
            change_type: ChangeType::Modify,
        }])
        .unwrap()
    }

    /// A host executor in place over a one-crate project at its root.
    #[cfg(unix)]
    fn in_place_crate(
        lib: &str,
    ) -> (
        tempfile::TempDir,
        std::sync::Arc<crate::tools::WorkspaceExecutor>,
    ) {
        use std::sync::Arc;
        let project = tempfile::tempdir().unwrap();
        fs::write(
            project.path().join("Cargo.toml"),
            "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n",
        )
        .unwrap();
        fs::create_dir(project.path().join("src")).unwrap();
        fs::write(project.path().join("src/lib.rs"), lib).unwrap();
        let policy = Arc::new(crate::tools::AgentIgnorePolicy::load(project.path()).unwrap());
        let base = Arc::new(crate::repository::WorkingTreeRepository::new(
            project.path().to_path_buf(),
        ));
        let workspace = Arc::new(koteli_core::repository::WorkspaceRepository::new(base));
        let place = crate::tools::InPlace::new(
            project.path().to_path_buf(),
            Arc::new(koteli_core::turn_ledger::TurnLedger::new()),
            None,
        );
        let executor = Arc::new(crate::tools::WorkspaceExecutor::in_place(
            workspace, policy, place,
        ));
        (project, executor)
    }

    /// ADR-0025 Decision 5: a turn in place's checks run through its own
    /// executor, in the project with its own build output, and report as
    /// the pipeline's do.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_project_check_in_place_builds_in_the_project_through_the_turns_executor() {
        use koteli_core::validation::ProjectCheck;
        let (project, executor) = in_place_crate("pub fn one() -> u8 { 1 }\n");
        let checks = super::InPlaceProjectCheck::new(
            typecheck_only(),
            executor,
            project.path().to_path_buf(),
        );
        let none = WorkspaceView::try_new(Vec::new()).unwrap();

        let sound = checks.check_project(&none, None).await.unwrap();

        assert_eq!(sound.manifest.as_deref(), Some("Cargo.toml"));
        assert_eq!(sound.checks.len(), 1, "{sound:?}");
        assert_eq!(
            sound.checks[0].command.as_deref(),
            Some("cargo check --workspace --quiet")
        );
        assert_eq!(
            sound.checks[0].result.status,
            ValidationStatus::Passed,
            "{sound:?}"
        );
        assert!(
            project.path().join("target/debug").is_dir(),
            "built elsewhere"
        );

        fs::write(
            project.path().join("src/lib.rs"),
            "pub fn one() -> u8 { \"one\" }\n",
        )
        .unwrap();
        let broken = checks.check_project(&none, None).await.unwrap();

        let result = &broken.checks[0].result;
        assert_eq!(result.status, ValidationStatus::Failed, "{broken:?}");
        assert!(
            result
                .message
                .as_deref()
                .is_some_and(|message| message.contains("mismatched types")),
            "{result:?}"
        );
    }

    /// A check on the host runs in the validation's environment: cargo's
    /// color off and credentials kept out ([`super::check_env`]).
    #[cfg(unix)]
    #[tokio::test]
    async fn a_check_on_the_host_runs_in_the_checks_environment() {
        let (_project, executor) = in_place_crate("");
        let ran = executor
            .execute_with_staging(
                crate::tools::Invocation::Check {
                    program: "sh".into(),
                    args: vec!["-c".into(), "printf %s \"$CARGO_TERM_COLOR\"".into()],
                },
                None,
                Duration::from_secs(10),
                None,
                None,
            )
            .await
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&ran.output.stdout), "never");
    }

    fn typecheck_only() -> ValidationConfig {
        ValidationConfig {
            run_ast: false,
            run_typecheck: true,
            run_lint: false,
            run_source_policy: false,
            run_tests: false,
            run_semantic: false,
            timeout: Duration::from_secs(30),
            cold_timeout: Duration::from_secs(900),
        }
    }

    fn rust_project() -> tempfile::TempDir {
        let project = tempfile::tempdir().unwrap();
        fs::create_dir(project.path().join("src")).unwrap();
        fs::write(
            project.path().join("Cargo.toml"),
            "[package]\nname = \"validation-fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        )
        .unwrap();
        fs::write(
            project.path().join("src/lib.rs"),
            b"pub fn value() -> u8 { 1 }\n",
        )
        .unwrap();
        project
    }

    #[test]
    fn the_command_checks_are_named_with_the_lines_validation_runs() {
        assert_eq!(
            ValidationConfig::default().commands(),
            [
                (
                    "TypeCheck".to_owned(),
                    "cargo check --workspace --quiet".to_owned()
                ),
                (
                    "Lint".to_owned(),
                    "cargo clippy --workspace --quiet --no-deps -- -D warnings".to_owned()
                ),
                (
                    "Tests".to_owned(),
                    "cargo test --workspace --quiet --no-fail-fast".to_owned()
                ),
            ]
        );
        let only_tests = ValidationConfig {
            run_typecheck: false,
            run_lint: false,
            ..ValidationConfig::default()
        };
        assert_eq!(
            only_tests.commands(),
            [(
                "Tests".to_owned(),
                "cargo test --workspace --quiet --no-fail-fast".to_owned()
            )]
        );
    }

    #[test]
    fn semantic_validation_rejects_out_of_scope_change() {
        let pipeline =
            CommandValidationPipeline::new(PathBuf::from("."), ValidationConfig::default());
        let workspace = change(b"pub fn value() {}");
        let mut out_of_scope = task();
        out_of_scope.context_refs[0].id = "src/other.rs".into();

        let result = pipeline.semantic_validation(&out_of_scope, &workspace);

        assert_eq!(result.status, ValidationStatus::Failed);
    }

    /// WHY (I-083 F32, the user's choice of 2026-12-02): a terminal tool
    /// runs commands, and processes are confined by the sandbox and grants,
    /// not by a text match; live, a worker spent its attempt rewriting them.
    #[test]
    fn a_file_that_runs_a_process_passes_source_policy() {
        let pipeline =
            CommandValidationPipeline::new(PathBuf::from("."), ValidationConfig::default());
        let workspace = change(b"fn df() { let _ = std::process::Command::new(\"df\").output(); }");

        let result = pipeline.source_policy_validation(&workspace);

        assert_eq!(result.status, ValidationStatus::Passed, "{result:?}");
    }

    #[test]
    fn source_policy_check_has_honest_name_and_rejects_forbidden_pattern() {
        let pipeline =
            CommandValidationPipeline::new(PathBuf::from("."), ValidationConfig::default());
        let workspace = change(b"unsafe { let x = 1; }");

        let result = pipeline.source_policy_validation(&workspace);

        assert_eq!(result.check_name, "SourcePolicy");
        assert_eq!(result.status, ValidationStatus::Failed);
    }

    #[test]
    fn unavailable_required_checks_fail_while_optional_checks_skip() {
        let pipeline =
            CommandValidationPipeline::new(PathBuf::from("."), ValidationConfig::default());

        let required = pipeline.unavailable_result("TypeCheck", true);
        let optional = pipeline.unavailable_result("Tests", false);

        assert_eq!(required.status, ValidationStatus::Failed);
        assert_eq!(optional.status, ValidationStatus::Skipped);
    }

    fn task_with_criteria(criteria: &[&str]) -> koteli_shared::task::Task {
        let mut task = task();
        task.brief.acceptance_criteria = criteria.iter().map(|c| (*c).to_owned()).collect();
        task
    }

    const TESTED_LIB: &[u8] = b"pub fn value() -> u8 { 2 }\n\
        #[cfg(test)]\nmod tests {\n\
        #[test] fn doubles() { assert_eq!(super::value(), 2); }\n\
        #[test] #[ignore = \"slow\"] fn slow() {}\n}\n";

    async fn criteria_check(
        config: ValidationConfig,
        criteria: &[&str],
    ) -> Option<koteli_core::validation::ValidationResult> {
        let project = rust_project();
        let pipeline = CommandValidationPipeline::new(project.path().to_path_buf(), config);
        let report = pipeline
            .validate(
                &change(TESTED_LIB),
                &task_with_criteria(criteria),
                &WaitClock::default(),
            )
            .await
            .unwrap();
        report
            .results
            .into_iter()
            .find(|result| result.check_name == koteli_core::criteria::CRITERIA_CHECK)
    }

    #[tokio::test]
    async fn a_test_criterion_the_change_meets_passes_the_criteria_check() {
        let check = criteria_check(
            tests_only(Duration::from_secs(300)),
            &["test: tests::doubles", "test: doubles"],
        )
        .await
        .expect("a Criteria check");
        assert_eq!(check.status, ValidationStatus::Passed, "{check:?}");
        assert_eq!(
            check.message.as_deref(),
            Some("met: `test: tests::doubles`, `test: doubles`")
        );
    }

    #[tokio::test]
    async fn a_missing_or_ignored_test_fails_the_criteria_check() {
        let check = criteria_check(
            tests_only(Duration::from_secs(300)),
            &["test: doubles", "test: tests::halves", "test: slow"],
        )
        .await
        .expect("a Criteria check");
        assert_eq!(check.status, ValidationStatus::Failed, "{check:?}");
        assert!(!check.is_hard);
        assert_eq!(
            check.message.as_deref(),
            Some(
                "unmet: `test: tests::halves` (no test is named `tests::halves`), \
                 `test: slow` (the test `slow` is ignored, so it never ran); met: `test: doubles`"
            )
        );
    }

    #[tokio::test]
    async fn test_criteria_are_unchecked_when_tests_do_not_run() {
        let check = criteria_check(typecheck_only(), &["test: doubles"])
            .await
            .expect("a Criteria check");
        assert_eq!(check.status, ValidationStatus::Skipped, "{check:?}");
        assert_eq!(
            check.message.as_deref(),
            Some("not checked: `test: doubles` (`Tests` did not run)")
        );
    }

    #[tokio::test]
    async fn prose_criteria_record_no_criteria_check() {
        let check = criteria_check(typecheck_only(), &["value returns 2"]).await;
        assert_eq!(check, None);
    }

    #[tokio::test]
    async fn the_baseline_pipeline_leaves_test_criteria_unchecked() {
        let workspace = change(b"pub fn value() -> u8 { 2 }\n");
        let report = BaselineValidationPipeline
            .validate(
                &workspace,
                &task_with_criteria(&["test: doubles"]),
                &WaitClock::default(),
            )
            .await
            .unwrap();
        let check = report
            .results
            .iter()
            .find(|result| result.check_name == koteli_core::criteria::CRITERIA_CHECK)
            .expect("a Criteria check");
        assert_eq!(check.status, ValidationStatus::Skipped);
        assert_eq!(
            check.message.as_deref(),
            Some("not checked: `test: doubles` (no materialized project checkout)")
        );
    }

    /// A Rust item reader that names each line's `pub fn`; `None` for a
    /// source holding `unparsable`.
    struct PubFnNames;

    impl koteli_core::criteria::PublicItems for PubFnNames {
        fn public_items(&self, source: &str) -> Option<Vec<String>> {
            if source.contains("unparsable") {
                return None;
            }
            Some(
                source
                    .lines()
                    .filter_map(|line| line.trim().strip_prefix("pub fn "))
                    .filter_map(|rest| rest.split('(').next())
                    .map(str::to_owned)
                    .collect(),
            )
        }
    }

    fn no_commands() -> ValidationConfig {
        ValidationConfig {
            run_typecheck: false,
            ..typecheck_only()
        }
    }

    /// The `Criteria` check a change that writes `src/lib.rs` as `lib` and
    /// creates `src/new.rs` earns for `criteria`.
    async fn file_criteria_check(
        reader: bool,
        lib: &[u8],
        criteria: &[&str],
    ) -> koteli_core::validation::ValidationResult {
        let project = rust_project();
        let mut pipeline =
            CommandValidationPipeline::new(project.path().to_path_buf(), no_commands());
        if reader {
            pipeline = pipeline.with_public_items(std::sync::Arc::new(PubFnNames));
        }
        let workspace = WorkspaceView::try_new(vec![
            FileChange {
                path: "src/lib.rs".into(),
                old_hash: Some(content_hash(b"pub fn value() -> u8 { 1 }\n")),
                new_content: lib.to_vec(),
                change_type: ChangeType::Modify,
            },
            FileChange {
                path: "src/new.rs".into(),
                old_hash: None,
                new_content: b"pub fn fresh() {}\n".to_vec(),
                change_type: ChangeType::Create,
            },
        ])
        .unwrap();
        let report = pipeline
            .validate(
                &workspace,
                &task_with_criteria(criteria),
                &WaitClock::default(),
            )
            .await
            .unwrap();
        report
            .results
            .into_iter()
            .find(|result| result.check_name == koteli_core::criteria::CRITERIA_CHECK)
            .expect("a Criteria check")
    }

    #[tokio::test]
    async fn file_and_pub_criteria_the_change_meets_pass_without_tests() {
        let check = file_criteria_check(
            true,
            b"pub fn value() -> u8 { 2 }\n",
            &[
                "file: src/new.rs",
                "no file: src/old.rs",
                "pub: src/lib.rs::value",
                "pub: src/new.rs::fresh",
            ],
        )
        .await;
        assert_eq!(check.status, ValidationStatus::Passed, "{check:?}");
        assert_eq!(
            check.message.as_deref(),
            Some(
                "met: `file: src/new.rs`, `no file: src/old.rs`, `pub: src/lib.rs::value`, \
                 `pub: src/new.rs::fresh`"
            )
        );
    }

    #[tokio::test]
    async fn file_and_pub_criteria_the_change_misses_fail() {
        let check = file_criteria_check(
            true,
            b"fn value() -> u8 { 2 }\n",
            &[
                "file: src/gone.rs",
                "no file: Cargo.toml",
                "pub: src/lib.rs::value",
                "pub: src/gone.rs::value",
            ],
        )
        .await;
        assert_eq!(check.status, ValidationStatus::Failed, "{check:?}");
        assert_eq!(
            check.message.as_deref(),
            Some(
                "unmet: `file: src/gone.rs` (`src/gone.rs` does not exist after the change), \
                 `no file: Cargo.toml` (`Cargo.toml` still exists after the change), \
                 `pub: src/lib.rs::value` (`src/lib.rs` declares no public item `value`), \
                 `pub: src/gone.rs::value` (`src/gone.rs` does not exist after the change)"
            )
        );
    }

    #[tokio::test]
    async fn criteria_the_system_cannot_read_are_unchecked() {
        let check = file_criteria_check(
            false,
            b"pub fn value() -> u8 { 2 }\n",
            &["file: ../outside.rs", "pub: src/lib.rs::value"],
        )
        .await;
        assert_eq!(check.status, ValidationStatus::Skipped, "{check:?}");
        let message = check.message.unwrap();
        assert!(
            message.starts_with(
                "not checked: `file: ../outside.rs` (`../outside.rs` is not a project path: "
            ),
            "{message}"
        );
        assert!(
            message.ends_with("`pub: src/lib.rs::value` (no Rust item reader is configured)"),
            "{message}"
        );
        let unparsable = file_criteria_check(
            true,
            b"pub fn value() -> u8 { 2 } // unparsable\n",
            &["pub: src/lib.rs::value"],
        )
        .await;
        assert_eq!(
            unparsable.message.as_deref(),
            Some("not checked: `pub: src/lib.rs::value` (`src/lib.rs` does not parse)")
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_criterion_path_through_a_link_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("secret.rs"), "pub fn key() {}\n").unwrap();
        std::os::unix::fs::symlink(outside.path(), root.path().join("linked")).unwrap();
        fs::write(root.path().join("real.rs"), "").unwrap();

        assert_eq!(super::path_exists(root.path(), "real.rs"), Ok(true));
        assert_eq!(super::path_exists(root.path(), "missing/x.rs"), Ok(false));
        assert_eq!(
            super::path_exists(root.path(), "linked/secret.rs"),
            Err("`linked/secret.rs` runs through a link".into())
        );
    }

    #[tokio::test]
    async fn baseline_pipeline_skips_unavailable_checks_and_binds_exact_hashes() {
        let workspace = change(b"pub fn value() -> u8 { 2 }\n");

        let report = BaselineValidationPipeline
            .validate(&workspace, &task(), &WaitClock::default())
            .await
            .unwrap();

        assert_eq!(report.results.len(), 4);
        assert!(
            report
                .results
                .iter()
                .all(|result| result.status == ValidationStatus::Skipped)
        );
        assert!(report.hashes_match(&workspace));
    }

    /// A project whose only crate is `clipq/`, as live run L's model made it.
    fn nested_crate_project() -> tempfile::TempDir {
        let project = tempfile::tempdir().unwrap();
        fs::create_dir_all(project.path().join("clipq/src")).unwrap();
        fs::write(
            project.path().join("clipq/Cargo.toml"),
            "[package]\nname = \"clipq\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        )
        .unwrap();
        fs::write(project.path().join("clipq/src/main.rs"), b"fn main() {}\n").unwrap();
        project
    }

    async fn typecheck_of_nested_main(content: &[u8]) -> koteli_core::validation::ValidationResult {
        let project = nested_crate_project();
        let pipeline =
            CommandValidationPipeline::new(project.path().to_path_buf(), typecheck_only());
        let workspace = WorkspaceView::try_new(vec![FileChange {
            path: "clipq/src/main.rs".into(),
            old_hash: Some(content_hash(b"fn main() {}\n")),
            new_content: content.to_vec(),
            change_type: ChangeType::Modify,
        }])
        .unwrap();
        let mut main_task = task();
        main_task.context_refs[0].id = "clipq/src/main.rs".into();
        let report = pipeline
            .validate(&workspace, &main_task, &WaitClock::default())
            .await
            .unwrap();
        report
            .results
            .into_iter()
            .find(|result| result.check_name == "TypeCheck")
            .expect("a TypeCheck result")
    }

    /// `TypeCheck` of a change creating `files` in [`rust_project`] after its
    /// `src/lib.rs` became `lib` and its manifest gained `manifest`.
    async fn typecheck_of_new_files(
        lib: &str,
        manifest: &str,
        files: &[(&str, &str)],
    ) -> koteli_core::validation::ValidationResult {
        let project = rust_project();
        fs::write(project.path().join("src/lib.rs"), lib).unwrap();
        let cargo = project.path().join("Cargo.toml");
        let mut toml = fs::read_to_string(&cargo).unwrap();
        toml.push_str(manifest);
        fs::write(&cargo, toml).unwrap();
        let pipeline =
            CommandValidationPipeline::new(project.path().to_path_buf(), typecheck_only());
        let workspace = WorkspaceView::try_new(
            files
                .iter()
                .map(|(path, content)| FileChange {
                    path: (*path).into(),
                    old_hash: None,
                    new_content: content.as_bytes().to_vec(),
                    change_type: ChangeType::Create,
                })
                .collect(),
        )
        .unwrap();
        let mut new_task = task();
        new_task.context_refs[0].id = files[0].0.into();
        let report = pipeline
            .validate(&workspace, &new_task, &WaitClock::default())
            .await
            .unwrap();
        report
            .results
            .into_iter()
            .find(|result| result.check_name == "TypeCheck")
            .expect("a TypeCheck result")
    }

    /// WHY (I-084 R3): live, a new `src/csv.rs` no module declared passed
    /// `cargo check` unread, and the task merged `VERIFIED`.
    #[tokio::test]
    async fn a_new_rust_file_no_module_declares_fails_the_type_check() {
        const LIB: &str = "pub fn value() -> u8 { 1 }\n";
        let undeclared =
            typecheck_of_new_files(LIB, "", &[("src/csv.rs", "pub fn to_csv() {}\n")]).await;

        assert_eq!(
            undeclared.status,
            ValidationStatus::Failed,
            "{undeclared:?}"
        );
        let message = undeclared.message.as_deref().unwrap_or_default();
        for named in ["src/csv.rs", "mod csv;", "src/lib.rs"] {
            assert!(message.contains(named), "{named} not in {message:?}");
        }
        // A new directory module declared nowhere fails as well.
        let nested = typecheck_of_new_files(
            "pub mod net;\n",
            "",
            &[
                ("src/net/mod.rs", "\n"),
                ("src/net/tcp.rs", "pub fn open() {}\n"),
            ],
        )
        .await;
        assert_eq!(nested.status, ValidationStatus::Failed, "{nested:?}");
        assert!(
            nested
                .message
                .as_deref()
                .unwrap_or_default()
                .contains("src/net/tcp.rs"),
            "{nested:?}"
        );
    }

    #[tokio::test]
    async fn a_new_rust_file_that_is_declared_or_a_root_passes_the_type_check() {
        for (lib, manifest, files) in [
            (
                "pub mod csv;\n",
                "",
                &[("src/csv.rs", "pub fn to_csv() {}\n")][..],
            ),
            (
                "pub(crate) mod net;\n",
                "",
                &[
                    ("src/net/mod.rs", "pub mod tcp;\n"),
                    ("src/net/tcp.rs", "pub fn open() {}\n"),
                ][..],
            ),
            ("", "", &[("src/bin/tool.rs", "fn main() {}\n")][..]),
            ("", "", &[("tests/it.rs", "#[test]\nfn works() {}\n")][..]),
            (
                "",
                "\n[[bin]]\nname = \"cli\"\npath = \"src/cli.rs\"\n",
                &[("src/cli.rs", "fn main() {}\n")][..],
            ),
            // WHY passed: a `#[path]` module is out of a text search's reach.
            (
                "#[path = \"impls/x.rs\"]\nmod x;\n",
                "",
                &[("src/impls/x.rs", "pub fn y() {}\n")][..],
            ),
        ] {
            let result = typecheck_of_new_files(lib, manifest, files).await;

            assert_eq!(
                result.status,
                ValidationStatus::Passed,
                "{files:?}: {result:?}"
            );
        }
    }

    /// WHY (I-083 F30): live, a crate in `clipq/` with no root manifest
    /// merged code that did not compile, its checks skipped.
    #[tokio::test]
    async fn a_crate_below_the_root_is_type_checked_on_its_own_manifest() {
        let broken = typecheck_of_nested_main(b"fn main() { let m: i32 = 1usize; }\n").await;
        assert_eq!(broken.status, ValidationStatus::Failed, "{broken:?}");
        assert!(
            broken
                .message
                .as_deref()
                .unwrap_or_default()
                .contains("mismatched types"),
            "{broken:?}"
        );

        let fine = typecheck_of_nested_main(b"fn main() { let _m: i32 = 1; }\n").await;
        assert_eq!(fine.status, ValidationStatus::Passed, "{fine:?}");
    }

    /// WHY (I-083 F30 review): the tests of a crate below the root were
    /// listed at the root, where no manifest is, so a `test:` criterion on
    /// it was never checked though its `Tests` passed.
    #[tokio::test]
    async fn a_test_criterion_on_a_crate_below_the_root_is_checked() {
        const TESTED_MAIN: &[u8] = b"fn main() {}\n\
            #[cfg(test)]\nmod tests {\n#[test] fn parses() {}\n}\n";
        let project = nested_crate_project();
        let pipeline = CommandValidationPipeline::new(
            project.path().to_path_buf(),
            tests_only(Duration::from_secs(300)),
        );
        let workspace = WorkspaceView::try_new(vec![FileChange {
            path: "clipq/src/main.rs".into(),
            old_hash: Some(content_hash(b"fn main() {}\n")),
            new_content: TESTED_MAIN.to_vec(),
            change_type: ChangeType::Modify,
        }])
        .unwrap();
        let mut criteria_task = task_with_criteria(&["test: parses", "test: absent"]);
        criteria_task.context_refs[0].id = "clipq/src/main.rs".into();

        let report = pipeline
            .validate(&workspace, &criteria_task, &WaitClock::default())
            .await
            .unwrap();

        let criteria = check(&report, koteli_core::criteria::CRITERIA_CHECK);
        assert_eq!(criteria.status, ValidationStatus::Failed, "{criteria:?}");
        let message = criteria.message.as_deref().unwrap_or_default();
        assert!(
            message.contains("met: `test: parses`")
                && message.contains("no test is named `absent`"),
            "{criteria:?}"
        );
    }

    const MEMBER_LIB: &[u8] = b"pub fn three() -> u8 { 3 }\n";

    /// A workspace whose root is a package and whose `crates/member` no
    /// package depends on (I-085 E2): cargo at the root selects only the
    /// root package unless told `--workspace`.
    fn member_workspace_project() -> tempfile::TempDir {
        let project = rust_project();
        fs::write(
            project.path().join("Cargo.toml"),
            "[package]\nname = \"validation-fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
             [workspace]\nmembers = [\"crates/member\"]\n",
        )
        .unwrap();
        fs::create_dir_all(project.path().join("crates/member/src")).unwrap();
        fs::write(
            project.path().join("crates/member/Cargo.toml"),
            "[package]\nname = \"member\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        )
        .unwrap();
        fs::write(project.path().join("crates/member/src/lib.rs"), MEMBER_LIB).unwrap();
        project
    }

    fn member_change(content: &[u8]) -> WorkspaceView {
        WorkspaceView::try_new(vec![FileChange {
            path: "crates/member/src/lib.rs".into(),
            old_hash: Some(content_hash(MEMBER_LIB)),
            new_content: content.to_vec(),
            change_type: ChangeType::Modify,
        }])
        .unwrap()
    }

    /// WHY (I-085 S1): a worker's own check ran `cargo check` at the root,
    /// so a member it broke built as fine.
    #[tokio::test]
    async fn a_change_check_compiles_a_member_the_root_does_not_use() {
        use koteli_core::validation::ChangeCheck;
        let (project, slot) = (member_workspace_project(), tempfile::tempdir().unwrap());
        let pipeline = warm(&project, &slot);
        let mut member_task = task();
        member_task.context_refs[0].id = "crates/member/src/lib.rs".into();

        let result = pipeline
            .check_change(
                &member_change(b"pub fn three() -> u8 { \"x\" }\n"),
                &member_task,
            )
            .await
            .unwrap();

        assert_eq!(result.status, ValidationStatus::Failed, "{result:?}");
        let message = result.message.unwrap_or_default();
        assert!(message.contains("crates/member/src/lib.rs:1:"), "{message}");
    }

    /// WHY (I-085 S1): `cargo clippy` at the root linted only the root.
    #[tokio::test]
    async fn lint_reaches_a_member_the_root_does_not_use() {
        let project = member_workspace_project();
        let lint_only = ValidationConfig {
            run_typecheck: false,
            run_lint: true,
            ..typecheck_only()
        };
        let pipeline = CommandValidationPipeline::new(project.path().to_path_buf(), lint_only);

        // `needless_return` is a clippy warning; the project lints clean
        // without it, so `-D warnings` holds.
        let report = pipeline
            .validate(
                &member_change(b"pub fn three() -> u8 { return 3; }\n"),
                &task(),
                &WaitClock::default(),
            )
            .await
            .unwrap();

        let lint = check(&report, "Lint");
        assert_eq!(lint.status, ValidationStatus::Failed, "{lint:?}");
        assert!(
            lint.message
                .as_deref()
                .unwrap_or_default()
                .contains("crates/member/src/lib.rs"),
            "{lint:?}"
        );
    }

    /// WHY (I-085 S1): the `test:` listing ran at the root, so a member's
    /// test was "no test is named" though it passed.
    #[tokio::test]
    async fn a_test_criterion_on_a_workspace_member_is_checked() {
        let project = member_workspace_project();
        let pipeline = CommandValidationPipeline::new(
            project.path().to_path_buf(),
            tests_only(Duration::from_secs(300)),
        );
        let mut criteria_task = task_with_criteria(&["test: tests::is_three"]);
        criteria_task.context_refs[0].id = "crates/member/src/lib.rs".into();

        let report = pipeline
            .validate(
                &member_change(
                    b"pub fn three() -> u8 { 3 }\n\
                      #[cfg(test)]\nmod tests {\n\
                      #[test] fn is_three() { assert_eq!(super::three(), 3); }\n}\n",
                ),
                &criteria_task,
                &WaitClock::default(),
            )
            .await
            .unwrap();

        let criteria = check(&report, koteli_core::criteria::CRITERIA_CHECK);
        assert_eq!(criteria.status, ValidationStatus::Passed, "{report:?}");
    }

    #[tokio::test]
    async fn non_rust_workspace_skips_cargo_checks_instead_of_failing() {
        use koteli_core::validation::ValidationStatus;
        let project = tempfile::tempdir().unwrap();
        fs::write(project.path().join("notes.md"), b"# notes\n").unwrap();
        let pipeline = CommandValidationPipeline::new(
            project.path().to_path_buf(),
            ValidationConfig::default(),
        );
        let workspace = WorkspaceView::try_new(vec![FileChange {
            path: "notes.md".into(),
            old_hash: Some(content_hash(b"# notes\n")),
            new_content: b"# updated\n".to_vec(),
            change_type: ChangeType::Modify,
        }])
        .unwrap();
        let mut md_task = task();
        md_task.context_refs[0].id = "notes.md".into();

        let report = pipeline
            .validate(&workspace, &md_task, &WaitClock::default())
            .await
            .unwrap();

        assert!(
            report.accepted(),
            "non-Rust notes must validate: {report:?}"
        );
        assert!(
            report
                .results
                .iter()
                .filter(|r| r.check_name == "TypeCheck")
                .all(|r| r.status == ValidationStatus::Skipped),
            "{report:?}"
        );
        assert!(
            report
                .results
                .iter()
                .filter(|r| r.check_name == "Lint")
                .all(|r| r.status == ValidationStatus::Skipped),
            "{report:?}"
        );
        assert!(
            report
                .results
                .iter()
                .filter(|r| r.check_name == "Tests")
                .all(|r| r.status == ValidationStatus::Skipped),
            "{report:?}"
        );
    }

    #[tokio::test]
    async fn non_rust_workspace_rejects_invalid_utf8() {
        let project = tempfile::tempdir().unwrap();
        fs::write(project.path().join("notes.md"), b"# notes\n").unwrap();
        let pipeline = CommandValidationPipeline::new(
            project.path().to_path_buf(),
            ValidationConfig::default(),
        );
        let workspace = WorkspaceView::try_new(vec![FileChange {
            path: "notes.md".into(),
            old_hash: Some(content_hash(b"# notes\n")),
            new_content: vec![0xff, 0xfe, 0x41],
            change_type: ChangeType::Modify,
        }])
        .unwrap();
        let mut md_task = task();
        md_task.context_refs[0].id = "notes.md".into();

        let report = pipeline
            .validate(&workspace, &md_task, &WaitClock::default())
            .await
            .unwrap();

        assert!(!report.accepted(), "{report:?}");
        assert!(
            report
                .results
                .iter()
                .any(|r| r.check_name == "UTF-8" && r.is_failed())
        );
    }

    #[tokio::test]
    async fn broken_overlay_fails_typecheck_without_changing_base_tree() {
        let project = rust_project();
        let original = fs::read(project.path().join("src/lib.rs")).unwrap();
        let pipeline =
            CommandValidationPipeline::new(project.path().to_path_buf(), typecheck_only());
        let workspace = change(b"pub fn broken( {\n");

        let report = pipeline
            .validate(&workspace, &task(), &WaitClock::default())
            .await
            .unwrap();

        assert!(report.results.iter().any(|result| {
            result.check_name == "TypeCheck" && result.status == ValidationStatus::Failed
        }));
        assert_eq!(
            fs::read(project.path().join("src/lib.rs")).unwrap(),
            original
        );
    }

    #[tokio::test]
    async fn valid_overlay_passes_and_reports_exact_validated_hashes() {
        let project = rust_project();
        let pipeline =
            CommandValidationPipeline::new(project.path().to_path_buf(), typecheck_only());
        let workspace = change(b"pub fn value() -> u8 { 2 }\n");

        let report = pipeline
            .validate(&workspace, &task(), &WaitClock::default())
            .await
            .unwrap();

        assert!(report.results.iter().all(|result| {
            result.check_name != "TypeCheck" || result.status == ValidationStatus::Passed
        }));
        assert!(report.hashes_match(&workspace));
        let typecheck = report
            .results
            .iter()
            .find(|result| result.check_name == "TypeCheck")
            .unwrap();
        assert!(typecheck.run.is_some(), "{typecheck:?}");
        assert!(!typecheck.timed_out());
        // Checks computed in memory take no measurable time.
        assert!(
            report
                .results
                .iter()
                .filter(|result| result.check_name != "TypeCheck")
                .all(|result| result.run.is_none())
        );
    }

    #[tokio::test]
    async fn a_check_stopped_at_its_limit_is_marked_timed_out() {
        let project = rust_project();
        let config = ValidationConfig {
            timeout: Duration::from_millis(1),
            ..typecheck_only()
        };
        let pipeline = CommandValidationPipeline::new(project.path().to_path_buf(), config);
        let workspace = change(b"pub fn value() -> u8 { 2 }\n");

        let report = pipeline
            .validate(&workspace, &task(), &WaitClock::default())
            .await
            .unwrap();

        let typecheck = report
            .results
            .iter()
            .find(|result| result.check_name == "TypeCheck")
            .unwrap();
        assert_eq!(typecheck.status, ValidationStatus::Failed);
        assert!(typecheck.timed_out(), "{typecheck:?}");
    }

    #[tokio::test]
    async fn a_warm_slot_builds_the_change_and_keeps_its_build() {
        let project = rust_project();
        let slot = tempfile::tempdir().unwrap();
        let pipeline =
            CommandValidationPipeline::new(project.path().to_path_buf(), typecheck_only())
                .with_warm_slot(slot.path());
        let workspace = change(b"pub fn value() -> u8 { 2 }\n");

        let report = pipeline
            .validate(&workspace, &task(), &WaitClock::default())
            .await
            .unwrap();

        assert!(report.accepted(), "{report:?}");
        assert!(report.hashes_match(&workspace));
        assert_eq!(
            fs::read(slot.path().join("checkout/src/lib.rs")).unwrap(),
            b"pub fn value() -> u8 { 2 }\n"
        );
        assert!(slot.path().join("target").is_dir());
        assert!(!project.path().join("target").exists());
        assert_eq!(
            fs::read(project.path().join("src/lib.rs")).unwrap(),
            b"pub fn value() -> u8 { 1 }\n"
        );
    }

    #[tokio::test]
    async fn only_a_slots_first_build_gets_the_cold_limit() {
        let project = rust_project();
        let slot = tempfile::tempdir().unwrap();
        let config = ValidationConfig {
            timeout: Duration::from_millis(1),
            cold_timeout: Duration::from_secs(120),
            ..typecheck_only()
        };
        let pipeline = CommandValidationPipeline::new(project.path().to_path_buf(), config)
            .with_warm_slot(slot.path());
        let workspace = change(b"pub fn value() -> u8 { 2 }\n");
        let typecheck = |report: &super::ValidationReport| {
            report
                .results
                .iter()
                .find(|result| result.check_name == "TypeCheck")
                .cloned()
                .unwrap()
        };

        let first = pipeline
            .validate(&workspace, &task(), &WaitClock::default())
            .await
            .unwrap();
        let second = pipeline
            .validate(&workspace, &task(), &WaitClock::default())
            .await
            .unwrap();

        assert_eq!(typecheck(&first).status, ValidationStatus::Passed);
        assert!(typecheck(&second).timed_out(), "{second:?}");
    }

    #[tokio::test]
    async fn a_validation_waiting_for_the_slot_marks_its_wait() {
        let project = rust_project();
        let slot = tempfile::tempdir().unwrap();
        let pipeline = std::sync::Arc::new(
            CommandValidationPipeline::new(project.path().to_path_buf(), typecheck_only())
                .with_warm_slot(slot.path()),
        );
        let run = |pipeline: std::sync::Arc<CommandValidationPipeline>| async move {
            let waits = WaitClock::default();
            let report = pipeline
                .validate(&change(b"pub fn value() -> u8 { 2 }\n"), &task(), &waits)
                .await
                .unwrap();
            assert!(report.accepted(), "{report:?}");
            assert!(!waits.is_waiting());
            waits.waited()
        };

        let (left, right) = tokio::join!(run(pipeline.clone()), run(pipeline.clone()));

        assert!(
            left.max(right) > Duration::ZERO,
            "one validation waited for the other: {left:?} {right:?}"
        );
    }

    fn tests_only(timeout: Duration) -> ValidationConfig {
        ValidationConfig {
            run_typecheck: false,
            run_tests: true,
            timeout,
            cold_timeout: timeout,
            ..typecheck_only()
        }
    }

    fn check<'a>(report: &'a super::ValidationReport, name: &str) -> &'a super::ValidationResult {
        report
            .results
            .iter()
            .find(|result| result.check_name == name)
            .unwrap()
    }

    #[tokio::test]
    async fn a_soft_check_that_never_finishes_is_skipped_not_failed() {
        let project = rust_project();
        let pipeline = CommandValidationPipeline::new(
            project.path().to_path_buf(),
            tests_only(Duration::from_millis(1)),
        );

        let report = pipeline
            .validate(
                &change(b"pub fn value() -> u8 { 2 }\n"),
                &task(),
                &WaitClock::default(),
            )
            .await
            .unwrap();

        let tests = check(&report, "Tests");
        assert_eq!(tests.status, ValidationStatus::Skipped);
        assert!(tests.timed_out());
        assert!(
            tests
                .message
                .as_deref()
                .unwrap()
                .contains("not a verdict on the change"),
            "{tests:?}"
        );
        assert!(report.accepted(), "a timeout must not send the agent back");
        assert_eq!(
            koteli_core::verification::assess(&report.results).state,
            koteli_core::verification::VerificationState::Unknown,
            "a check that gave no verdict leaves the change unknown, not partial"
        );
    }

    #[tokio::test]
    async fn a_hard_check_that_never_finishes_fails_saying_validation_could_not_finish() {
        let project = rust_project();
        let config = ValidationConfig {
            timeout: Duration::from_millis(1),
            ..typecheck_only()
        };
        let pipeline = CommandValidationPipeline::new(project.path().to_path_buf(), config);

        let report = pipeline
            .validate(
                &change(b"pub fn value() -> u8 { 2 }\n"),
                &task(),
                &WaitClock::default(),
            )
            .await
            .unwrap();

        let typecheck = check(&report, "TypeCheck");
        assert_eq!(typecheck.status, ValidationStatus::Failed);
        assert!(typecheck.timed_out());
        assert_eq!(
            typecheck.message.as_deref(),
            Some("validation could not finish: did not finish within 0s (1 run)")
        );
    }

    #[tokio::test]
    async fn only_a_warm_slot_resumes_a_timed_out_check_and_only_twice() {
        let project = rust_project();
        let slot = tempfile::tempdir().unwrap();
        let pipeline = CommandValidationPipeline::new(
            project.path().to_path_buf(),
            tests_only(Duration::from_millis(1)),
        )
        .with_warm_slot(slot.path());

        let report = pipeline
            .validate(
                &change(b"pub fn value() -> u8 { 2 }\n"),
                &task(),
                &WaitClock::default(),
            )
            .await
            .unwrap();

        let tests = check(&report, "Tests");
        assert!(
            tests.message.as_deref().unwrap().contains("(3 runs)"),
            "{tests:?}"
        );
        assert!(slot.path().join("last-used").is_file());
    }

    #[test]
    fn idle_and_unmarked_slots_are_evicted_and_recent_ones_kept() {
        let runtime = tempfile::tempdir().unwrap();
        let slot = |name: &str, age: Option<Duration>, future: bool| {
            let path = runtime.path().join("project").join("validation").join(name);
            fs::create_dir_all(path.join("target")).unwrap();
            if let Some(age) = age {
                let mark = fs::File::create(path.join("last-used")).unwrap();
                let now = std::time::SystemTime::now();
                mark.set_modified(if future { now + age } else { now - age })
                    .unwrap();
            }
            path
        };
        let day = Duration::from_secs(24 * 60 * 60);
        let old = slot("slot-0", Some(day * 30), false);
        let recent = slot("slot-1", Some(day), false);
        let unmarked = slot("slot-2", None, false);
        let skewed = slot("slot-3", Some(day * 30), true);

        let mut evicted = super::evict_idle_slots(runtime.path(), day * 14);
        evicted.sort();

        assert_eq!(evicted, vec![old.clone(), unmarked.clone()]);
        assert!(!old.exists() && !unmarked.exists());
        assert!(recent.exists() && skewed.exists());
        assert!(super::evict_idle_slots(&runtime.path().join("absent"), day).is_empty());
    }

    #[tokio::test]
    async fn stale_overlay_hash_is_rejected_before_validation_commands() {
        let project = rust_project();
        let pipeline =
            CommandValidationPipeline::new(project.path().to_path_buf(), typecheck_only());
        let workspace = change(b"pub fn value() -> u8 { 2 }\n");
        fs::write(
            project.path().join("src/lib.rs"),
            b"pub fn value() -> u8 { 3 }\n",
        )
        .unwrap();

        let error = pipeline
            .validate(&workspace, &task(), &WaitClock::default())
            .await
            .unwrap_err();

        assert!(error.to_string().contains("base hash mismatch"));
        assert_eq!(
            fs::read(project.path().join("src/lib.rs")).unwrap(),
            b"pub fn value() -> u8 { 3 }\n"
        );
    }

    fn warm(project: &tempfile::TempDir, slot: &tempfile::TempDir) -> CommandValidationPipeline {
        CommandValidationPipeline::new(project.path().to_path_buf(), typecheck_only())
            .with_warm_slot(slot.path())
    }

    #[tokio::test]
    async fn a_change_check_reports_the_error_with_its_path() {
        use koteli_core::validation::ChangeCheck;
        let (project, slot) = (rust_project(), tempfile::tempdir().unwrap());
        let pipeline = warm(&project, &slot);

        let result = pipeline
            .check_change(&change(b"pub fn value() -> u8 { \"x\" }\n"), &task())
            .await
            .unwrap();

        assert_eq!(result.status, ValidationStatus::Failed, "{result:?}");
        let message = result.message.unwrap();
        assert!(message.contains("src/lib.rs:1:"), "{message}");
        assert!(message.contains("error"), "{message}");
        // A build that finished with errors still built every dependency.
        assert!(*pipeline.slot.as_ref().unwrap().built.lock().await);
    }

    #[tokio::test]
    async fn a_passing_change_check_leaves_the_slot_built() {
        use koteli_core::validation::ChangeCheck;
        let (project, slot) = (rust_project(), tempfile::tempdir().unwrap());
        let pipeline = warm(&project, &slot);

        let result = pipeline
            .check_change(&change(b"pub fn value() -> u8 { 2 }\n"), &task())
            .await
            .unwrap();

        assert_eq!(result.status, ValidationStatus::Passed, "{result:?}");
        assert!(result.run.is_some_and(|run| !run.timed_out));
        assert!(*pipeline.slot.as_ref().unwrap().built.lock().await);
        assert_eq!(
            fs::read(project.path().join("src/lib.rs")).unwrap(),
            b"pub fn value() -> u8 { 1 }\n"
        );
    }

    #[tokio::test]
    async fn a_change_check_builds_nothing_the_commit_would_refuse() {
        use koteli_core::validation::ChangeCheck;
        let (project, slot) = (rust_project(), tempfile::tempdir().unwrap());
        let pipeline = warm(&project, &slot);
        let outside = WorkspaceView::try_new(vec![FileChange {
            path: "build.rs".into(),
            old_hash: None,
            new_content: b"fn main() {}\n".to_vec(),
            change_type: ChangeType::Create,
        }])
        .unwrap();

        for (workspace, check) in [
            (
                change(b"pub fn value() -> u8 { unsafe { 2 } }\n"),
                "SourcePolicy",
            ),
            (outside, "Semantic"),
        ] {
            let result = pipeline.check_change(&workspace, &task()).await.unwrap();
            assert_eq!(result.check_name, check);
            assert!(result.is_failed() && result.run.is_none(), "{result:?}");
        }
        assert!(!slot.path().join("checkout").exists());
    }

    #[tokio::test]
    async fn a_change_check_gives_no_verdict_while_the_slot_stays_busy() {
        use koteli_core::validation::ChangeCheck;
        let (project, slot) = (rust_project(), tempfile::tempdir().unwrap());
        let mut pipeline = warm(&project, &slot);
        pipeline.slot.as_mut().unwrap().check_wait = Duration::from_millis(10);
        let _validating = pipeline.slot.as_ref().unwrap().built.lock().await;

        let result = pipeline
            .check_change(&change(b"pub fn value() -> u8 { 2 }\n"), &task())
            .await
            .unwrap();

        assert_eq!(result.status, ValidationStatus::Skipped, "{result:?}");
        assert!(result.message.unwrap().contains("busy"));
    }

    #[tokio::test]
    async fn a_change_check_skips_without_a_slot_or_a_cargo_project() {
        use koteli_core::validation::ChangeCheck;
        let project = rust_project();
        let cold = CommandValidationPipeline::new(project.path().to_path_buf(), typecheck_only());
        assert!(!cold.checks_changes());
        let result = cold
            .check_change(&change(b"pub fn value() -> u8 { 2 }\n"), &task())
            .await
            .unwrap();
        assert_eq!(result.status, ValidationStatus::Skipped);

        let notes = tempfile::tempdir().unwrap();
        fs::create_dir(notes.path().join("src")).unwrap();
        fs::write(
            notes.path().join("src/lib.rs"),
            b"pub fn value() -> u8 { 1 }\n",
        )
        .unwrap();
        let slot = tempfile::tempdir().unwrap();
        let result = warm(&notes, &slot)
            .check_change(&change(b"pub fn value() -> u8 { 2 }\n"), &task())
            .await
            .unwrap();
        assert_eq!(result.status, ValidationStatus::Skipped);
        assert!(result.message.unwrap().contains("Cargo.toml"));
    }

    #[test]
    fn credentials_are_kept_out_of_check_commands() {
        for name in [
            "ANTHROPIC_API_KEY",
            "openai_api_key",
            "GITHUB_TOKEN",
            "AWS_SECRET_ACCESS_KEY",
            "DB_PASSWORD",
            "SIGNING_KEY",
        ] {
            assert!(super::is_secret_env_name(name), "{name}");
        }
        for name in [
            "PATH",
            "HOME",
            "RUSTFLAGS",
            "CARGO_HOME",
            "CARGO_REGISTRY_TOKEN",
            "CARGO_REGISTRIES_CORP_TOKEN",
        ] {
            assert!(!super::is_secret_env_name(name), "{name}");
        }

        let mut command = tokio::process::Command::new("cargo");
        super::scrub_secrets(&mut command);
        let removed: Vec<_> = command
            .as_std()
            .get_envs()
            .filter(|(_, value)| value.is_none())
            .map(|(name, _)| name.to_string_lossy().into_owned())
            .collect();
        let expected: Vec<_> = std::env::vars_os()
            .filter_map(|(name, _)| name.into_string().ok())
            .filter(|name| super::is_secret_env_name(name))
            .collect();
        assert_eq!(removed.len(), expected.len(), "{removed:?}");
    }

    /// A container runtime stand-in: it records each call's arguments, one
    /// line per call, and exits with `code`, running nothing.
    #[cfg(unix)]
    struct RecordingRuntime {
        dir: tempfile::TempDir,
    }

    #[cfg(unix)]
    impl RecordingRuntime {
        fn exiting(code: i32) -> Self {
            Self::exiting_with(code, "")
        }

        /// Like [`Self::exiting`], printing `stderr` as the command's.
        fn exiting_with(code: i32, stderr: &str) -> Self {
            use std::os::unix::fs::PermissionsExt;
            let dir = tempfile::tempdir().unwrap();
            let script = dir.path().join("runtime");
            fs::write(dir.path().join("stderr"), stderr).unwrap();
            fs::write(
                &script,
                format!(
                    "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\ncat '{}' >&2\nexit {code}\n",
                    dir.path().join("calls.log").display(),
                    dir.path().join("stderr").display()
                ),
            )
            .unwrap();
            fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
            Self { dir }
        }

        fn runner(&self) -> crate::process::OciSandboxRunner {
            crate::process::OciSandboxRunner::with_executable(
                self.dir.path().join("runtime").to_string_lossy(),
                "local/rust:test",
            )
        }

        fn calls(&self) -> Vec<String> {
            fs::read_to_string(self.dir.path().join("calls.log"))
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect()
        }
    }

    #[cfg(unix)]
    fn cargo_checks() -> ValidationConfig {
        ValidationConfig {
            run_lint: true,
            run_tests: true,
            ..typecheck_only()
        }
    }

    #[cfg(unix)]
    fn result<'a>(
        report: &'a koteli_core::validation::ValidationReport,
        name: &str,
    ) -> &'a koteli_core::validation::ValidationResult {
        report
            .results
            .iter()
            .find(|result| result.check_name == name)
            .unwrap()
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn with_a_container_every_cargo_check_runs_in_it_after_a_host_fetch() {
        let project = rust_project();
        let slot = tempfile::tempdir().unwrap();
        let runtime = RecordingRuntime::exiting(0);
        let pipeline = CommandValidationPipeline::new(project.path().to_path_buf(), cargo_checks())
            .with_warm_slot(slot.path())
            .with_container(runtime.runner());

        let report = pipeline
            .validate(
                &change(b"pub fn value() -> u8 { 2 }\n"),
                &task(),
                &WaitClock::default(),
            )
            .await
            .unwrap();

        assert!(report.accepted(), "{report:?}");
        let calls = runtime.calls();
        assert_eq!(calls.len(), 3, "{calls:?}");
        for (call, command) in calls.iter().zip([
            "local/rust:test cargo check --workspace --quiet",
            "local/rust:test cargo clippy --workspace --quiet --no-deps -- -D warnings",
            "local/rust:test cargo test --workspace --quiet --no-fail-fast",
        ]) {
            assert!(call.ends_with(command), "{call}");
            for required in [
                "--network none",
                "--read-only",
                "--pull never",
                "dst=/workspace ",
                "dst=/target ",
                "dst=/cargo-home,ro",
                "--env CARGO_HOME=/cargo-home",
                "--env CARGO_TARGET_DIR=/target",
                "--env CARGO_NET_OFFLINE=true",
                "--env CARGO_TERM_COLOR=never",
                "--env TMPDIR=/target/tmp",
                "--user ",
            ] {
                assert!(call.contains(required), "missing {required}: {call}");
            }
            assert_eq!(
                call.matches("--env ").count(),
                5,
                "only the build's variables: {call}"
            );
        }
        // The fetch ran on the host (it locks the checkout's dependencies),
        // and nothing was built there: the runtime stand-in builds nothing.
        assert!(slot.path().join("checkout/Cargo.lock").is_file());
        assert!(!slot.path().join("target/debug").exists());
        assert!(pipeline.checks_changes());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_container_runtime_failure_fails_each_check_hard_and_builds_nothing_on_the_host() {
        let project = rust_project();
        let slot = tempfile::tempdir().unwrap();
        let runtime = RecordingRuntime::exiting(125);
        let pipeline = CommandValidationPipeline::new(project.path().to_path_buf(), cargo_checks())
            .with_warm_slot(slot.path())
            .with_container(runtime.runner());

        let report = pipeline
            .validate(
                &change(b"pub fn value() -> u8 { 2 }\n"),
                &task(),
                &WaitClock::default(),
            )
            .await
            .unwrap();

        assert!(!report.accepted());
        for name in ["TypeCheck", "Lint", "Tests"] {
            let check = result(&report, name);
            assert_eq!(check.status, ValidationStatus::Failed, "{check:?}");
            assert!(check.is_hard, "{check:?}");
            assert!(
                check
                    .message
                    .as_deref()
                    .unwrap_or_default()
                    .contains("container runtime failed"),
                "{check:?}"
            );
        }
        assert!(!slot.path().join("target/debug").exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_dependency_that_cannot_be_fetched_fails_typecheck_and_starts_no_container() {
        let project = rust_project();
        fs::write(
            project.path().join("Cargo.toml"),
            "[package]\nname = \"validation-fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\nabsent = { path = \"absent\" }\n",
        )
        .unwrap();
        let slot = tempfile::tempdir().unwrap();
        let runtime = RecordingRuntime::exiting(0);
        let pipeline = CommandValidationPipeline::new(project.path().to_path_buf(), cargo_checks())
            .with_warm_slot(slot.path())
            .with_container(runtime.runner());

        let report = pipeline
            .validate(
                &change(b"pub fn value() -> u8 { 2 }\n"),
                &task(),
                &WaitClock::default(),
            )
            .await
            .unwrap();

        let typecheck = result(&report, "TypeCheck");
        assert_eq!(typecheck.status, ValidationStatus::Failed);
        assert!(typecheck.is_hard);
        assert!(
            typecheck
                .message
                .as_deref()
                .unwrap_or_default()
                .contains("dependencies could not be fetched"),
            "{typecheck:?}"
        );
        assert_eq!(result(&report, "Tests").status, ValidationStatus::Skipped);
        assert!(runtime.calls().is_empty(), "{:?}", runtime.calls());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_fetch_ignores_cargo_configuration_the_change_wrote() {
        let project = rust_project();
        let slot = tempfile::tempdir().unwrap();
        let runtime = RecordingRuntime::exiting(0);
        let pipeline =
            CommandValidationPipeline::new(project.path().to_path_buf(), typecheck_only())
                .with_warm_slot(slot.path())
                .with_container(runtime.runner());
        let workspace = WorkspaceView::try_new(vec![FileChange {
            path: ".cargo/config.toml".into(),
            old_hash: None,
            new_content: b"this is [[[ not configuration\n".to_vec(),
            change_type: ChangeType::Create,
        }])
        .unwrap();

        let report = pipeline
            .validate(&workspace, &task(), &WaitClock::default())
            .await
            .unwrap();

        assert_eq!(
            result(&report, "TypeCheck").status,
            ValidationStatus::Passed,
            "{report:?}"
        );
        assert!(slot.path().join("checkout/.cargo/config.toml").is_file());
        assert_eq!(runtime.calls().len(), 1);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn container_validation_without_a_slot_fails_and_starts_no_container() {
        let project = rust_project();
        let runtime = RecordingRuntime::exiting(0);
        let pipeline =
            CommandValidationPipeline::new(project.path().to_path_buf(), typecheck_only())
                .with_container(runtime.runner());

        let report = pipeline
            .validate(
                &change(b"pub fn value() -> u8 { 2 }\n"),
                &task(),
                &WaitClock::default(),
            )
            .await
            .unwrap();

        let typecheck = result(&report, "TypeCheck");
        assert_eq!(typecheck.status, ValidationStatus::Failed);
        assert!(
            typecheck
                .message
                .as_deref()
                .unwrap_or_default()
                .contains("warm validation slot"),
            "{typecheck:?}"
        );
        assert!(runtime.calls().is_empty());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_change_check_builds_in_the_container_after_a_host_fetch() {
        use koteli_core::validation::ChangeCheck;
        let project = rust_project();
        let slot = tempfile::tempdir().unwrap();
        let runtime = RecordingRuntime::exiting_with(
            101,
            "src/lib.rs:1:24: error[E0308]: mismatched types\n",
        );
        let pipeline =
            CommandValidationPipeline::new(project.path().to_path_buf(), typecheck_only())
                .with_warm_slot(slot.path())
                .with_container(runtime.runner());

        let checked = pipeline
            .check_change(&change(b"pub fn value() -> u8 { \"x\" }\n"), &task())
            .await
            .unwrap();

        assert_eq!(checked.status, ValidationStatus::Failed, "{checked:?}");
        assert!(
            checked
                .message
                .as_deref()
                .unwrap_or_default()
                .contains("error[E0308]"),
            "{checked:?}"
        );
        let calls = runtime.calls();
        assert_eq!(calls.len(), 1, "{calls:?}");
        for required in [
            "--network none",
            "--pull never",
            "dst=/cargo-home,ro",
            "local/rust:test cargo check --workspace --quiet --message-format=short",
        ] {
            assert!(
                calls[0].contains(required),
                "missing {required}: {}",
                calls[0]
            );
        }
        assert!(slot.path().join("checkout/Cargo.lock").is_file());
        assert!(!slot.path().join("target/debug").exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_container_that_cannot_run_a_change_check_gives_no_verdict() {
        use koteli_core::validation::ChangeCheck;
        let project = rust_project();
        let slot = tempfile::tempdir().unwrap();
        let runtime = RecordingRuntime::exiting(125);
        let pipeline =
            CommandValidationPipeline::new(project.path().to_path_buf(), typecheck_only())
                .with_warm_slot(slot.path())
                .with_container(runtime.runner());

        let checked = pipeline
            .check_change(&change(b"pub fn value() -> u8 { 2 }\n"), &task())
            .await
            .unwrap();

        assert_eq!(checked.status, ValidationStatus::Skipped, "{checked:?}");
        assert!(
            checked
                .message
                .as_deref()
                .unwrap_or_default()
                .contains("container runtime failed"),
            "{checked:?}"
        );
        assert!(!slot.path().join("target/debug").exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_change_check_reports_a_dependency_it_cannot_fetch() {
        use koteli_core::validation::ChangeCheck;
        let project = rust_project();
        fs::write(
            project.path().join("Cargo.toml"),
            "[package]\nname = \"validation-fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\nabsent = { path = \"absent\" }\n",
        )
        .unwrap();
        let slot = tempfile::tempdir().unwrap();
        let runtime = RecordingRuntime::exiting(0);
        let pipeline =
            CommandValidationPipeline::new(project.path().to_path_buf(), typecheck_only())
                .with_warm_slot(slot.path())
                .with_container(runtime.runner());

        let checked = pipeline
            .check_change(&change(b"pub fn value() -> u8 { 2 }\n"), &task())
            .await
            .unwrap();

        assert_eq!(checked.status, ValidationStatus::Failed, "{checked:?}");
        assert!(
            checked
                .message
                .as_deref()
                .unwrap_or_default()
                .contains("dependencies could not be fetched"),
            "{checked:?}"
        );
        assert!(runtime.calls().is_empty(), "{:?}", runtime.calls());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_start_up_probe_asks_the_image_for_cargo_and_clippy() {
        let project = rust_project();
        let working = RecordingRuntime::exiting(0);
        let pipeline =
            CommandValidationPipeline::new(project.path().to_path_buf(), typecheck_only())
                .with_container(working.runner());
        pipeline.check_container().await.unwrap();
        let calls = working.calls();
        assert!(
            calls[0].ends_with("local/rust:test cargo --version"),
            "{calls:?}"
        );
        assert!(
            calls[1].ends_with("local/rust:test cargo clippy --version"),
            "{calls:?}"
        );
        assert!(calls.iter().all(|call| call.contains("--network none")));

        let missing = RecordingRuntime::exiting(127);
        let error = CommandValidationPipeline::new(project.path().to_path_buf(), typecheck_only())
            .with_container(missing.runner())
            .check_container()
            .await
            .unwrap_err();
        assert!(error.contains("cannot run `cargo --version`"), "{error}");
    }
}
