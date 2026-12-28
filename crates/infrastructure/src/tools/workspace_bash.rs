use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use koteli_core::audit::DecisionRecorder;
use koteli_core::repository::{Repository, WorkspaceRepository};
use koteli_core::tool::{Tool, ToolCall, ToolDef, ToolOutputSink, ToolResult};
use koteli_shared::event::{
    DecidedBy, DecisionAction, DecisionOutcome, DecisionPoint, SecurityDecision,
};
use serde_json::{Value, json};

use crate::process::{
    CommandPolicy, OciSandboxRunner, ProcessError, ProcessOutput, ProcessRunner, ShellPolicy,
};
use crate::project_path::ProjectPathResolver;
use koteli_core::repository::{content_hash, validate_workspace_path};
use koteli_core::turn_checks::{TurnCheckRun, TurnChecks};
use koteli_core::turn_ledger::TurnLedger;
use koteli_shared::error::RepoError;

use crate::repository::{
    ProjectSnapshots, SNAPSHOT_NEW_FILE_BYTES, SNAPSHOT_PRUNE_AGE, SnapshotTree,
};

use super::AgentIgnorePolicy;
use super::render_process_output;

/// OCI-backed shell tool whose filesystem changes are reconciled into the
/// same per-turn overlay used by repository file tools.
pub struct WorkspaceBash {
    executor: WorkspaceExecutor,
    /// Interactive capability for this turn, or `None` when the turn did not
    /// request an interactive shell. Only host mode uses it.
    interactive: Option<super::InteractiveTurn>,
    /// Who is told of the files a command showed whole.
    shown: Option<ShownWhole>,
}

/// Hears of a project file that a command showed whole: its path below the
/// turn root, and its content once the command has ended.
pub type ShownWhole = Arc<dyn Fn(&Path, &[u8]) + Send + Sync>;

/// What a [`WorkspaceExecutor`] runs.
pub enum Invocation {
    /// A command line for the platform shell (`/bin/sh -lc` in OCI).
    Shell(String),
    /// A bare program name and its arguments, passed as argv with no shell.
    Program { program: String, args: Vec<String> },
    /// One of the project's checks: as `Program`, and on the host with
    /// credentials kept out of its environment, as the validation's own
    /// host checks run (ADR-0025 Decision 5).
    Check { program: String, args: Vec<String> },
}

/// Runs a process in a private copy of a turn's workspace and stages the
/// files it changed back into that workspace's overlay.
///
/// WHY shared: `bash` and operator-declared command tools must stage
/// changes the same way, so a turn's commit and `/undo` cover both.
pub struct WorkspaceExecutor {
    workspace: Arc<WorkspaceRepository>,
    policy: Arc<AgentIgnorePolicy>,
    runner: WorkspaceShellRunner,
    /// Where policy refusals are recorded for the audit trail, when the
    /// caller knows whom the run serves.
    recorder: Option<DecisionRecorder>,
    /// Where a run of one of the project's validation commands is kept as a
    /// check of the turn's change (I-081 S3).
    checks: Option<Arc<TurnChecks>>,
    /// The only files a run may change, when it is limited (a change agent's
    /// part, ADR-0024 Decision 4); `None` lets it change any file.
    write_scope: Option<BTreeSet<PathBuf>>,
    /// Where a limited run in place names the files it changed outside
    /// `write_scope`, which it keeps (I-098 S7).
    kept_outside: Option<KeptOutside>,
}

/// The files a change agent's commands in place changed outside its part,
/// kept on disk and in the turn's `/undo`, for the agent call's result.
///
/// WHY kept and not put back (I-098 S7, the user's choice): a command's
/// before and after snapshots also hold what the user or another
/// conversation saved while it ran, and putting those back reverted their
/// work with no record of it.
#[derive(Clone, Default)]
pub struct KeptOutside(Arc<std::sync::Mutex<BTreeSet<PathBuf>>>);

impl KeptOutside {
    fn extend(&self, paths: impl IntoIterator<Item = PathBuf>) {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .extend(paths);
    }

    /// The files named so far, project-relative with `/`, sorted.
    pub fn paths(&self) -> Vec<String> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .map(|path| path.to_string_lossy().replace('\\', "/"))
            .collect()
    }
}

enum WorkspaceShellRunner {
    /// In a container, on a filtered copy whose changes are staged, or,
    /// with a place, written to the project when the command ends
    /// (ADR-0025 Decision 1).
    Oci(OciSandboxRunner, Option<InPlace>),
    UntrustedHost,
    InPlace(InPlace),
}

/// What a run in the turn's own directory needs (ADR-0025 Decisions 1–3):
/// the command sees the project as it is, its `.git` and build output
/// included, and what it changes lands there at once.
#[derive(Clone)]
pub struct InPlace {
    root: PathBuf,
    ledger: Arc<TurnLedger>,
    /// The turn root's snapshots, or `None` without `git`: a command's
    /// changes are then not known, so neither kept for `/undo` nor held to
    /// an agent's files.
    snapshots: Option<Arc<ProjectSnapshots>>,
    /// The snapshot before the command running now, if one is.
    ///
    /// WHY kept outside the run: a stopped turn drops its running command,
    /// and the turn's end records what it changed from here
    /// ([`Self::settle_interrupted`]). One slot is enough, since the ledger's
    /// hold lets one command of a turn run at a time.
    running: Arc<std::sync::Mutex<Option<SnapshotTree>>>,
}

/// What a command whose changes are not known says (ADR-0025 Decision 3).
const UNTRACKED: &str =
    "git is not on the PATH, so /undo cannot take back what this command changed";

/// What `/undo` names for such a command (I-098 S7).
const UNTAKEN_WITHOUT_GIT: &str = "what its commands changed, as git is not on the PATH";

impl InPlace {
    /// Runs in `root`, recording changes in `ledger` from `snapshots`.
    pub fn new(
        root: PathBuf,
        ledger: Arc<TurnLedger>,
        snapshots: Option<Arc<ProjectSnapshots>>,
    ) -> Self {
        Self {
            root,
            ledger,
            snapshots,
            running: Arc::default(),
        }
    }

    /// Record what a command dropped while it ran (a stopped turn) changed,
    /// as far as the project shows now; nothing when none was running.
    pub async fn settle_interrupted(&self) {
        let before = self
            .running
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        let (Some(before), Some(snapshots)) = (before, &self.snapshots) else {
            return;
        };
        let _changing = self.ledger.hold().await;
        if let Err(error) = record_changes(snapshots, &self.ledger, &before, None).await {
            tracing::warn!(%error, "cannot record what a stopped command changed; /undo will not take it back");
            self.ledger.note_untaken(format!(
                "what the command the turn's stop ended changed ({error})"
            ));
        }
    }

    /// The turn's end: record what a command the turn's stop dropped
    /// changed, then prune the snapshots no command needs any more
    /// ([`SNAPSHOT_PRUNE_AGE`]; I-098 S7).
    pub async fn end_turn(&self) {
        self.settle_interrupted().await;
        if let Some(snapshots) = &self.snapshots
            && let Err(error) = snapshots.prune(SNAPSHOT_PRUNE_AGE).await
        {
            tracing::warn!(%error, "cannot prune the project's snapshots");
        }
    }

    fn set_running(&self, tree: Option<SnapshotTree>) {
        *self
            .running
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = tree;
    }
}

/// Record in `ledger` each file that differs between `before` and the
/// project now (or `after`, when taken already); the changed paths.
async fn record_changes(
    snapshots: &ProjectSnapshots,
    ledger: &TurnLedger,
    before: &SnapshotTree,
    after: Option<SnapshotTree>,
) -> Result<Vec<PathBuf>, String> {
    let after = match after {
        Some(after) => after,
        None => snapshots
            .snapshot()
            .await
            .map_err(|error| error.to_string())?,
    };
    let changes = snapshots
        .changes(before, &after)
        .await
        .map_err(|error| error.to_string())?;
    ledger.note_made_dirs(after.dirs_made_since(before));
    let mut paths = Vec::with_capacity(changes.len());
    for (path, _) in changes {
        // WHY not recorded: its earlier content is in no snapshot, so an
        // undo would remove a file it cannot put back.
        if before.left_out(&path) {
            continue;
        }
        let earlier = snapshots
            .read(before, &path)
            .await
            .map_err(|error| error.to_string())?;
        let now = snapshots
            .read(&after, &path)
            .await
            .map_err(|error| error.to_string())?;
        ledger.record_dated(&path, earlier, before.date_of(&path), now);
        paths.push(path);
    }
    Ok(paths)
}

/// A finished command and any staging problems.
///
/// WHY: a command can succeed while a build artifact disappears before it is
/// staged. The model still needs the command's output, so the two are reported
/// together instead of replacing the output with a staging error.
pub struct Executed {
    pub output: ProcessOutput,
    pub staging_warnings: Vec<String>,
}

impl WorkspaceBash {
    pub fn new(
        workspace: Arc<WorkspaceRepository>,
        policy: Arc<AgentIgnorePolicy>,
        runner: OciSandboxRunner,
    ) -> Self {
        Self {
            executor: WorkspaceExecutor::oci(workspace, policy, runner),
            interactive: None,
            shown: None,
        }
    }

    pub fn untrusted_host(
        workspace: Arc<WorkspaceRepository>,
        policy: Arc<AgentIgnorePolicy>,
    ) -> Self {
        Self {
            executor: WorkspaceExecutor::untrusted_host(workspace, policy),
            interactive: None,
            shown: None,
        }
    }

    /// `bash` in the project itself; see [`InPlace`].
    /// As [`Self::new`], what a command changes written to the project
    /// when it ends ([`WorkspaceExecutor::oci_in_place`]).
    pub fn oci_in_place(
        workspace: Arc<WorkspaceRepository>,
        policy: Arc<AgentIgnorePolicy>,
        runner: OciSandboxRunner,
        place: InPlace,
    ) -> Self {
        Self {
            executor: WorkspaceExecutor::oci_in_place(workspace, policy, runner, place),
            interactive: None,
            shown: None,
        }
    }

    pub fn in_place(
        workspace: Arc<WorkspaceRepository>,
        policy: Arc<AgentIgnorePolicy>,
        place: InPlace,
        interactive: Option<super::InteractiveTurn>,
    ) -> Self {
        Self {
            executor: WorkspaceExecutor::in_place(workspace, policy, place),
            interactive,
            shown: None,
        }
    }

    /// Host-mode bash that may run interactively when the turn declared the
    /// capability.
    pub fn untrusted_host_interactive(
        workspace: Arc<WorkspaceRepository>,
        policy: Arc<AgentIgnorePolicy>,
        interactive: super::InteractiveTurn,
    ) -> Self {
        Self {
            executor: WorkspaceExecutor::untrusted_host(workspace, policy),
            interactive: Some(interactive),
            shown: None,
        }
    }

    /// Record this tool's policy refusals with `recorder`.
    pub fn with_recorder(mut self, recorder: DecisionRecorder) -> Self {
        self.executor = self.executor.with_recorder(recorder);
        self
    }

    /// Keep this tool's runs of the project's validation commands in
    /// `checks`.
    pub fn with_checks(mut self, checks: Arc<TurnChecks>) -> Self {
        self.executor = self.executor.with_checks(checks);
        self
    }

    /// Let a command change only `files`; see
    /// [`WorkspaceExecutor::with_write_scope`].
    pub fn with_write_scope(mut self, files: impl IntoIterator<Item = PathBuf>) -> Self {
        self.executor = self.executor.with_write_scope(files);
        self
    }

    /// Name in `kept` what a limited command in place changed outside its
    /// files; see [`WorkspaceExecutor::with_kept_outside`].
    pub fn with_kept_outside(mut self, kept: KeptOutside) -> Self {
        self.executor = self.executor.with_kept_outside(kept);
        self
    }

    /// Tell `shown` of each project file a command showed whole.
    pub fn with_shown(mut self, shown: ShownWhole) -> Self {
        self.shown = Some(shown);
        self
    }
}

impl WorkspaceExecutor {
    /// Run in the OCI sandbox `runner` describes.
    pub fn oci(
        workspace: Arc<WorkspaceRepository>,
        policy: Arc<AgentIgnorePolicy>,
        runner: OciSandboxRunner,
    ) -> Self {
        Self {
            workspace,
            policy,
            runner: WorkspaceShellRunner::Oci(runner, None),
            recorder: None,
            checks: None,
            write_scope: None,
            kept_outside: None,
        }
    }

