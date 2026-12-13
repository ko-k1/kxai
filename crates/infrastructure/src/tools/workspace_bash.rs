use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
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
use koteli_core::repository::content_hash;
use koteli_core::turn_checks::{TurnCheckRun, TurnChecks};

use super::AgentIgnorePolicy;
use super::render_process_output;

/// OCI-backed shell tool whose filesystem changes are reconciled into the
/// same per-turn overlay used by repository file tools.
pub struct WorkspaceBash {
    executor: WorkspaceExecutor,
    /// Interactive capability for this turn, or `None` when the turn did not
    /// request an interactive shell. Only host mode uses it.
    interactive: Option<super::InteractiveTurn>,
}

/// What a [`WorkspaceExecutor`] runs.
pub enum Invocation {
    /// A command line for the platform shell (`/bin/sh -lc` in OCI).
    Shell(String),
    /// A bare program name and its arguments, passed as argv with no shell.
    Program { program: String, args: Vec<String> },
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
}

enum WorkspaceShellRunner {
    Oci(OciSandboxRunner),
    UntrustedHost,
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
        }
    }

    pub fn untrusted_host(
        workspace: Arc<WorkspaceRepository>,
        policy: Arc<AgentIgnorePolicy>,
    ) -> Self {
        Self {
            executor: WorkspaceExecutor::untrusted_host(workspace, policy),
            interactive: None,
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
            runner: WorkspaceShellRunner::Oci(runner),
            recorder: None,
            checks: None,
            write_scope: None,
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
        }
    }

    /// Where this executor records policy refusals, when it does; the
    /// command tools that run through it record theirs there too.
    pub fn recorder(&self) -> Option<&DecisionRecorder> {
        self.recorder.as_ref()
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

    /// Let a run change only `files`, workspace-relative: a run that changed
    /// any other file stages none of its changes, and its warning names the
    /// files, while its output is kept.
    ///
    /// WHY all or none: a command's changes are one effect, and staging only
    /// the allowed ones could leave a half-made change; WHY checked here,
    /// against the run's own copy: what another agent stages meanwhile is
    /// never mistaken for this command's (ADR-0024 Decision 4).
    pub fn with_write_scope(mut self, files: impl IntoIterator<Item = PathBuf>) -> Self {
        self.write_scope = Some(files.into_iter().collect());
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
        matches!(self.runner, WorkspaceShellRunner::Oci(_))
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
            Invocation::Program { program, .. } => program.clone(),
        };
        // WHY only at the turn's root: validation runs there, and the same
        // command in a subdirectory checks something else.
        let check = self
            .checks
            .as_ref()
            .filter(|_| workdir.is_none())
            .and_then(|checks| {
                let line = match &invocation {
                    Invocation::Shell(command) => command.trim().to_owned(),
                    Invocation::Program { program, args } => std::iter::once(program.as_str())
                        .chain(args.iter().map(String::as_str))
                        .collect::<Vec<_>>()
                        .join(" "),
                };
                checks
                    .check_of(&line)
                    .map(|check| (checks.clone(), check.to_owned(), line))
            });
        let narrowed = self
            .checks
            .as_ref()
            .filter(|_| check.is_none())
            .and_then(|checks| match &invocation {
                Invocation::Shell(command) => checks.narrowed_note(command),
                Invocation::Program { program, args } => checks.narrowed_note(
                    &std::iter::once(program.as_str())
                        .chain(args.iter().map(String::as_str))
                        .collect::<Vec<_>>()
                        .join(" "),
                ),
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
            (WorkspaceShellRunner::Oci(runner), Invocation::Shell(command)) => {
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
            (WorkspaceShellRunner::Oci(runner), Invocation::Program { program, args }) => {
                runner
                    .run_program(materialization.path(), &program, &args, workdir, timeout)
                    .await
            }
            (WorkspaceShellRunner::UntrustedHost, invocation) => {
                let paths = ProjectPathResolver::new(materialization.path())
                    .map_err(|error| error.to_string())?;
                match invocation {
                    Invocation::Shell(command) => {
                        let runner = ProcessRunner::new_shell(
                            paths,
                            ShellPolicy::development_tools().with_sandbox(false),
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
                }
            }
        };
        let mut output = match result {
            Ok(output) => output,
            Err(error) => {
                self.record_refusal(&subject, &error).await;
                return Err(error.to_string());
            }
        };
        // WHY in the output: the model reads it with the result it is about.
        if let Some(note) = narrowed {
            if !output.stderr.is_empty() && !output.stderr.ends_with(b"\n") {
                output.stderr.push(b'\n');
            }
            output.stderr.extend_from_slice(note.as_bytes());
            output.stderr.push(b'\n');
        }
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
}

#[async_trait]
impl Tool for WorkspaceBash {
    fn def(&self) -> ToolDef {
        let description = match &self.executor.runner {
            WorkspaceShellRunner::Oci(_) => {
                "Execute a shell command in a networkless OCI sandbox at stable /workspace. Normal command results, including nonzero exits, stage filesystem changes for the current turn."
            }
            WorkspaceShellRunner::UntrustedHost => {
                "WARNING: UNTRUSTED HOST COMMAND. This runs with your operating-system permissions and may access or modify files, credentials, processes, or network resources outside the transactional workspace. External side effects cannot be detected or rolled back. Relative workspace changes are staged for the current turn."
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
            WorkspaceShellRunner::Oci(_) => false,
            WorkspaceShellRunner::UntrustedHost => args
                .get("command")
                .and_then(Value::as_str)
                .is_none_or(command_requires_confirmation),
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
        let receiver = if matches!(&self.executor.runner, WorkspaceShellRunner::UntrustedHost) {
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
        if !executed.staging_warnings.is_empty() {
            text.push_str("\n\nstaging warnings:");
            for warning in &executed.staging_warnings {
                text.push_str("\n- ");
                text.push_str(warning);
            }
            text.push_str("\nSome changes were not staged for the turn.");
        }
        ToolResult::Text(text)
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

    /// F14: a narrower run of a validation command is told, in its output,
    /// that it is not kept as evidence; the exact command is not.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_narrowed_validation_run_is_told_it_is_not_kept() {
        let (_root, _workspace, bash) = host_bash();
        let checks = Arc::new(TurnChecks::new(vec![(
            "Tests".into(),
            "cat seed.txt".into(),
        )]));
        let bash = bash.with_checks(checks.clone());

        let narrowed = bash.call(json!({ "command": "cat seed.txt -n" })).await;
        let exact = bash.call(json!({ "command": "cat seed.txt" })).await;

        let ToolResult::Text(narrowed) = narrowed else {
            panic!("the run succeeds: {narrowed:?}");
        };
        assert!(
            narrowed.contains("is not the project's Tests command (`cat seed.txt`)"),
            "{narrowed}"
        );
        let ToolResult::Text(exact) = exact else {
            panic!("the run succeeds: {exact:?}");
        };
        assert!(!exact.contains("not kept as evidence"), "{exact}");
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