    /// As [`Self::oci`], what a command changes in its copy written to the
    /// project when it ends and recorded in `place`'s ledger.
    pub fn oci_in_place(
        workspace: Arc<WorkspaceRepository>,
        policy: Arc<AgentIgnorePolicy>,
        runner: OciSandboxRunner,
        place: InPlace,
    ) -> Self {
        Self {
            workspace,
            policy,
            runner: WorkspaceShellRunner::Oci(runner, Some(place)),
            recorder: None,
            checks: None,
            write_scope: None,
            kept_outside: None,
        }
    }

    /// Run on the host, with the daemon's privileges.
    pub fn untrusted_host(
        workspace: Arc<WorkspaceRepository>,
        policy: Arc<AgentIgnorePolicy>,
    ) -> Self {
        Self {
            workspace,
            policy,
            runner: WorkspaceShellRunner::UntrustedHost,
            recorder: None,
            checks: None,
            write_scope: None,
            kept_outside: None,
        }
    }

    /// Run in the project itself; see [`InPlace`]. `workspace` is only read.
    pub fn in_place(
        workspace: Arc<WorkspaceRepository>,
        policy: Arc<AgentIgnorePolicy>,
        place: InPlace,
    ) -> Self {
        Self {
            workspace,
            policy,
            runner: WorkspaceShellRunner::InPlace(place),
            recorder: None,
            checks: None,
            write_scope: None,
            kept_outside: None,
        }
    }

    /// Where this executor records policy refusals, when it does; the
    /// command tools that run through it record theirs there too.
    pub fn recorder(&self) -> Option<&DecisionRecorder> {
        self.recorder.as_ref()
    }

    /// Whether one of `words` names a path the agent policy hides, `.git/`
    /// among them, read from the turn root and from `workdir`; the risk
    /// check asks before such a command (ADR-0025 Decision 6). Never in a
    /// container, whose filtered copy holds no hidden path.
    pub fn names_hidden_path<'a>(
        &self,
        words: impl IntoIterator<Item = &'a str>,
        workdir: Option<&str>,
    ) -> bool {
        match self.runner {
            WorkspaceShellRunner::Oci(..) => false,
            WorkspaceShellRunner::UntrustedHost | WorkspaceShellRunner::InPlace(_) => {
                names_hidden_path(&self.policy, words, workdir)
            }
        }
    }

    /// Record policy refusals with `recorder` as `shell_policy` decisions.
    pub fn with_recorder(mut self, recorder: DecisionRecorder) -> Self {
        self.recorder = Some(recorder);
        self
    }

    /// Keep each run whose command line is one of `checks`' validation
    /// commands, with the hashes of the files it ran on (I-081 S3).
    pub fn with_checks(mut self, checks: Arc<TurnChecks>) -> Self {
        self.checks = Some(checks);
        self
    }

    /// Let a run change only `files`, workspace-relative: a run on a copy
    /// (staged, or `oci`) that changed any other file keeps none of its
    /// changes, and its warning names the files, while its output is kept. A
    /// run in place keeps what changed and its warning names the files
    /// outside `files` ([`Self::with_kept_outside`]).
    ///
    /// WHY all or none: a command's changes are one effect, and staging only
    /// the allowed ones could leave a half-made change; WHY checked here,
    /// against the run's own copy: what another agent stages meanwhile is
    /// never mistaken for this command's (ADR-0024 Decision 4).
    pub fn with_write_scope(mut self, files: impl IntoIterator<Item = PathBuf>) -> Self {
        self.write_scope = Some(files.into_iter().collect());
        self
    }

    /// Name in `kept` each file a limited run in place changed outside its
    /// files. In place nothing is put back: the run's changes stay, in the
    /// turn's `/undo`, and its result names those outside its files.
    pub fn with_kept_outside(mut self, kept: KeptOutside) -> Self {
        self.kept_outside = Some(kept);
        self
    }

    /// Record `error` when the policy refused the run before it started.
    ///
    /// WHY the subject is `bash` or the program name: the command line and
    /// argument values never enter the audit trail.
    async fn record_refusal(&self, subject: &str, error: &ProcessError) {
        let Some(recorder) = &self.recorder else {
            return;
        };
        // WHY a path point: the workdir is a path the model gave; the
        // record names it, as every `project_path` record names its path.
        if let ProcessError::InvalidWorkdir(path_error) = error {
            if let Some((path, reason)) = path_error.policy_refusal() {
                let decision = SecurityDecision::new(
                    DecisionOutcome::Denied,
                    DecisionPoint::ProjectPath,
                    DecidedBy::Policy,
                    path.to_string_lossy(),
                    DecisionAction::Run,
                )
                .with_reason(reason);
                recorder.record(decision).await;
            }
            return;
        }
        let Some(reason) = error.policy_refusal() else {
            return;
        };
        let decision = SecurityDecision::new(
            DecisionOutcome::Denied,
            DecisionPoint::ShellPolicy,
            DecidedBy::Policy,
            subject,
            DecisionAction::Run,
        )
        .with_reason(reason);
        recorder.record(decision).await;
    }

    /// Whether processes run in the OCI sandbox rather than on the host.
    pub fn is_sandboxed(&self) -> bool {
        matches!(self.runner, WorkspaceShellRunner::Oci(..))
    }

    /// Whether what a run changes is written to the project rather than
    /// staged for the turn.
    pub fn writes_in_place(&self) -> bool {
        matches!(
            self.runner,
            WorkspaceShellRunner::InPlace(_) | WorkspaceShellRunner::Oci(_, Some(_))
        )
    }

    /// Run `invocation` in a fresh copy of the workspace and stage what it
    /// changed. A nonzero exit is output, not an error.
    pub async fn execute(
        &self,
        invocation: Invocation,
        workdir: Option<&Path>,
        timeout: Duration,
    ) -> Result<ProcessOutput, String> {
        let executed = self
            .execute_with_staging(invocation, workdir, timeout, None, None)
            .await?;
        Self::output_or_staging_error(executed)
    }

    /// [`Self::execute`], reporting output to `sink` while it runs.
    pub async fn execute_streaming(
        &self,
        invocation: Invocation,
        workdir: Option<&Path>,
        timeout: Duration,
        sink: Arc<dyn ToolOutputSink>,
    ) -> Result<ProcessOutput, String> {
        let executed = self
            .execute_with_staging(invocation, workdir, timeout, Some(sink), None)
            .await?;
        Self::output_or_staging_error(executed)
    }

    /// Run and return the command output together with any staging problems.
    ///
    /// The model-facing `bash` tool uses this so a successful command's output
    /// is not lost when an ignored build artifact vanishes during reconcile.
    ///
    /// `input` is an optional line feed for an interactive host-mode shell
    /// call. Each received line is typed into the command's terminal followed
    /// by a newline. OCI mode does not yet support interactive input and
    /// returns an error when `input` is provided.
    pub async fn execute_with_staging(
        &self,
        invocation: Invocation,
        workdir: Option<&Path>,
        timeout: Duration,
        sink: Option<Arc<dyn ToolOutputSink>>,
        input: Option<std::sync::mpsc::Receiver<String>>,
    ) -> Result<Executed, String> {
        let subject = match &invocation {
            Invocation::Shell(_) => "bash".to_owned(),
            Invocation::Program { program, .. } | Invocation::Check { program, .. } => {
                program.clone()
            }
        };
        if let WorkspaceShellRunner::InPlace(place) = &self.runner {
            return self
                .execute_in_place(place, &subject, invocation, workdir, timeout, sink, input)
                .await;
        }
        // WHY only at the turn's root: validation runs there, and the same
        // command in a subdirectory checks something else.
        let check =
            self.checks
                .as_ref()
                .filter(|_| workdir.is_none())
                .and_then(|checks| {
                    let line = match &invocation {
                        Invocation::Shell(command) => command.trim().to_owned(),
                        Invocation::Program { program, args }
                        | Invocation::Check { program, args } => std::iter::once(program.as_str())
                            .chain(args.iter().map(String::as_str))
                            .collect::<Vec<_>>()
                            .join(" "),
                    };
                    checks
                        .check_of(&line)
                        .map(|check| (checks.clone(), check.to_owned(), line))
                });
        let materialization = tempfile::tempdir().map_err(|error| error.to_string())?;
        let baseline = self.materialize(materialization.path()).await?;
        // WHY the bytes before the run: they are what it checked; what it
        // changes is staged after, like any other edit.
        let seen: Option<HashMap<String, String>> = check.as_ref().map(|_| {
            baseline
                .iter()
                .map(|(path, content)| {
                    (
                        path.to_string_lossy().replace('\\', "/"),
                        content_hash(content),
                    )
                })
                .collect()
        });
        let result = match (&self.runner, invocation) {
            (WorkspaceShellRunner::Oci(runner, _), Invocation::Shell(command)) => {
                if input.is_some() {
                    return Err("interactive bash is not available in OCI mode yet".into());
                }
                match sink.as_deref() {
                    Some(sink) => {
                        runner
                            .run_streaming(materialization.path(), &command, workdir, timeout, sink)
                            .await
                    }
                    None => {
                        runner
                            .run(materialization.path(), &command, workdir, timeout)
                            .await
                    }
                }
            }
            // WHY a check as any program: the container holds no host
            // variable to keep out.
            (
                WorkspaceShellRunner::Oci(runner, _),
                Invocation::Program { program, args } | Invocation::Check { program, args },
            ) => {
                runner
                    .run_program(materialization.path(), &program, &args, workdir, timeout)
                    .await
            }
            (WorkspaceShellRunner::UntrustedHost, invocation) => {
                Self::run_on_host(
                    materialization.path(),
                    self.policy.root(),
                    invocation,
                    workdir,
                    timeout,
                    sink,
                    input,
                )
                .await?
            }
            // INVARIANT: an in-place run returned above, before any copy.
            (WorkspaceShellRunner::InPlace(_), _) => {
                return Err("an in-place run reached the copy's runner".into());
            }
        };
        let output = match result {
            Ok(output) => output,
            Err(error) => {
                self.record_refusal(&subject, &error).await;
                return Err(error.to_string());
            }
        };
        if let (Some((checks, check, command)), Some(files)) = (check, seen) {
            tracing::info!(%check, exit_code = output.exit_code, "a chat turn ran a validation command");
            checks.record(TurnCheckRun {
                check,
                command,
                exit_code: output.exit_code,
                files,
            });
        }
        let staging_warnings = match self.reconcile(materialization.path(), baseline).await {
            Ok(warnings) => warnings,
            Err(error) => vec![format!("failed to stage sandbox changes: {error}")],
        };
        Ok(Executed {
            output,
            staging_warnings,
        })
    }

    /// Run `invocation` on the host in `root`, `project` itself or a copy of
    /// it. The outer error is a run that could not be set up; the inner one
    /// the process's own.
    async fn run_on_host(
        root: &Path,
        project: &Path,
        invocation: Invocation,
        workdir: Option<&Path>,
        timeout: Duration,
        sink: Option<Arc<dyn ToolOutputSink>>,
        input: Option<std::sync::mpsc::Receiver<String>>,
    ) -> Result<Result<ProcessOutput, ProcessError>, String> {
        let paths = ProjectPathResolver::new(root).map_err(|error| error.to_string())?;
        Ok(match invocation {
            Invocation::Shell(command) => {
                let runner = ProcessRunner::new_shell(
                    paths,
                    ShellPolicy::development_tools()
                        .with_sandbox(false)
                        .keeping(project),
                );
                match (sink, input) {
                    (Some(sink), Some(input)) => {
                        runner
                            .run_shell_interactive_streaming(
                                command.clone(),
                                workdir,
                                timeout,
                                sink,
                                input,
                            )
                            .await
                    }
                    (Some(sink), None) => {
                        runner
                            .run_shell_streaming(&command, workdir, timeout, sink)
                            .await
                    }
                    (None, None) => runner.run_shell(&command, workdir, timeout).await,
                    (None, Some(_)) => {
                        return Err("interactive input requires streamed output".into());
                    }
                }
            }
            Invocation::Program { program, args } => {
                ProcessRunner::new(paths, CommandPolicy::single_program(&program))
                    .run(&program, &args, workdir, timeout)
                    .await
            }
            // WHY the caller's limit: a project's first build may take
            // longer than a command tool's.
            Invocation::Check { program, args } => {
                ProcessRunner::new(
                    paths,
                    CommandPolicy::single_program(&program).with_max_timeout(timeout),
                )
                .with_check_env()
                .run(&program, &args, workdir, timeout)
                .await
            }
        })
    }

    /// Run in the project itself, a snapshot before and after: what the run
    /// changed goes to the turn's ledger, or, for an agent's run that
    /// changed a file outside its part, back to what it was.
    #[allow(clippy::too_many_arguments)]
    async fn execute_in_place(
        &self,
        place: &InPlace,
        subject: &str,
        invocation: Invocation,
        workdir: Option<&Path>,
        timeout: Duration,
        sink: Option<Arc<dyn ToolOutputSink>>,
        input: Option<std::sync::mpsc::Receiver<String>>,
    ) -> Result<Executed, String> {
        // INVARIANT: held until the snapshot after, so the two snapshots
        // differ only by this run's changes (see `TurnLedger::hold`).
        let changing = place.ledger.hold().await;
        let before = match &place.snapshots {
            Some(snapshots) => match snapshots.snapshot().await {
                Ok(tree) => Some(tree),
                // WHY refused: an agent's run is held to its part's files
                // (ADR-0024 Decision 4), and without a snapshot nothing could
                // put back what it changed outside them.
                Err(error) if self.write_scope.is_some() => {
                    return Err(format!(
                        "this command did not run: what it changes could not be held to this \
                         agent's files ({error})"
                    ));
                }
                Err(error) => {
                    tracing::warn!(%error, "cannot snapshot the project before a command");
                    None
                }
            },
            None if self.write_scope.is_some() => {
                return Err(
                    "this command did not run: holding it to this agent's files needs git on \
                     the PATH"
                        .into(),
                );
            }
            None => None,
        };
        // WHY noted: a command may change files no snapshot holds, which
        // `/undo` then says it cannot take back (I-098 S7).
        place.ledger.note_command();
        place.set_running(before.clone());
        let result = Self::run_on_host(
            &place.root,
            &place.root,
            invocation,
            workdir,
            timeout,
            sink,
            input,
        )
        .await;
        place.set_running(None);
        // WHY settled whatever the run's result: a command that timed out
        // may have changed files before it was killed.
        let warnings = match (&place.snapshots, &before) {
            (Some(snapshots), Some(before)) => {
                match self.settle_in_place(place, snapshots, before).await {
                    Ok(warnings) => warnings,
                    Err(error) => {
                        place
                            .ledger
                            .note_untaken(format!("what a command changed ({error})"));
                        vec![format!(
                            "/undo cannot take back what this command changed: {error}"
                        )]
                    }
                }
            }
            (Some(_), None) => {
                place.ledger.note_untaken(
                    "what a command changed, as the project could not be snapshotted before it \
                     ran",
                );
                vec![
                    "/undo cannot take back what this command changed: the project could not be \
                     snapshotted before it ran"
                        .into(),
                ]
            }
            (None, _) => {
                place.ledger.note_untaken(UNTAKEN_WITHOUT_GIT);
                vec![UNTRACKED.into()]
            }
        };
        drop(changing);
        place.ledger.flush().await;
        let output = match result? {
            Ok(output) => output,
            Err(error) => {
                self.record_refusal(subject, &error).await;
                let mut message = error.to_string();
                for warning in &warnings {
                    message.push('\n');
                    message.push_str(warning);
                }
                return Err(message);
            }
        };
        Ok(Executed {
            output,
            staging_warnings: warnings,
        })
    }

    async fn settle_in_place(
        &self,
        place: &InPlace,
        snapshots: &ProjectSnapshots,
        before: &SnapshotTree,
    ) -> Result<Vec<String>, String> {
        let after = snapshots
            .snapshot()
            .await
            .map_err(|error| error.to_string())?;
        let left_out = after.left_out_since(before);
        let changed = record_changes(snapshots, &place.ledger, before, Some(after)).await?;
        let mut warnings = Vec::new();
        // WHY kept, not put back (I-098 S7): the snapshots cannot tell this
        // run's change from a file the user or another conversation saved
        // while it ran, so writing back would revert theirs with no record.
        if let Some(scope) = &self.write_scope {
            let outside: Vec<PathBuf> = changed
                .into_iter()
                .filter(|path| !scope.contains(path))
                .collect();
            if !outside.is_empty() {
                let names: Vec<String> = outside
                    .iter()
                    .map(|path| path.to_string_lossy().replace('\\', "/"))
                    .collect();
                let allowed: Vec<String> = scope
                    .iter()
                    .map(|path| path.to_string_lossy().replace('\\', "/"))
                    .collect();
                warnings.push(format!(
                    "{} changed while this command ran, outside the files this agent may change \
                     ({}): kept as they are, and the turn's /undo takes them back",
                    names.join(", "),
                    allowed.join(", ")
                ));
                if let Some(kept) = &self.kept_outside {
                    kept.extend(outside);
                }
            }
        }
        if !left_out.is_empty() {
            let names: Vec<String> = left_out
                .iter()
                .map(|path| path.to_string_lossy().replace('\\', "/"))
                .collect();
            place.ledger.note_untaken(format!(
                "what a command did to {}, a file over {} MiB that no snapshot holds",
                names.join(", "),
                SNAPSHOT_NEW_FILE_BYTES / (1024 * 1024)
            ));
            warnings.push(format!(
                "/undo cannot take back what this command did to {}: a file over {} MiB that \
                 no snapshot holds is left out of them",
                names.join(", "),
                SNAPSHOT_NEW_FILE_BYTES / (1024 * 1024)
            ));
        }
        Ok(warnings)
    }

    fn output_or_staging_error(executed: Executed) -> Result<ProcessOutput, String> {
        if executed.staging_warnings.is_empty() {
            return Ok(executed.output);
        }
        let details = executed.staging_warnings.join("; ");
        // WHY: a reconcile error already carries this prefix; disappearances
        // and link warnings do not, so add it only when it is missing.
        if details.starts_with("failed to stage sandbox changes:") {
            Err(details)
        } else {
            Err(format!("failed to stage sandbox changes: {details}"))
        }
    }

    async fn materialize(&self, root: &Path) -> Result<BTreeMap<PathBuf, Vec<u8>>, String> {
        let mut baseline = BTreeMap::new();
        for path in self
            .workspace
            .glob("**/*")
            .await
            .map_err(|error| error.to_string())?
        {
            if !self.policy.allows(&path, false) {
                continue;
            }
            let content = self
                .workspace
                .read_unrecorded(&path)
                .await
                .map_err(|error| error.to_string())?;
            let target = root.join(&path);
            if let Some(parent) = target.parent() {
                tokio::fs::create_dir_all(parent)
                    .await
                    .map_err(|error| error.to_string())?;
            }
            tokio::fs::write(&target, &content)
                .await
                .map_err(|error| error.to_string())?;
            baseline.insert(path, content);
        }
        Ok(baseline)
    }

    async fn reconcile(
        &self,
        root: &Path,
        baseline: BTreeMap<PathBuf, Vec<u8>>,
    ) -> Result<Vec<String>, String> {
        let current_paths = walk_files(root)?;
        let mut warnings = Vec::new();
        let mut vanished = BTreeSet::new();
        let mut current = BTreeMap::new();
        for path in current_paths {
            if !self.policy.allows(&path, false) {
                continue;
            }
            match tokio::fs::read(root.join(&path)).await {
                Ok(content) => {
                    current.insert(path, content);
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    // WHY: build tools create and remove fingerprint/lock files
                    // while a command runs. A vanished artifact is not a source
                    // change and must not turn the whole command into an error.
                    warnings.push(format!(
                        "{} disappeared before it could be staged",
                        path.display()
                    ));
                    vanished.insert(path);
                }
                Err(error) => {
                    return Err(format!("reading {}: {error}", path.display()));
                }
            }
        }

        let paths: BTreeSet<_> = baseline.keys().chain(current.keys()).cloned().collect();
        let mut warned_links = BTreeSet::new();
        let mut changes = Vec::new();
        for path in paths {
            let before = baseline.get(&path);
            let after = current.get(&path);
            if before == after {
                continue;
            }
            // WHY: a file that disappeared between the walk and the read is a
            // race, not a deletion the command completed; do not stage it.
            if vanished.contains(&path) {
                continue;
            }
            // WHY: a command that replaces a tracked file or directory with a
            // symlink must not stage a deletion. The link is not followed, so
            // the original stays in the overlay and the warning says why.
            if after.is_none()
                && let Some(link) = symlink_ancestor(root, &path)
            {
                let relative = link.strip_prefix(root).unwrap_or(&link);
                if warned_links.insert(relative.to_path_buf()) {
                    warnings.push(format!(
                        "{} is a symlink and was not staged",
                        relative.display()
                    ));
                }
                continue;
            }
            changes.push(path);
        }
        if let Some(scope) = &self.write_scope {
            let outside: Vec<String> = changes
                .iter()
                .filter(|path| !scope.contains(*path))
                .map(|path| path.to_string_lossy().replace('\\', "/"))
                .collect();
            if !outside.is_empty() {
                let allowed: Vec<String> = scope
                    .iter()
                    .map(|path| path.to_string_lossy().replace('\\', "/"))
                    .collect();
                warnings.push(format!(
                    "none of this command's changes were kept: it changed {}, outside the \
                     files this agent may change ({})",
                    outside.join(", "),
                    allowed.join(", ")
                ));
                return Ok(warnings);
            }
        }
        if let WorkspaceShellRunner::Oci(_, Some(place)) = &self.runner {
            return self
                .write_in_place(place, changes, &baseline, &current, warnings)
                .await;
        }
        for path in changes {
            let (before, after) = (baseline.get(&path), current.get(&path));
            // WHY: the command changed the copy it was given, so its change is
            // based on those bytes; the commit then refuses it only if the
            // file moved on after the copy was taken.
            if let Some(before) = before {
                self.workspace
                    .base_on(&path, before)
                    .map_err(|error| error.to_string())?;
            }
            match after {
                Some(after) => self.workspace.write_file(&path, after).await,
                None => self.workspace.delete_file(&path).await,
            }
            .map_err(|error| error.to_string())?;
        }
        Ok(warnings)
    }

    /// Write what a command changed in its copy to the project, and record
    /// each write in `place`'s ledger for `/undo`.
    ///
    /// WHY each file only if it still holds what the copy was made from: the
    /// command ran on those bytes, and the user or another of the turn's
    /// tools may have changed the file while it ran; the later change is
    /// kept, as a staged turn's commit refuses a file that moved on.
    async fn write_in_place(
        &self,
        place: &InPlace,
        changes: Vec<PathBuf>,
        baseline: &BTreeMap<PathBuf, Vec<u8>>,
        current: &BTreeMap<PathBuf, Vec<u8>>,
        mut warnings: Vec<String>,
    ) -> Result<Vec<String>, String> {
        let paths = ProjectPathResolver::new(&place.root).map_err(|error| error.to_string())?;
        let changing = place.ledger.hold().await;
        let mut written = Ok(());
        for path in changes {
            let (copied, changed) = (baseline.get(&path), current.get(&path));
            let now = match self.workspace.read_unrecorded(&path).await {
                Ok(content) => Some(content),
                Err(RepoError::FileNotFound(_)) => None,
                Err(error) => {
                    written = Err(format!("reading {}: {error}", path.display()));
                    break;
                }
            };
            if now.as_ref() != copied {
                warnings.push(format!(
                    "{} changed in the project while this command ran, so the command's change \
                     to it was not kept",
                    path.display()
                ));
                continue;
            }
            let made: Vec<PathBuf> = path
                .ancestors()
                .skip(1)
                .take_while(|dir| !place.root.join(dir).exists())
                .map(Path::to_path_buf)
                .collect();
            let dated = place.ledger.date_of(&path);
            if let Err(error) = write_or_delete(&paths, &path, changed.cloned(), "writing").await {
                written = Err(error);
                break;
            }
            place
                .ledger
                .record_dated(&path, now, dated, changed.cloned());
            place.ledger.note_made_dirs(made);
        }
        drop(changing);
        place.ledger.flush().await;
        written.map(|()| warnings)
    }
}

#[async_trait]
impl Tool for WorkspaceBash {
    fn def(&self) -> ToolDef {
        let description = match &self.executor.runner {
            WorkspaceShellRunner::Oci(_, None) => {
                "Execute a shell command in a networkless OCI sandbox at stable /workspace. Normal command results, including nonzero exits, stage filesystem changes for the current turn."
            }
            WorkspaceShellRunner::Oci(_, Some(_)) => {
                "Run a shell command in a networkless OCI sandbox, on a copy of the project at stable /workspace without its hidden files. What the command changes in /workspace is written to the project when it ends, even when it exits nonzero."
            }
            WorkspaceShellRunner::UntrustedHost => {
                "WARNING: UNTRUSTED HOST COMMAND. This runs with your operating-system permissions and may access or modify files, credentials, processes, or network resources outside the transactional workspace. External side effects cannot be detected or rolled back. Relative workspace changes are staged for the current turn."
            }
            WorkspaceShellRunner::InPlace(_) => {
                "Run a shell command in the project directory, with the user's operating-system permissions: it sees the project's files as they are, its git repository and build output included, and what it changes there is kept at once. Changes outside the project, to processes, or over the network cannot be taken back."
            }
        };
        ToolDef {
            name: "bash".into(),
            description: description.into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "command": { "type": "string", "description": "Shell command to execute" },
                    "timeout_secs": { "type": "integer", "default": 60 },
                    "workdir": { "type": "string", "description": "Project-relative working directory" },
                    "interactive": { "type": "boolean", "default": false, "description": "Run with a real terminal (host mode always uses one) so the command can prompt for input (sudo, passwd, ssh, read -p). Set to true to answer prompts through the TUI; the typed line is never stored in the conversation." }
                },
                "required": ["command"]
            }),
            is_destructive: true,
        }
    }

    fn requires_confirmation(&self, args: &Value) -> bool {
        match &self.executor.runner {
            WorkspaceShellRunner::Oci(..) => false,
            WorkspaceShellRunner::UntrustedHost | WorkspaceShellRunner::InPlace(_) => {
                let workdir = args.get("workdir").and_then(Value::as_str);
                args.get("command")
                    .and_then(Value::as_str)
                    .is_none_or(|command| {
                        command_requires_confirmation(command)
                            || self.executor.names_hidden_path([command], workdir)
                    })
            }
        }
    }

    async fn call(&self, args: Value) -> ToolResult {
        self.run(args, None, None).await
    }

    async fn invoke_streaming(
        &self,
        call: &ToolCall,
        output: Option<Arc<dyn ToolOutputSink>>,
    ) -> ToolResult {
        let interactive = args_interactive(&call.args);

        // Register every host-mode bash call so input can be delivered to its
        // PTY. The `interactive` flag only controls whether the TUI routes
        // keyboard input to the call; registration is independent so that
        // auto-detected prompts (e.g. [sudo] password) can also be answered.
        let receiver = if matches!(
            &self.executor.runner,
            WorkspaceShellRunner::UntrustedHost | WorkspaceShellRunner::InPlace(_)
        ) {
            let Some(turn) = &self.interactive else {
                // No interactive capability for this turn: run without input
                // registration.
                return self.run(call.args.clone(), output, None).await;
            };
            match turn.inputs.register(&turn.conversation_id, &call.id) {
                Some(receiver) => receiver,
                None => {
                    return ToolResult::Error("interactive call is already registered".into());
                }
            }
        } else {
            // Non-interactive or non-host mode: nothing to register.
            return self.run(call.args.clone(), output, None).await;
        };

        let result = if interactive {
            // `interactive: true` was passed: route input through the PTY and
            // auto-focus the composer. The receiver is passed to the runner so
            // the daemon can deliver typed lines.
            self.run(call.args.clone(), output, Some(receiver)).await
        } else {
            // Registered but not opted into input routing: still pass the
            // receiver to the PTY runner so the daemon can deliver input if
            // the TUI auto-detects a prompt. Only the composer auto-focus is
            // skipped here; the user can Ctrl+X to focus manually.
            self.run(call.args.clone(), output, Some(receiver)).await
        };
        // Always unregister so a stale sender cannot deliver to a finished call.
        if let Some(turn) = &self.interactive {
            turn.inputs.remove(&turn.conversation_id, &call.id);
        }
        result
    }
}

impl WorkspaceBash {
    async fn run(
        &self,
        args: Value,
        output: Option<Arc<dyn ToolOutputSink>>,
        input: Option<std::sync::mpsc::Receiver<String>>,
    ) -> ToolResult {
        let Some(command) = args.get("command").and_then(Value::as_str) else {
            return ToolResult::Error("missing 'command' argument".into());
        };
        let timeout = Duration::from_secs(
            args.get("timeout_secs")
                .and_then(Value::as_u64)
                .unwrap_or(60)
                .min(120),
        );
        let workdir = args.get("workdir").and_then(Value::as_str).map(Path::new);
        let executed = self
            .executor
            .execute_with_staging(
                Invocation::Shell(command.to_owned()),
                workdir,
                timeout,
                output,
                input,
            )
            .await;
        let executed = match executed {
            Ok(executed) => executed,
            Err(error) => return ToolResult::Error(error),
        };
        let mut text = render_process_output(&executed.output);
        self.tell_shown(command, workdir, &text).await;
        if self.executor.writes_in_place() {
            for warning in &executed.staging_warnings {
                text.push_str("\n\n");
                text.push_str(warning);
            }
        } else if !executed.staging_warnings.is_empty() {
            text.push_str("\n\nstaging warnings:");
            for warning in &executed.staging_warnings {
                text.push_str("\n- ");
                text.push_str(warning);
            }
            text.push_str("\nSome changes were not staged for the turn.");
        }
        ToolResult::Text(text)
    }

    /// Tell of each project file whose whole text, as it is now that
    /// `command` has ended, stands in `printed` as whole lines (I-103 S14).
    ///
    /// WHY by the text: what a command shows cannot be told from its words;
    /// `cat` of a long file shows a part, as its output is cut. The words of
    /// the command and of its output only say which files to compare, so a
    /// file they do not name is not told of, and has to be read.
    ///
    /// WHY now and not when the file is written: only the version now is the
    /// one shown. What another program leaves of the file when it takes its
    /// last lines away stands in `printed` too.
    async fn tell_shown(&self, command: &str, workdir: Option<&Path>, printed: &str) {
        let Some(shown) = &self.shown else { return };
        let (workspace, policy) = (&self.executor.workspace, &self.executor.policy);
        let bases = bases(workdir);
        let mut named = BTreeSet::new();
        for piece in pieces([command, printed]) {
            named.extend(bases.iter().map(|base| base.join(piece)));
        }
        for piece in pieces([command]).collect::<BTreeSet<_>>() {
            let matched = bases
                .iter()
                .filter_map(|base| named_paths(policy.root(), base, piece));
            named.extend(matched.flatten());
        }
        let files: BTreeSet<PathBuf> = named
            .iter()
            .filter_map(|path| validate_workspace_path(path).ok())
            .filter(|path| policy.allows(path, false))
            .collect();
        let lines = format!("\n{printed}\n");
        for path in files {
            // WHY the size first: a name in a listing may be any large file's.
            let size = workspace.file_len(&path).await;
            if !matches!(size, Ok(Some(bytes)) if (1..=printed.len() as u64).contains(&bytes)) {
                continue;
            }
            let Ok(content) = workspace.read_unrecorded(&path).await else {
                continue;
            };
            let whole = std::str::from_utf8(&content).is_ok_and(|text| {
                lines.contains(&format!("\n{}\n", text.strip_suffix('\n').unwrap_or(text)))
            });
            if whole {
                shown(&path, &content);
            }
        }
    }
}

/// Whether the `bash` arguments asked for an interactive terminal.
fn args_interactive(args: &Value) -> bool {
    args.get("interactive")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn command_requires_confirmation(command: &str) -> bool {
    let normalized = command.trim();
    if normalized.is_empty()
        || normalized.contains("..")
        || normalized.contains(":\\")
        || normalized.contains(":/")
        || normalized.starts_with('/')
        || normalized.starts_with("\\\\")
        || normalized.contains('`')
        || normalized.contains("$(")
        || normalized.contains("${")
    {
        return true;
    }

    normalized
        .split([';', '|'])
        .flat_map(|part| part.split("&&"))
        .flat_map(|part| part.split("||"))
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .any(segment_requires_confirmation)
}

fn segment_requires_confirmation(segment: &str) -> bool {
    let words: Vec<_> = segment.split_whitespace().collect();
    let Some(program) = words.first().map(|word| {
        word.trim_matches(['\'', '"'])
            .to_ascii_lowercase()
            .replace(".exe", "")
    }) else {
        return true;
    };
    let subcommand = words
        .get(1)
        .map(|word| word.trim_matches(['\'', '"']).to_ascii_lowercase());

    match program.as_str() {
        "pwd" | "ls" | "dir" | "gci" | "get-childitem" | "rg" | "grep" | "find" | "cat"
        | "type" | "gc" | "get-content" | "head" | "tail" | "wc" | "tree" | "echo"
        | "write-output" | "mkdir" | "md" | "new-item" | "touch" | "cp" | "copy" | "copy-item"
        | "mv" | "move" | "move-item" | "sed" | "sort" | "uniq" | "diff" | "where"
        | "where-object" | "select-string" | "jq" | "blake3" | "sha256sum" => false,
        "cargo" => !matches!(
            subcommand.as_deref(),
            Some("build" | "check" | "clippy" | "fmt" | "metadata" | "test" | "tree" | "version")
        ),
        "git" => !matches!(
            subcommand.as_deref(),
            Some("diff" | "log" | "show" | "status" | "version")
        ),
        "npm" | "pnpm" | "yarn" => !matches!(
            subcommand.as_deref(),
            Some("build" | "lint" | "test" | "typecheck")
        ),
        "pytest" | "ruff" | "mypy" | "tsc" | "eslint" | "prettier" => false,
        "python" | "python3" | "node" | "deno" | "bun" => true,
        "rm" | "del" | "erase" | "rmdir" | "rd" | "remove-item" | "curl" | "wget"
        | "invoke-webrequest" | "ssh" | "scp" | "sudo" | "docker" | "podman" | "kubectl"
        | "format" | "mkfs" | "dd" | "shutdown" | "reboot" => true,
        _ => true,
    }
}

/// The most directory entries a word's globs are matched against; one that
/// meets more is taken to name a hidden path, and no file that was shown.
const GLOB_ENTRIES: usize = 4096;

/// Whether one of `words`, split as a shell splits them, names a path
/// `policy` hides, read from the policy's root and from `workdir`
/// (ADR-0025 Decision 6).
///
/// WHY the words, not what the command reads: this is the risk check, a
/// usability guard that asks before `cat .env`; it cannot know what a
/// program opens, and a container is the confinement.
fn names_hidden_path<'a>(
    policy: &AgentIgnorePolicy,
    words: impl IntoIterator<Item = &'a str>,
    workdir: Option<&str>,
) -> bool {
    let bases = bases(workdir.map(Path::new));
    pieces(words).any(|piece| {
        bases
            .iter()
            .any(|base| piece_names_hidden_path(policy, base, piece))
    })
}

/// Where a command's relative paths may start: the turn's root and, when it
/// is inside the root, `workdir`.
fn bases(workdir: Option<&Path>) -> Vec<PathBuf> {
    let mut bases = vec![PathBuf::new()];
    if let Some(workdir) = workdir
        && workdir
            .components()
            .all(|component| matches!(component, Component::Normal(_) | Component::CurDir))
    {
        bases.push(workdir.components().collect());
    }
    bases
}

/// `words` cut where a shell cuts them and at quotes, without the options.
fn pieces<'a>(words: impl IntoIterator<Item = &'a str>) -> impl Iterator<Item = &'a str> {
    words
        .into_iter()
        .flat_map(|word| {
            word.split(|c: char| {
                c.is_whitespace()
                    || matches!(
                        c,
                        ';' | '|'
                            | '&'
                            | '<'
                            | '>'
                            | '('
                            | ')'
                            | '='
                            | ','
                            | '{'
                            | '}'
                            | '\''
                            | '"'
                    )
            })
        })
        .filter(|piece| !piece.is_empty() && !piece.starts_with('-'))
}

/// Whether `piece`, read from `base`, names a path `policy` hides.
fn piece_names_hidden_path(policy: &AgentIgnorePolicy, base: &Path, piece: &str) -> bool {
    // WHY asked when it cannot be told: a parent or rooted path already asks,
    // and the policy can say nothing of a path outside its root.
    named_paths(policy.root(), base, piece).is_none_or(|paths| {
        paths.iter().any(|path| {
            !path.as_os_str().is_empty() && !policy.allows(path, policy.root().join(path).is_dir())
        })
    })
}

/// The paths under `root` that `piece` names from `base`, each of its globs
/// matched against the directory it is in, or `None` for a parent or rooted
/// path and for globs that meet more than [`GLOB_ENTRIES`] entries.
fn named_paths(root: &Path, base: &Path, piece: &str) -> Option<Vec<PathBuf>> {
    let mut paths = vec![base.to_path_buf()];
    let mut entries = 0;
    for component in Path::new(piece).components() {
        let Component::Normal(name) = component else {
            match component {
                Component::CurDir => continue,
                _ => return None,
            }
        };
        let name = name.to_string_lossy();
        if !name.contains(['*', '?', '[']) {
            for path in &mut paths {
                path.push(name.as_ref());
            }
            continue;
        }
        let mut matched = Vec::new();
        for path in &paths {
            let Ok(listing) = std::fs::read_dir(root.join(path)) else {
                continue;
            };
            for entry in listing.flatten() {
                entries += 1;
                if entries > GLOB_ENTRIES {
                    return None;
                }
                let entry = entry.file_name().to_string_lossy().into_owned();
                if glob_matches(&name, &entry) {
                    matched.push(path.join(entry));
                }
            }
        }
        paths = matched;
    }
    Some(paths)
}

/// Whether the shell glob `pattern` (`*`, `?`, `[...]`) matches `name`; as
/// in `sh`, a leading `.` is matched only by a pattern's own.
fn glob_matches(pattern: &str, name: &str) -> bool {
    fn matches(pattern: &[char], name: &[char]) -> bool {
        match pattern.split_first() {
            None => name.is_empty(),
            Some(('*', rest)) => (0..=name.len()).any(|skip| matches(rest, &name[skip..])),
            Some(('?', rest)) => !name.is_empty() && matches(rest, &name[1..]),
            Some(('[', rest)) => match (rest.iter().position(|&c| c == ']'), name.first()) {
                (Some(end), Some(&first)) if end > 0 => {
                    let (class, negated) = match rest[0] {
                        '!' | '^' => (&rest[1..end], true),
                        _ => (&rest[..end], false),
                    };
                    let mut hit = false;
                    let mut index = 0;
                    while index < class.len() {
                        if index + 2 < class.len() && class[index + 1] == '-' {
                            hit |= (class[index]..=class[index + 2]).contains(&first);
                            index += 3;
                        } else {
                            hit |= class[index] == first;
                            index += 1;
                        }
                    }
                    hit != negated && matches(&rest[end + 1..], &name[1..])
                }
                (Some(_), None) => false,
                _ => name.first() == Some(&'[') && matches(rest, &name[1..]),
            },
            Some((&literal, rest)) => name.first() == Some(&literal) && matches(rest, &name[1..]),
        }
    }
    if name.starts_with('.') && !pattern.starts_with('.') {
        return false;
    }
    let pattern: Vec<char> = pattern.chars().collect();
    let name: Vec<char> = name.chars().collect();
    matches(&pattern, &name)
}

/// The first component of `path` under `root` that is a symlink, if any.
///
/// WHY check each prefix: `symlink_metadata` does not follow the final
/// component, but it would follow a symlinked parent. Walking prefixes in
/// order stops at the link before touching anything outside the sandbox.
fn symlink_ancestor(root: &Path, path: &Path) -> Option<PathBuf> {
    let mut current = root.to_path_buf();
    for component in path.components() {
        current.push(component);
        match std::fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() => return Some(current),
            Ok(_) => {}
            Err(_) => return None,
        }
    }
    None
}

/// Write `content` to `path` in the project, or remove `path` when it is
/// `None`; an error names what was being done.
async fn write_or_delete(
    paths: &ProjectPathResolver,
    path: &Path,
    content: Option<Vec<u8>>,
    doing: &str,
) -> Result<(), String> {
    let target = paths
        .resolve_write(path)
        .map_err(|error| format!("{doing} {}: {error}", path.display()))?;
    let result = match content {
        Some(content) => {
            if let Some(parent) = target.parent() {
                tokio::fs::create_dir_all(parent)
                    .await
                    .map_err(|error| format!("{doing} {}: {error}", path.display()))?;
            }
            tokio::fs::write(&target, content).await
        }
        None => match tokio::fs::remove_file(&target).await {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            other => other,
        },
    };
    result.map_err(|error| format!("{doing} {}: {error}", path.display()))
}

fn walk_files(root: &Path) -> Result<Vec<PathBuf>, String> {
    fn visit(root: &Path, directory: &Path, paths: &mut Vec<PathBuf>) -> Result<(), String> {
        let entries = match std::fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(format!("read_dir {}: {error}", directory.display())),
        };
        for entry in entries {
            let entry = entry.map_err(|error| error.to_string())?;
            let file_type = match entry.file_type() {
                Ok(file_type) => file_type,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => {
                    return Err(format!("file_type {}: {error}", entry.path().display()));
                }
            };
            // WHY: a command can create a link out of the sandbox. Following it
            // would read (and stage) a file outside the workspace.
            if file_type.is_symlink() {
                continue;
            }
            if file_type.is_dir() {
                visit(root, &entry.path(), paths)?;
            } else if file_type.is_file() {
                paths.push(
                    entry
                        .path()
                        .strip_prefix(root)
                        .map_err(|error| error.to_string())?
                        .to_path_buf(),
                );
            }
        }
        Ok(())
    }
    let mut paths = Vec::new();
    visit(root, root, &mut paths)?;
    paths.sort();
    Ok(paths)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::time::Instant;

    use super::command_requires_confirmation;
    use super::*;
    use crate::repository::WorkingTreeRepository;

    /// A host `bash` over a working tree holding `seed.txt`.
    fn host_bash() -> (tempfile::TempDir, Arc<WorkspaceRepository>, WorkspaceBash) {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("seed.txt"), "seed\n").unwrap();
        let base = Arc::new(WorkingTreeRepository::new(root.path().to_path_buf()));
        let workspace = Arc::new(WorkspaceRepository::new(base));
        let policy = Arc::new(AgentIgnorePolicy::load(root.path()).unwrap());
        let bash = WorkspaceBash::untrusted_host(workspace.clone(), policy);
        (root, workspace, bash)
    }

    /// The security decisions `bus` holds, oldest first.
    async fn decisions(bus: &koteli_core::event::EventBus) -> Vec<SecurityDecision> {
        bus.replay(koteli_core::event::EventCursor::new(0))
            .await
            .unwrap()
            .records
            .into_iter()
            .filter_map(|record| match record.event {
                koteli_shared::event::Event::SecurityDecision(decision) => Some(decision),
                _ => None,
            })
            .collect()
    }

    /// The check once read the text `rm -rf /`, so a turn could not clear a
    /// scratch folder it named by its full path (T-478).
    #[cfg(unix)]
    #[tokio::test]
    async fn a_folder_is_removed_by_its_full_path_and_the_project_is_not() {
        let (root, _workspace, bash) = host_bash();
        let scratch = tempfile::tempdir().unwrap();
        let folder = scratch.path().join("made");
        std::fs::create_dir(&folder).unwrap();

        let removed = bash
            .call(json!({ "command": format!("rm -rf {}", folder.display()) }))
            .await;

        assert!(matches!(removed, ToolResult::Text(_)), "{removed:?}");
        assert!(!folder.exists(), "the folder is gone");

        let refused = bash
            .call(json!({ "command": format!("rm -rf {}", root.path().display()) }))
            .await;

        let ToolResult::Error(error) = refused else {
            panic!("removing the project is refused: {refused:?}");
        };
        assert!(error.contains("home or project directory"), "{error}");
        assert!(root.path().join("seed.txt").exists(), "the project stays");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_command_the_shell_policy_refuses_is_recorded_without_its_text() {
        let bus = Arc::new(koteli_core::event::EventBus::new());
        let (_root, _workspace, bash) = host_bash();
        let bash = bash.with_recorder(DecisionRecorder::new(bus.clone()).for_session("conv-1"));

        let result = bash
            .call(json!({ "command": "echo sk-not-a-real-key; mkfs /dev/null" }))
            .await;

        let ToolResult::Error(error) = result else {
            panic!("a blocked command is refused: {result:?}");
        };
        assert!(error.contains("blocked pattern: mkfs"), "{error}");
        let recorded = decisions(&bus).await;
        assert_eq!(recorded.len(), 1, "{recorded:?}");
        let decision = &recorded[0];
        assert_eq!(decision.outcome, DecisionOutcome::Denied);
        assert_eq!(decision.point, DecisionPoint::ShellPolicy);
        assert_eq!(decision.by, DecidedBy::Policy);
        assert_eq!(decision.action, DecisionAction::Run);
        assert_eq!(decision.subject, "bash");
        assert_eq!(decision.session.as_deref(), Some("conv-1"));
        assert_eq!(
            decision.reason,
            "the command contains blocked pattern: mkfs"
        );
        let wire = serde_json::to_string(decision).unwrap();
        assert!(!wire.contains("sk-not-a-real-key"), "{wire}");

        let allowed = bash.call(json!({ "command": "echo fine" })).await;
        assert!(matches!(allowed, ToolResult::Text(_)), "{allowed:?}");
        assert_eq!(decisions(&bus).await.len(), 1, "an allowed run adds none");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_command_tool_argument_the_policy_refuses_names_the_program_only() {
        let bus = Arc::new(koteli_core::event::EventBus::new());
        let root = tempfile::tempdir().unwrap();
        let base = Arc::new(WorkingTreeRepository::new(root.path().to_path_buf()));
        let workspace = Arc::new(WorkspaceRepository::new(base));
        let policy = Arc::new(AgentIgnorePolicy::load(root.path()).unwrap());
        let executor = WorkspaceExecutor::untrusted_host(workspace, policy)
            .with_recorder(DecisionRecorder::new(bus.clone()).for_session("conv-1"));

        let error = executor
            .execute(
                Invocation::Program {
                    program: "cat".into(),
                    args: vec!["../sk-not-a-real-key".into()],
                },
                None,
                Duration::from_secs(5),
            )
            .await
            .unwrap_err();

        assert!(error.contains("outside the project"), "{error}");
        let recorded = decisions(&bus).await;
        assert_eq!(recorded.len(), 1, "{recorded:?}");
        assert_eq!(recorded[0].subject, "cat");
        assert_eq!(
            recorded[0].reason,
            "an argument may address content outside the project"
        );
        let wire = serde_json::to_string(&recorded[0]).unwrap();
        assert!(!wire.contains("sk-not-a-real-key"), "{wire}");
    }

    /// A workdir the model gives that leaves the workspace is recorded as
    /// `project_path`; one that simply does not exist records nothing.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_workdir_outside_the_workspace_is_recorded_as_a_project_path_refusal() {
        let bus = Arc::new(koteli_core::event::EventBus::new());
        let (_root, _workspace, bash) = host_bash();
        let bash = bash.with_recorder(DecisionRecorder::new(bus.clone()).for_session("conv-1"));

        let refused = bash
            .call(json!({ "command": "echo hi", "workdir": "../elsewhere" }))
            .await;
        let missing = bash
            .call(json!({ "command": "echo hi", "workdir": "no_such_dir" }))
            .await;

        assert!(matches!(refused, ToolResult::Error(_)), "{refused:?}");
        assert!(matches!(missing, ToolResult::Error(_)), "{missing:?}");
        let recorded = decisions(&bus).await;
        assert_eq!(recorded.len(), 1, "{recorded:?}");
        assert_eq!(recorded[0].point, DecisionPoint::ProjectPath);
        assert_eq!(recorded[0].subject, "../elsewhere");
        assert_eq!(recorded[0].action, DecisionAction::Run);
        assert_eq!(recorded[0].session.as_deref(), Some("conv-1"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn without_a_recorder_a_refused_command_is_refused_the_same_way() {
        let (_root, _workspace, bash) = host_bash();

        let result = bash.call(json!({ "command": "mkfs /dev/null" })).await;

        let ToolResult::Error(error) = result else {
            panic!("a blocked command is refused: {result:?}");
        };
        assert!(error.contains("blocked pattern: mkfs"), "{error}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_run_of_a_validation_command_is_kept_with_the_bytes_it_ran_on() {
        let (_root, workspace, bash) = host_bash();
        let checks = Arc::new(TurnChecks::new(vec![(
            "Tests".into(),
            "cat seed.txt".into(),
        )]));
        let bash = bash.with_checks(checks.clone());
        workspace
            .write_file(Path::new("seed.txt"), b"edited\n")
            .await
            .unwrap();

        // The command, a different one, and the command in a subdirectory.
        for args in [
            json!({ "command": " cat seed.txt " }),
            json!({ "command": "cat seed.txt; true" }),
            json!({ "command": "cat seed.txt", "workdir": "." }),
        ] {
            let result = bash.call(args).await;
            assert!(matches!(result, ToolResult::Text(_)), "{result:?}");
        }

        let written = [("seed.txt".to_owned(), Some(content_hash(b"edited\n")))];
        let kept = checks.kept_for(&written, str::to_owned);
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert_eq!(kept[0].check, "Tests");
        assert_eq!(kept[0].command, "cat seed.txt");
        assert_eq!(kept[0].exit_code, 0);
        assert_eq!(kept[0].files, ["seed.txt"]);
    }

    /// I-098 A3: a narrower run of a validation command gets only its own
    /// output; the note that asked the model to run the project's exact
    /// command, for koteli's bookkeeping, is gone (it was I-082 F14's).
    #[cfg(unix)]
    #[tokio::test]
    async fn a_narrowed_validation_run_gets_only_its_own_output() {
        let (_root, _workspace, bash) = host_bash();
        let checks = Arc::new(TurnChecks::new(vec![(
            "Tests".into(),
            "cat seed.txt".into(),
        )]));
        let bash = bash.with_checks(checks.clone());

        let narrowed = bash.call(json!({ "command": "cat seed.txt -n" })).await;

        let ToolResult::Text(narrowed) = narrowed else {
            panic!("the run succeeds: {narrowed:?}");
        };
        assert!(narrowed.contains("seed"), "{narrowed}");
        assert!(!narrowed.contains("koteli:"), "{narrowed}");
        assert!(!narrowed.contains("not kept as evidence"), "{narrowed}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn host_bash_stages_its_changes_and_reports_nonzero_exits_as_output() {
        let (root, workspace, bash) = host_bash();

        let result = bash
            .call(json!({ "command": "cat seed.txt > copy.txt; rm seed.txt; echo done; exit 3" }))
            .await;

        let ToolResult::Text(text) = result else {
            panic!("a nonzero exit is output: {result:?}");
        };
        assert!(text.starts_with("exit code: 3"), "{text}");
        assert!(text.contains("stdout:\ndone"), "{text}");
        assert_eq!(
            workspace.read_file(Path::new("copy.txt")).await.unwrap(),
            b"seed\n"
        );
        assert!(!workspace.exists(Path::new("seed.txt")).await.unwrap());
        assert!(
            root.path().join("seed.txt").exists(),
            "the project is untouched"
        );
        assert!(
            !root.path().join("copy.txt").exists(),
            "the project is untouched"
        );
    }

    /// ADR-0024 Decision 4: a change agent's command may change its part's
    /// files only, and one that reaches past them keeps none of its changes.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_scoped_command_keeps_its_changes_only_inside_its_files() {
        let (root, workspace, bash) = host_bash();
        let bash = bash.with_write_scope([PathBuf::from("mine.txt")]);

        let inside = bash
            .call(json!({ "command": "echo ours > mine.txt; echo ran" }))
            .await;
        let ToolResult::Text(inside) = inside else {
            panic!("a command inside its files runs: {inside:?}");
        };
        assert!(!inside.contains("staging warnings"), "{inside}");
        assert_eq!(
            workspace.read_file(Path::new("mine.txt")).await.unwrap(),
            b"ours\n"
        );

        let outside = bash
            .call(json!({ "command": "echo again > mine.txt; echo theirs > other.txt; rm seed.txt; echo ran" }))
            .await;
        let ToolResult::Text(outside) = outside else {
            panic!("a command past its files still reports its output: {outside:?}");
        };
        assert!(outside.contains("stdout:\nran"), "{outside}");
        assert!(
            outside.contains(
                "none of this command's changes were kept: it changed other.txt, seed.txt, \
                 outside the files this agent may change (mine.txt)"
            ),
            "{outside}"
        );
        assert_eq!(
            workspace.read_file(Path::new("mine.txt")).await.unwrap(),
            b"ours\n",
            "the allowed change of a refused command is not kept either"
        );
        assert!(!workspace.exists(Path::new("other.txt")).await.unwrap());
        assert!(workspace.exists(Path::new("seed.txt")).await.unwrap());
        assert!(
            root.path().join("seed.txt").exists(),
            "the project is untouched"
        );
    }

    /// A stand-in OCI runtime: it runs the container's command on the host in
    /// the copy mounted at `/workspace`, so a test sees what the executor
    /// does with the copy's changes.
    #[cfg(unix)]
    fn fake_oci_runtime() -> (tempfile::TempDir, OciSandboxRunner) {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("runtime");
        std::fs::write(
            &script,
            "#!/bin/sh\nsrc=\nwhile [ $# -gt 0 ]; do\n  case \"$1\" in\n    \
             type=bind,src=*,dst=/workspace) src=\"${1#type=bind,src=}\"; src=\"${src%,dst=/workspace}\" ;;\n    \
             local/oci:test) shift; break ;;\n  esac\n  shift\ndone\ncd \"$src\" && exec \"$@\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let runner = OciSandboxRunner::with_executable(script.to_string_lossy(), "local/oci:test");
        (dir, runner)
    }

    /// ADR-0025 Decision 1: under `oci`, a command runs on a copy without
    /// the hidden files, and what it changed there is written to the project
    /// when it ends and kept in the turn's ledger for `/undo`; a file the
    /// project changed while it ran keeps the project's change.
    #[cfg(unix)]
    #[tokio::test]
    async fn an_oci_command_in_place_writes_its_changes_to_the_project_for_undo() {
        let project = tempfile::tempdir().unwrap();
        std::fs::write(project.path().join("seed.txt"), "seed\n").unwrap();
        std::fs::write(project.path().join("gone.txt"), "gone\n").unwrap();
        std::fs::write(project.path().join("theirs.txt"), "theirs\n").unwrap();
        std::fs::write(project.path().join(".env"), "FIXTURE_ONLY=1\n").unwrap();
        let (_runtime, runner) = fake_oci_runtime();
        let policy = Arc::new(AgentIgnorePolicy::load(project.path()).unwrap());
        let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000);
        let ledger = Arc::new(TurnLedger::with_file_dates(Arc::new(move |_| Some(old))));
        let place = InPlace::new(project.path().to_path_buf(), ledger.clone(), None);
        let base = Arc::new(WorkingTreeRepository::new(project.path().to_path_buf()));
        let workspace = Arc::new(WorkspaceRepository::new(base));
        let bash = WorkspaceBash::oci_in_place(workspace, policy, runner, place);
        let user_edit = project.path().join("theirs.txt");

        let result = bash
            .call(json!({
                "command": format!(
                    "echo changed > seed.txt; echo new > made.txt; rm gone.txt; \
                     echo ours > theirs.txt; echo user > '{}'; cat .env || echo no-env",
                    user_edit.display()
                )
            }))
            .await;

        let ToolResult::Text(text) = result else {
            panic!("the command ran: {result:?}");
        };
        assert!(text.contains("no-env"), "the copy held .env: {text}");
        assert!(
            text.contains("theirs.txt changed in the project while this command ran"),
            "{text}"
        );
        assert!(!text.contains("staging warnings"), "{text}");
        let read = |path: &str| std::fs::read_to_string(project.path().join(path)).ok();
        assert_eq!(read("seed.txt").as_deref(), Some("changed\n"));
        assert_eq!(read("made.txt").as_deref(), Some("new\n"));
        assert_eq!(read("gone.txt"), None);
        assert_eq!(read("theirs.txt").as_deref(), Some("user\n"));
        assert_eq!(read(".env").as_deref(), Some("FIXTURE_ONLY=1\n"));
        assert_eq!(
            ledger.undo().dates,
            BTreeMap::from([("gone.txt".to_owned(), old), ("seed.txt".to_owned(), old)])
        );
        let mut undone: Vec<_> = ledger
            .inverse()
            .into_iter()
            .map(|change| (change.path, change.change_type, change.new_content))
            .collect();
        undone.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            undone,
            [
                (
                    "gone.txt".into(),
                    koteli_shared::event::ChangeType::Create,
                    b"gone\n".to_vec()
                ),
                (
                    "made.txt".into(),
                    koteli_shared::event::ChangeType::Delete,
                    Vec::new()
                ),
                (
                    "seed.txt".into(),
                    koteli_shared::event::ChangeType::Modify,
                    b"seed\n".to_vec()
                ),
            ]
        );
    }

    /// An agent's `oci` command that changed a file outside its part keeps
    /// nothing, in the project or the ledger (ADR-0024 Decision 4).
    #[cfg(unix)]
    #[tokio::test]
    async fn an_agents_oci_command_in_place_outside_its_files_keeps_nothing() {
        let project = tempfile::tempdir().unwrap();
        std::fs::write(project.path().join("seed.txt"), "seed\n").unwrap();
        let (_runtime, runner) = fake_oci_runtime();
        let policy = Arc::new(AgentIgnorePolicy::load(project.path()).unwrap());
        let ledger = Arc::new(TurnLedger::new());
        let place = InPlace::new(project.path().to_path_buf(), ledger.clone(), None);
        let base = Arc::new(WorkingTreeRepository::new(project.path().to_path_buf()));
        let workspace = Arc::new(WorkspaceRepository::new(base));
        let bash = WorkspaceBash::oci_in_place(workspace, policy, runner, place)
            .with_write_scope([PathBuf::from("mine.txt")]);

        let result = bash
            .call(json!({ "command": "echo ours > mine.txt; echo other > seed.txt" }))
            .await;

        let ToolResult::Text(text) = result else {
            panic!("the command ran: {result:?}");
        };
        assert!(
            text.contains("none of this command's changes were kept"),
            "{text}"
        );
        assert!(!project.path().join("mine.txt").exists());
        assert_eq!(
            std::fs::read_to_string(project.path().join("seed.txt")).unwrap(),
            "seed\n"
        );
        assert!(ledger.inverse().is_empty());
    }

    /// T-511: a command's snapshot keeps the date of each file it changed,
    /// moved, or removed, but in a git repository, where a build after the
    /// turn would take a file with its old date for built.
    #[cfg(unix)]
    #[tokio::test]
    async fn an_in_place_command_keeps_the_dates_of_the_files_it_changed_outside_git() {
        let old = std::time::UNIX_EPOCH + std::time::Duration::new(1_000_000_000, 123_456_789);
        for git in [false, true] {
            let (project, _state, ledger, _place, bash) = in_place_bash(true).await;
            // The fixture is a git repository.
            if !git {
                std::fs::remove_dir_all(project.path().join(".git")).unwrap();
            }
            for name in ["edited.txt", "gone.txt", "photo.jpg", "kept.txt"] {
                let file = std::fs::File::create(project.path().join(name)).unwrap();
                std::fs::write(project.path().join(name), name).unwrap();
                file.set_modified(old).unwrap();
            }

            bash.call(json!({
                "command": "echo x >> edited.txt; rm gone.txt; mkdir may; mv photo.jpg may/"
            }))
            .await;

            let undo = ledger.undo();
            assert_eq!(undo.inverse.len(), 4, "{:?}", undo.inverse);
            let dated = ["edited.txt", "gone.txt", "photo.jpg"].map(|name| (name.to_owned(), old));
            let expected = if git {
                BTreeMap::new()
            } else {
                BTreeMap::from(dated)
            };
            assert_eq!(undo.dates, expected, "git: {git}");
        }
    }

    /// A command that changes a file over the snapshot cap is told `/undo`
    /// cannot take that change back, and the file is not recorded; its
    /// other changes are.
    #[cfg(unix)]
    #[tokio::test]
    async fn an_in_place_command_changing_a_file_over_the_cap_is_told_undo_cannot_take_it_back() {
        let (project, _state, ledger, _place, bash) = in_place_bash(true).await;
        std::fs::File::create(project.path().join("data.bin"))
            .unwrap()
            .set_len(crate::repository::SNAPSHOT_NEW_FILE_BYTES + 1)
            .unwrap();

        let result = bash
            .call(json!({ "command": "printf x >> data.bin; echo small > small.txt" }))
            .await;

        let ToolResult::Text(text) = result else {
            panic!("the command ran: {result:?}");
        };
        assert!(
            text.contains("/undo cannot take back what this command did to data.bin"),
            "{text}"
        );
        assert_eq!(
            inverse(&ledger),
            [(
                "small.txt".to_owned(),
                koteli_shared::event::ChangeType::Delete,
                Vec::new()
            )]
        );
        let undo = ledger.undo();
        assert_eq!(
            undo.untaken,
            ["what a command did to data.bin, a file over 16 MiB that no snapshot holds"],
            "/undo names it (I-098 S7)"
        );
        assert!(undo.ran_command);
    }

    /// ADR-0025 Decision 6: a command whose words name a path the agent
    /// policy hides, `.git/` among them, is asked first; one that names
    /// only the project's own files is not.
    #[test]
    fn a_command_naming_a_hidden_path_is_asked_first() {
        let root = tempfile::tempdir().unwrap();
        for directory in ["src", "target/debug", ".git", "crates/a/.git"] {
            std::fs::create_dir_all(root.path().join(directory)).unwrap();
        }
        for file in [
            ".env",
            ".env.example",
            "Cargo.toml",
            "src/main.rs",
            "src/.env",
        ] {
            std::fs::write(root.path().join(file), "x").unwrap();
        }
        let base = Arc::new(WorkingTreeRepository::new(root.path().to_path_buf()));
        let workspace = Arc::new(WorkspaceRepository::new(base));
        let policy = Arc::new(AgentIgnorePolicy::load(root.path()).unwrap());
        let bash = WorkspaceBash::untrusted_host(workspace, policy);
        let asks = |command: &str, workdir: Option<&str>| {
            let mut args = json!({ "command": command });
            if let Some(workdir) = workdir {
                args["workdir"] = json!(workdir);
            }
            bash.requires_confirmation(&args)
        };

        for command in [
            "cat src/main.rs",
            "ls src",
            "cargo test --workspace",
            "git status",
            "cat .env.example",
            "cat *.toml",
            "ls ./src/*.rs",
            "echo target-dir",
        ] {
            assert!(!asks(command, None), "{command} asked");
        }
        for command in [
            "cat .env",
            "grep KEY ./.env",
            "echo x >.env.local",
            "cat '.env'",
            "sort -o=.env",
            "cat .e*",
            "cat src/.e?v",
            "cat src/.[a-f]nv",
            "ls target",
            "ls target/debug",
            "cat .git/config",
            "cat crates/a/.git/HEAD",
            "cat key.pem",
            "cat src/main.rs | tee .envrc",
        ] {
            assert!(asks(command, None), "{command} was not asked");
        }
        assert!(asks("cat .env", Some("src")));
        assert!(!asks("cat main.rs", Some("src")));
    }

    #[test]
    fn a_glob_matches_as_the_shell_does() {
        for (pattern, name, matched) in [
            ("*.rs", "main.rs", true),
            ("*.rs", "main.rsx", false),
            ("*", ".env", false),
            (".*", ".env", true),
            ("?ain.rs", "main.rs", true),
            ("[a-m]ain.rs", "main.rs", true),
            ("[!m]ain.rs", "main.rs", false),
            ("[ain", "[ain", true),
        ] {
            assert_eq!(glob_matches(pattern, name), matched, "{pattern} {name}");
        }
    }

    /// The files a command told of, each with its content.
    type Told = Arc<Mutex<Vec<(String, String)>>>;

    /// `bash`, and what it tells of.
    fn telling(bash: WorkspaceBash) -> (WorkspaceBash, Told) {
        let told = Arc::new(Mutex::new(Vec::new()));
        let heard = told.clone();
        let bash = bash.with_shown(Arc::new(move |path: &Path, content: &[u8]| {
            let content = String::from_utf8_lossy(content).into_owned();
            let path = path.to_string_lossy().into_owned();
            heard.lock().unwrap().push((path, content));
        }));
        (bash, told)
    }

    /// I-103 S14: a command tells of each project file it showed whole, as
    /// the file is once the command has ended, whether its own words, a
    /// pattern in them, or its output names the file, in the project as on a
    /// copy of it. It tells of none it only named or did not show whole.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_command_tells_of_the_files_it_showed_whole() {
        let (project, _state, _ledger, _place, in_place) = in_place_bash(true).await;
        let (copied, _workspace, on_a_copy) = host_bash();
        for (root, bash) in [(project, in_place), (copied, on_a_copy)] {
            std::fs::create_dir(root.path().join("src")).unwrap();
            for (name, text) in [
                ("src/a.rs", "fn a() {}\n\nfn more() {}\n"),
                ("src/b.rs", "fn b() {}\n"),
                ("bare.txt", "no last newline"),
                ("[id].txt", "of no pattern\n"),
                ("dos.txt", "one\r\ntwo\r\n"),
                ("empty.txt", ""),
                (".env", "KEY=1\n"),
                ("long.txt", &"ten chars\n".repeat(401)),
            ] {
                std::fs::write(root.path().join(name), text).unwrap();
            }
            let (bash, told) = telling(bash);
            let both = ["src/a.rs", "src/b.rs"];
            for (command, workdir, shown) in [
                ("cat seed.txt", None, &["seed.txt"][..]),
                ("cat ./src/a.rs src/b.rs", None, &both),
                ("cat src/*.rs", None, &both),
                ("cat a.rs", Some("src"), &["src/a.rs"]),
                ("find src -type f; cat $(find src -type f)", None, &both),
                ("cat bare.txt", None, &["bare.txt"]),
                ("cat [id].txt", None, &["[id].txt"]),
                ("cat seed.txt; false", None, &["seed.txt"]),
                (
                    "echo 'fn c() {}' > src/b.rs; cat src/b.rs",
                    None,
                    &["src/b.rs"],
                ),
                ("echo seed.txt", None, &[]),
                ("head -n 1 src/a.rs", None, &[]),
                ("cat -n seed.txt", None, &[]),
                ("cat long.txt", None, &[]),
                ("cat bare.txt seed.txt", None, &[]),
                ("cat dos.txt empty.txt", None, &[]),
                ("cat .env", None, &[]),
                ("cat seed.txt; echo more >> seed.txt", None, &[]),
            ] {
                let mut args = json!({ "command": command });
                if let Some(workdir) = workdir {
                    args["workdir"] = json!(workdir);
                }
                let result = bash.call(args).await;
                let ToolResult::Text(text) = &result else {
                    panic!("{command}: {result:?}");
                };
                let told = std::mem::take(&mut *told.lock().unwrap());
                let paths: Vec<&str> = told.iter().map(|(path, _)| path.as_str()).collect();
                assert_eq!(paths, shown, "{command}: {text}");
                for (path, content) in &told {
                    assert!(text.contains(content.as_str()), "{command}: {path}: {text}");
                }
            }
        }
    }

    /// A project with git of its own, `seed.txt`, and build output in
    /// `target/`, with an in-place `bash` over it; snapshots when `git`.
    async fn in_place_bash(
        git: bool,
    ) -> (
        tempfile::TempDir,
        tempfile::TempDir,
        Arc<TurnLedger>,
        InPlace,
        WorkspaceBash,
    ) {
        let project = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(project.path().join("seed.txt"), "seed\n").unwrap();
        std::fs::create_dir(project.path().join("target")).unwrap();
        std::fs::write(project.path().join("target/built"), "built").unwrap();
        let status = std::process::Command::new("git")
            .args(["init", "--quiet"])
            .current_dir(project.path())
            .status()
            .unwrap();
        assert!(status.success());
        let policy = Arc::new(AgentIgnorePolicy::load(project.path()).unwrap());
        let snapshots = if git {
            let excludes = super::super::policy_text(project.path()).unwrap();
            Some(Arc::new(
                ProjectSnapshots::open(project.path(), &state.path().join("snapshots"), &excludes)
                    .await
                    .unwrap(),
            ))
        } else {
            None
        };
        let ledger = Arc::new(TurnLedger::new());
        let place = InPlace::new(project.path().to_path_buf(), ledger.clone(), snapshots);
        let base = Arc::new(WorkingTreeRepository::new(project.path().to_path_buf()));
        let workspace = Arc::new(WorkspaceRepository::new(base));
        let bash = WorkspaceBash::in_place(workspace, policy, place.clone(), None);
        (project, state, ledger, place, bash)
    }

    fn inverse(ledger: &TurnLedger) -> Vec<(String, koteli_shared::event::ChangeType, Vec<u8>)> {
        ledger
            .inverse()
            .into_iter()
            .map(|change| (change.path, change.change_type, change.new_content))
            .collect()
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn an_in_place_command_runs_in_the_project_and_its_changes_reach_the_ledger() {
        use koteli_shared::event::ChangeType;
        let (project, _state, ledger, _place, bash) = in_place_bash(true).await;

        let result = bash
            .call(json!({ "command": "git status --porcelain; ls target; echo new > made.txt; echo changed > seed.txt; echo more > target/built" }))
            .await;
        let ToolResult::Text(text) = result else {
            panic!("the command runs: {result:?}");
        };
        assert!(
            text.contains("?? seed.txt"),
            "git sees the project's own repository: {text}"
        );
        assert!(
            text.contains("built"),
            "the command sees the build output: {text}"
        );
        assert!(!text.contains("/undo cannot"), "{text}");
        assert_eq!(
            std::fs::read_to_string(project.path().join("made.txt")).unwrap(),
            "new\n"
        );
        assert_eq!(
            std::fs::read_to_string(project.path().join("seed.txt")).unwrap(),
            "changed\n"
        );
        assert_eq!(
            inverse(&ledger),
            [
                ("made.txt".to_owned(), ChangeType::Delete, Vec::new()),
                (
                    "seed.txt".to_owned(),
                    ChangeType::Modify,
                    b"seed\n".to_vec()
                ),
            ],
            "build output is not the turn's change to take back"
        );
    }

    /// T-509: the folders a command makes are noted, one without a file and
    /// one a stopped command made too; those it ran among, and what the
    /// project ignores, are not.
    #[cfg(unix)]
    #[tokio::test]
    async fn the_folders_an_in_place_command_makes_are_noted() {
        let (project, _state, ledger, place, bash) = in_place_bash(true).await;
        std::fs::create_dir(project.path().join("empty before")).unwrap();

        let result = bash
            .call(json!({ "command": "mkdir -p 'sorted/2026 may' none target/out && mv seed.txt 'sorted/2026 may/'" }))
            .await;
        assert!(matches!(result, ToolResult::Text(_)), "{result:?}");
        let made = |names: &[&str]| names.iter().map(PathBuf::from).collect::<Vec<_>>();
        assert_eq!(
            ledger.undo().made_dirs,
            made(&["sorted/2026 may", "sorted", "none"])
        );

        let slow = bash.call(json!({ "command": "mkdir late; sleep 30" }));
        assert!(
            tokio::time::timeout(Duration::from_secs(2), slow)
                .await
                .is_err()
        );
        place.settle_interrupted().await;
        assert_eq!(
            ledger.undo().made_dirs,
            made(&["sorted/2026 may", "sorted", "none", "late"])
        );
    }

    /// I-098 S7: an agent's command in place that changed files outside its
    /// part keeps them, recorded for `/undo`, its result naming them.
    #[cfg(unix)]
    #[tokio::test]
    async fn an_agents_in_place_command_outside_its_files_is_kept_and_named() {
        let (project, _state, ledger, _place, bash) = in_place_bash(true).await;
        let kept = KeptOutside::default();
        let bash = bash
            .with_write_scope([PathBuf::from("mine.txt")])
            .with_kept_outside(kept.clone());

        let inside = bash
            .call(json!({ "command": "echo ours > mine.txt" }))
            .await;
        assert!(
            matches!(&inside, ToolResult::Text(text) if !text.contains("outside")),
            "{inside:?}"
        );
        assert!(kept.paths().is_empty());

        let outside = bash
            .call(json!({ "command": "echo again > mine.txt; echo theirs > other.txt; rm seed.txt; echo ran" }))
            .await;
        let ToolResult::Text(outside) = outside else {
            panic!("a command past its files still reports its output: {outside:?}");
        };
        assert!(outside.contains("stdout:\nran"), "{outside}");
        assert!(
            outside.contains(
                "other.txt, seed.txt changed while this command ran, outside the files this \
                 agent may change (mine.txt): kept as they are, and the turn's /undo takes \
                 them back"
            ),
            "{outside}"
        );
        assert_eq!(
            std::fs::read_to_string(project.path().join("mine.txt")).unwrap(),
            "again\n"
        );
        assert_eq!(
            std::fs::read_to_string(project.path().join("other.txt")).unwrap(),
            "theirs\n"
        );
        assert!(!project.path().join("seed.txt").exists());
        assert_eq!(kept.paths(), ["other.txt", "seed.txt"]);
        assert_eq!(
            ledger.paths(),
            ["mine.txt", "other.txt", "seed.txt"],
            "all of it is the turn's to undo"
        );
    }

    /// I-098 S7 (F1): a file the user saves while an agent's command runs is
    /// never put back, and the agent's own write is kept.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_users_save_while_an_agents_command_runs_is_kept() {
        let (project, _state, _ledger, _place, bash) = in_place_bash(true).await;
        let bash = bash.with_write_scope([PathBuf::from("mine.txt")]);
        let seed = project.path().join("seed.txt");
        let user = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            std::fs::write(seed, "the user's edit\n").unwrap();
        });

        let result = bash
            .call(json!({ "command": "echo ours > mine.txt; sleep 1" }))
            .await;
        user.await.unwrap();

        assert!(matches!(&result, ToolResult::Text(_)), "{result:?}");
        assert_eq!(
            std::fs::read_to_string(project.path().join("seed.txt")).unwrap(),
            "the user's edit\n",
            "the user's save is kept"
        );
        assert_eq!(
            std::fs::read_to_string(project.path().join("mine.txt")).unwrap(),
            "ours\n",
            "the agent's own write is kept"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn without_git_an_in_place_command_says_undo_cannot_take_it_back() {
        let (project, _state, ledger, _place, bash) = in_place_bash(false).await;

        let result = bash.call(json!({ "command": "echo new > made.txt" })).await;
        let ToolResult::Text(text) = result else {
            panic!("the command runs: {result:?}");
        };
        assert!(text.contains(UNTRACKED), "{text}");
        assert!(project.path().join("made.txt").exists());
        assert!(ledger.inverse().is_empty());
        assert_eq!(
            ledger.undo().untaken,
            [UNTAKEN_WITHOUT_GIT],
            "/undo names it (I-098 S7)"
        );

        let scoped = bash.with_write_scope([PathBuf::from("mine.txt")]);
        let refused = scoped
            .call(json!({ "command": "echo ours > mine.txt" }))
            .await;
        assert!(
            matches!(&refused, ToolResult::Error(error) if error.contains("needs git on the PATH")),
            "{refused:?}"
        );
        assert!(
            !project.path().join("mine.txt").exists(),
            "an agent's command did not run"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_command_dropped_while_it_runs_is_recorded_at_the_turns_end() {
        let (project, _state, ledger, place, bash) = in_place_bash(true).await;
        let run = bash.call(json!({ "command": "echo new > made.txt; sleep 4" }));
        let dropped = tokio::time::timeout(Duration::from_secs(2), run).await;
        assert!(dropped.is_err(), "the command was still running");
        assert!(project.path().join("made.txt").exists());
        assert!(ledger.inverse().is_empty(), "nothing recorded while it ran");

        place.settle_interrupted().await;
        assert_eq!(ledger.paths(), ["made.txt"]);
        place.settle_interrupted().await;
        assert_eq!(ledger.paths(), ["made.txt"], "settled once");
    }

    /// I-098 S7 (F4): a turn's end prunes the snapshots older than a day
    /// that the index no longer holds.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_turns_end_prunes_old_snapshots() {
        let (project, state, _ledger, place, bash) = in_place_bash(true).await;
        for content in ["one", "two"] {
            let ran = bash
                .call(json!({ "command": format!("echo {content} > seed.txt") }))
                .await;
            assert!(matches!(ran, ToolResult::Text(_)), "{ran:?}");
        }
        fn objects(path: &Path) -> Vec<PathBuf> {
            match std::fs::read_dir(path) {
                Ok(entries) => entries
                    .flatten()
                    .flat_map(|entry| objects(&entry.path()))
                    .collect(),
                Err(_) if path.is_file() => vec![path.to_path_buf()],
                Err(_) => Vec::new(),
            }
        }
        let directory = state.path().join("snapshots/objects");
        let old = std::time::SystemTime::now() - Duration::from_secs(2 * 24 * 60 * 60);
        let aged = objects(&directory);
        for object in &aged {
            std::fs::File::open(object)
                .unwrap()
                .set_modified(old)
                .unwrap();
        }

        place.end_turn().await;

        let left = objects(&directory);
        assert!(
            left.len() < aged.len(),
            "nothing was pruned: {} objects",
            left.len()
        );
        let again = bash
            .call(json!({ "command": "echo three > seed.txt" }))
            .await;
        assert!(
            matches!(&again, ToolResult::Text(text) if !text.contains("/undo cannot")),
            "{again:?}"
        );
        assert_eq!(
            std::fs::read_to_string(project.path().join("seed.txt")).unwrap(),
            "three\n"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn ignored_build_output_is_not_staged() {
        let (_root, workspace, bash) = host_bash();

        let result = bash
            .call(json!({
                "command": "mkdir -p target/debug && printf x > target/debug/out && echo ok"
            }))
            .await;

        assert!(matches!(result, ToolResult::Text(_)), "{result:?}");
        assert!(
            !workspace
                .exists(Path::new("target/debug/out"))
                .await
                .unwrap(),
            "build output must not enter the turn overlay"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn ignored_secret_files_are_not_staged() {
        let (_root, workspace, bash) = host_bash();

        let result = bash
            .call(json!({ "command": "printf 'SECRET=1' > .env; echo ok" }))
            .await;

        assert!(matches!(result, ToolResult::Text(_)), "{result:?}");
        assert!(
            !workspace.exists(Path::new(".env")).await.unwrap(),
            "a command-created .env must stay out of the overlay"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_command_created_symlink_is_not_followed_or_staged() {
        let (_root, workspace, bash) = host_bash();

        let result = bash
            .call(json!({ "command": "ln -s /etc/passwd leak; echo ok" }))
            .await;

        assert!(matches!(result, ToolResult::Text(_)), "{result:?}");
        assert!(
            !workspace.exists(Path::new("leak")).await.unwrap(),
            "a link out of the sandbox must not become a staged file"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_symlink_replacing_a_file_does_not_stage_a_deletion() {
        let (root, workspace, bash) = host_bash();
        std::fs::write(root.path().join("a.txt"), b"a").unwrap();

        let result = bash
            .call(json!({ "command": "ln -sf /etc/passwd a.txt; echo ok" }))
            .await;

        let ToolResult::Text(text) = result else {
            panic!("the command output must survive: {result:?}");
        };
        assert!(
            text.contains("a.txt is a symlink and was not staged"),
            "{text}"
        );
        assert_eq!(
            workspace.read_file(Path::new("a.txt")).await.unwrap(),
            b"a",
            "the original file must stay in the overlay"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_symlink_replacing_a_directory_does_not_stage_deletions() {
        let (root, workspace, bash) = host_bash();
        std::fs::create_dir_all(root.path().join("dir")).unwrap();
        std::fs::write(root.path().join("dir/file.txt"), b"kept").unwrap();

        let result = bash
            .call(json!({ "command": "rm -r dir; ln -s /etc dir; echo ok" }))
            .await;

        let ToolResult::Text(text) = result else {
            panic!("the command output must survive: {result:?}");
        };
        assert!(
            text.contains("dir is a symlink and was not staged"),
            "{text}"
        );
        assert_eq!(
            workspace
                .read_file(Path::new("dir/file.txt"))
                .await
                .unwrap(),
            b"kept",
            "the original file must stay in the overlay"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn execute_reports_the_staging_error_once() {
        let (_root, _workspace, bash) = host_bash();

        let error = bash
            .executor
            .execute(
                Invocation::Shell("printf x > blocked.txt; chmod 000 blocked.txt".into()),
                None,
                Duration::from_secs(10),
            )
            .await
            .unwrap_err();

        assert_eq!(
            error.matches("failed to stage sandbox changes").count(),
            1,
            "{error}"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_staging_failure_keeps_the_command_output() {
        let (_root, _workspace, bash) = host_bash();

        let result = bash
            .call(json!({
                "command": "printf x > blocked.txt; chmod 000 blocked.txt; printf 'hello\\n'"
            }))
            .await;

        let ToolResult::Text(text) = result else {
            panic!("the command output must survive a staging failure: {result:?}");
        };
        assert!(text.contains("stdout:\nhello"), "{text}");
        assert!(text.contains("staging warnings:"), "{text}");
        assert!(
            text.contains("Permission denied") || text.contains("permission denied"),
            "{text}"
        );
    }

    #[derive(Default)]
    struct RecordingSink {
        chunks: Mutex<Vec<Vec<u8>>>,
        first_at: Mutex<Option<Instant>>,
    }

    impl ToolOutputSink for RecordingSink {
        fn output(&self, _stream: koteli_core::tool::ToolOutputStream, bytes: &[u8]) {
            self.first_at
                .lock()
                .expect("recording sink")
                .get_or_insert_with(Instant::now);
            self.chunks
                .lock()
                .expect("recording sink")
                .push(bytes.to_vec());
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_streaming_host_bash_call_reports_output_while_it_runs() {
        let (_root, _workspace, bash) = host_bash();
        let call = ToolCall {
            id: "call-1".into(),
            name: "bash".into(),
            args: json!({ "command": "printf 'one\\n'; sleep 0.2; printf 'two\\n'" }),
        };
        let sink = Arc::new(RecordingSink::default());

        let result = bash.invoke_streaming(&call, Some(sink.clone())).await;

        let ToolResult::Text(text) = result else {
            panic!("a zero exit is text: {result:?}");
        };
        assert!(text.contains("one\n"), "{text}");
        assert!(text.contains("two\n"), "{text}");
        let first_at = sink
            .first_at
            .lock()
            .expect("recording sink")
            .expect("the first chunk reached the sink");
        assert!(
            first_at.elapsed() >= Duration::from_millis(150),
            "output arrived before the command finished its sleep"
        );
        assert!(
            !sink.chunks.lock().expect("recording sink").is_empty(),
            "the sink saw the command's output"
        );
    }

    /// A turn transaction over `workspace`, already begun.
    async fn turn(
        workspace: &Arc<WorkspaceRepository>,
    ) -> koteli_core::repository::WorkspaceTurnTransaction {
        use koteli_core::tool::TurnTransaction;
        let transaction = koteli_core::repository::WorkspaceTurnTransaction::new(
            workspace.clone(),
            koteli_shared::id::TaskId::new(),
            koteli_shared::id::AgentId::new(),
        );
        transaction.begin().await.unwrap();
        transaction
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_command_does_not_move_the_version_a_later_rewrite_is_checked_against() {
        use koteli_core::tool::TurnTransaction;
        let (root, workspace, bash) = host_bash();
        let transaction = turn(&workspace).await;
        workspace.read_file(Path::new("seed.txt")).await.unwrap();
        std::fs::write(root.path().join("seed.txt"), "edited by hand\n").unwrap();

        let result = bash.call(json!({ "command": "true" })).await;
        assert!(matches!(result, ToolResult::Text(_)), "{result:?}");
        workspace
            .write_file(Path::new("seed.txt"), b"rewritten from the first read\n")
            .await
            .unwrap();

        let error = transaction.commit().await.unwrap_err();
        assert!(error.contains("seed.txt"), "{error}");
        assert_eq!(
            std::fs::read(root.path().join("seed.txt")).unwrap(),
            b"edited by hand\n"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_command_edits_the_version_it_was_given() {
        use koteli_core::tool::TurnTransaction;
        let (root, workspace, bash) = host_bash();
        let transaction = turn(&workspace).await;
        workspace.read_file(Path::new("seed.txt")).await.unwrap();
        std::fs::write(root.path().join("seed.txt"), "edited by hand\n").unwrap();

        let result = bash
            .call(json!({ "command": "echo appended >> seed.txt" }))
            .await;
        assert!(matches!(result, ToolResult::Text(_)), "{result:?}");

        transaction.commit().await.unwrap();
        assert_eq!(
            std::fs::read(root.path().join("seed.txt")).unwrap(),
            b"edited by hand\nappended\n",
            "the command built on the edit it was given, so nothing is lost"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn an_edit_made_while_the_command_runs_conflicts() {
        use koteli_core::tool::TurnTransaction;
        let (root, workspace, bash) = host_bash();
        let transaction = turn(&workspace).await;
        let project = root.path().join("seed.txt");

        let command = format!(
            "echo outside >> '{}'; echo inside >> seed.txt",
            project.display()
        );
        let result = bash.call(json!({ "command": command })).await;
        assert!(matches!(result, ToolResult::Text(_)), "{result:?}");

        let error = transaction.commit().await.unwrap_err();
        assert!(error.contains("seed.txt"), "{error}");
        assert_eq!(std::fs::read(&project).unwrap(), b"seed\noutside\n");
    }

    #[test]
    fn known_project_commands_run_without_confirmation() {
        for command in [
            "rg TODO src",
            "cargo test --workspace",
            "cargo fmt --all",
            "git diff",
            "pnpm lint",
            "echo generated > src/generated.txt",
        ] {
            assert!(!command_requires_confirmation(command), "{command}");
        }
    }

    #[test]
    fn escaping_unknown_and_high_risk_commands_require_confirmation() {
        for command in [
            "type C:\\Users\\person\\.env",
            "cat ../../secret",
            "rm -rf src",
            "curl https://example.com",
            "python script.py",
            "./project-script",
            "echo $(whoami)",
        ] {
            assert!(command_requires_confirmation(command), "{command}");
        }
    }
}
