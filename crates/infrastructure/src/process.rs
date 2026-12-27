pub mod firecracker;
mod oci;
#[cfg(unix)]
mod pty;
mod refused;

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};
use std::process::ExitStatus;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use koteli_core::tool::{ToolOutputSink, ToolOutputStream};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio::time::MissedTickBehavior;

pub use oci::{
    AgentSandboxConfig, AgentShellConfig, AgentShellMode, BuildContainer, ContainerMount,
    OciRuntime, OciSandboxRunner,
};

use crate::project_path::{ProjectPathError, ProjectPathResolver};

/// Maximum bytes retained independently for stdout and stderr.
pub const MAX_PROCESS_STREAM_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct CommandPolicy {
    allow_execute: bool,
    allowed_programs: BTreeSet<String>,
    max_timeout: Duration,
}

impl CommandPolicy {
    pub fn denied() -> Self {
        Self {
            allow_execute: false,
            allowed_programs: BTreeSet::new(),
            max_timeout: Duration::from_secs(60),
        }
    }

    pub fn development_tools() -> Self {
        Self {
            allow_execute: true,
            allowed_programs: ["cargo", "git", "rustc"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
            max_timeout: Duration::from_secs(120),
        }
    }

    /// Allow exactly `program`, as an operator-declared command tool runs it.
    pub fn single_program(program: &str) -> Self {
        Self {
            allow_execute: true,
            allowed_programs: [program.to_owned()].into_iter().collect(),
            max_timeout: Duration::from_secs(120),
        }
    }

    /// This policy, its runs stopped after `limit` at most.
    pub fn with_max_timeout(mut self, limit: Duration) -> Self {
        self.max_timeout = limit;
        self
    }

    pub fn permits_execute(&self) -> bool {
        self.allow_execute
    }

    fn validate(&self, program: &str, args: &[String]) -> Result<(), ProcessError> {
        if !self.allow_execute {
            return Err(ProcessError::ExecutionDenied);
        }
        if program.is_empty()
            || Path::new(program).components().count() != 1
            || !self.allowed_programs.contains(program)
        {
            return Err(ProcessError::ProgramDenied(program.to_owned()));
        }
        for argument in args {
            if argument.contains('\0') || argument_escapes_root(argument) {
                return Err(ProcessError::UnsafeArgument(argument.clone()));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct ShellPolicy {
    allow_shell: bool,
    max_timeout: Duration,
    /// Directories a recursive `rm` may not take, by their own path or a
    /// parent's: the user's home and the project.
    kept: Vec<PathBuf>,
    sandboxed: bool,
}

impl ShellPolicy {
    pub fn denied() -> Self {
        Self {
            allow_shell: false,
            max_timeout: Duration::from_secs(60),
            kept: Vec::new(),
            sandboxed: false,
        }
    }

    pub fn development_tools() -> Self {
        Self {
            allow_shell: true,
            max_timeout: Duration::from_secs(120),
            kept: koteli_shared::config_dir::home_root().into_iter().collect(),
            sandboxed: true,
        }
    }

    /// This policy, refusing also a recursive `rm` of `project` or of a
    /// directory that holds it.
    pub fn keeping(mut self, project: &Path) -> Self {
        self.kept.push(project.to_path_buf());
        self
    }

    pub fn with_sandbox(mut self, sandboxed: bool) -> Self {
        self.sandboxed = sandboxed;
        self
    }

    pub fn permits_shell(&self) -> bool {
        self.allow_shell
    }

    pub fn is_sandboxed(&self) -> bool {
        self.sandboxed
    }

    fn validate(&self, command: &str) -> Result<(), ProcessError> {
        if !self.allow_shell {
            return Err(ProcessError::ShellDenied);
        }
        match refused::refused(command, &self.kept) {
            Some(pattern) => Err(ProcessError::BlockedCommand(pattern.to_owned())),
            None => Ok(()),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ProcessError {
    #[error("process execution is not authorized")]
    ExecutionDenied,
    #[error("shell execution is not authorized")]
    ShellDenied,
    #[error("program {0} is not allowed by command policy")]
    ProgramDenied(String),
    #[error("command contains blocked pattern: {0}")]
    BlockedCommand(String),
    #[error("argument {0:?} may address content outside the project")]
    UnsafeArgument(String),
    #[error(transparent)]
    InvalidWorkdir(#[from] ProjectPathError),
    #[error("failed to execute process: {0}")]
    Io(String),
    #[error("process timed out after {0:?}")]
    Timeout(Duration),
    #[error("OCI sandbox runtime is unavailable: {0}")]
    SandboxRuntimeUnavailable(String),
    #[error("OCI sandbox image is unavailable locally: {0}")]
    SandboxImageUnavailable(String),
    #[error("{stream} exceeded the {limit}-byte capture limit")]
    OutputLimitExceeded { stream: &'static str, limit: usize },
}

impl ProcessError {
    /// The audit reason when the shell or command policy refused the run
    /// before any process started, or `None` for every other failure.
    ///
    /// WHY fixed text: the audit trail never holds a command line or an
    /// argument value, which can carry a secret the model read
    /// (`docs/core/security-model.md#audit-trail`). A blocked pattern is the
    /// policy's own text, so it may be named.
    pub fn policy_refusal(&self) -> Option<String> {
        match self {
            Self::ExecutionDenied => Some("process execution is not authorized".into()),
            Self::ShellDenied => Some("shell execution is not authorized".into()),
            Self::ProgramDenied(_) => Some("the program is not allowed by command policy".into()),
            Self::BlockedCommand(pattern) => {
                Some(format!("the command contains blocked pattern: {pattern}"))
            }
            Self::UnsafeArgument(_) => {
                Some("an argument may address content outside the project".into())
            }
            Self::InvalidWorkdir(_)
            | Self::Io(_)
            | Self::Timeout(_)
            | Self::SandboxRuntimeUnavailable(_)
            | Self::SandboxImageUnavailable(_)
            | Self::OutputLimitExceeded { .. } => None,
        }
    }
}

/// What ended a process that did not end by itself.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Killed {
    /// A signal, by the system's name for it: `Terminated`, `Killed`.
    #[error("killed by a signal: {0}")]
    Signal(String),
    #[error("stopped at its time limit of {0:?}")]
    TimeLimit(Duration),
}

#[derive(Debug)]
pub struct ProcessOutput {
    /// `-1` when the process was killed: it has none.
    pub exit_code: i32,
    pub killed: Option<Killed>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// A [`ToolOutputSink`] that discards all output, used when no caller is
/// listening but the PTY runner still requires a sink.
struct NoopSink;

impl ToolOutputSink for NoopSink {}

#[derive(Debug)]
pub(crate) struct CapturedOutput {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// The exit code of a process that ended, and what killed it if it was.
///
/// WHY the terminal library's status for every process: it names the signal,
/// and gives a killed process the exit code 1, which reads as the command's
/// own failure (T-498).
fn how_it_ended(status: &portable_pty::ExitStatus) -> (i32, Option<Killed>) {
    match status.signal() {
        Some(signal) => (-1, Some(Killed::Signal(signal.to_owned()))),
        None => (status.exit_code() as i32, None),
    }
}

impl CapturedOutput {
    fn into_output(self) -> ProcessOutput {
        let (exit_code, killed) = how_it_ended(&self.status.into());
        ProcessOutput {
            exit_code,
            killed,
            stdout: self.stdout,
            stderr: self.stderr,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ProcessRunner {
    paths: ProjectPathResolver,
    policy: CommandPolicy,
    shell_policy: Option<ShellPolicy>,
    /// Whether a program runs as a project check does: credentials kept out
    /// of its environment and cargo's color off.
    check_env: bool,
}

impl ProcessRunner {
    pub fn new(paths: ProjectPathResolver, policy: CommandPolicy) -> Self {
        Self {
            paths,
            policy,
            shell_policy: None,
            check_env: false,
        }
    }

    pub fn new_shell(paths: ProjectPathResolver, shell_policy: ShellPolicy) -> Self {
        Self {
            paths,
            policy: CommandPolicy::denied(),
            shell_policy: Some(shell_policy),
            check_env: false,
        }
    }

    /// This runner, its programs run in a project check's environment.
    pub fn with_check_env(mut self) -> Self {
        self.check_env = true;
        self
    }

    pub fn policy(&self) -> &CommandPolicy {
        &self.policy
    }

    pub fn shell_policy(&self) -> Option<&ShellPolicy> {
        self.shell_policy.as_ref()
    }

    pub async fn run(
        &self,
        program: &str,
        args: &[String],
        workdir: Option<&Path>,
        requested_timeout: Duration,
    ) -> Result<ProcessOutput, ProcessError> {
        self.policy.validate(program, args)?;
        let workdir = self.resolve_workdir(workdir)?;
        let timeout = requested_timeout.min(self.policy.max_timeout);

        let mut command = Command::new(program);
        command.args(args).current_dir(workdir);
        if self.check_env {
            crate::validation::check_env(&mut command);
        }
        let output = run_bounded_output(command, timeout, MAX_PROCESS_STREAM_BYTES).await?;

        Ok(output.into_output())
    }

    /// [`Self::run`], reporting output to `sink` while the process runs.
    pub async fn run_streaming(
        &self,
        program: &str,
        args: &[String],
        workdir: Option<&Path>,
        requested_timeout: Duration,
        sink: &dyn ToolOutputSink,
    ) -> Result<ProcessOutput, ProcessError> {
        self.policy.validate(program, args)?;
        let workdir = self.resolve_workdir(workdir)?;
        let timeout = requested_timeout.min(self.policy.max_timeout);

        let mut command = Command::new(program);
        command.args(args).current_dir(workdir);
        if self.check_env {
            crate::validation::check_env(&mut command);
        }
        let output =
            run_bounded_output_streaming(command, timeout, MAX_PROCESS_STREAM_BYTES, Some(sink))
                .await?;

        Ok(output.into_output())
    }

    pub async fn run_shell(
        &self,
        command: &str,
        workdir: Option<&Path>,
        requested_timeout: Duration,
    ) -> Result<ProcessOutput, ProcessError> {
        self.run_shell_with_sink(command, workdir, requested_timeout, None)
            .await
    }

    /// [`Self::run_shell`], reporting output to `sink` while it runs.
    pub async fn run_shell_streaming(
        &self,
        command: &str,
        workdir: Option<&Path>,
        requested_timeout: Duration,
        sink: Arc<dyn ToolOutputSink>,
    ) -> Result<ProcessOutput, ProcessError> {
        self.run_shell_with_sink(command, workdir, requested_timeout, Some(sink))
            .await
    }

    /// [`Self::run_shell_streaming`], but the command runs in a real
    /// pseudo-terminal so it can prompt for input, and `input_rx` feeds lines
    /// into the command's terminal as they arrive. Only host mode uses this;
    /// OCI delegates through its own interactive path.
    #[cfg(unix)]
    pub async fn run_shell_interactive_streaming(
        &self,
        command: String,
        workdir: Option<&Path>,
        requested_timeout: Duration,
        sink: Arc<dyn ToolOutputSink>,
        input_rx: std::sync::mpsc::Receiver<String>,
    ) -> Result<ProcessOutput, ProcessError> {
        self.shell_policy
            .as_ref()
            .ok_or(ProcessError::ShellDenied)?
            .validate(&command)?;

        let workdir = self.resolve_workdir(workdir)?;
        let timeout = requested_timeout.min(self.shell_policy.as_ref().unwrap().max_timeout);

        pty::run_shell_interactive_streaming(command, Some(workdir), timeout, sink, input_rx).await
    }

    /// Non-unix platforms: interactive PTY input is not yet available.
    #[cfg(not(unix))]
    pub async fn run_shell_interactive_streaming(
        &self,
        _command: String,
        _workdir: Option<&Path>,
        _requested_timeout: Duration,
        _sink: Arc<dyn ToolOutputSink>,
        _input_rx: std::sync::mpsc::Receiver<String>,
    ) -> Result<ProcessOutput, ProcessError> {
        Err(ProcessError::Io(
            "interactive bash is not available on this platform yet".into(),
        ))
    }

    async fn run_shell_with_sink(
        &self,
        command: &str,
        workdir: Option<&Path>,
        requested_timeout: Duration,
        sink: Option<Arc<dyn ToolOutputSink>>,
    ) -> Result<ProcessOutput, ProcessError> {
        let shell_policy = self
            .shell_policy
            .as_ref()
            .ok_or(ProcessError::ShellDenied)?;
        shell_policy.validate(command)?;

        let workdir = self.resolve_workdir(workdir)?;
        let timeout = requested_timeout.min(shell_policy.max_timeout);
        let sink = sink.unwrap_or_else(|| Arc::new(NoopSink));

        #[cfg(unix)]
        {
            // Host-mode shell commands always run in a real pseudo-terminal so
            // programs that need a terminal (sudo, passwd, ssh, read -p, y/n
            // prompts) work by default instead of hanging on /dev/null stdin.
            // No input channel is attached: the caller does not answer.
            let (_tx, rx) = std::sync::mpsc::channel();
            pty::run_shell_interactive_streaming(
                command.to_owned(),
                Some(workdir),
                timeout,
                sink,
                rx,
            )
            .await
        }

        #[cfg(windows)]
        {
            let mut cmd = if which::which("pwsh").is_ok() {
                let mut cmd = Command::new("pwsh");
                cmd.arg("-NoProfile")
                    .arg("-NonInteractive")
                    .arg("-Command")
                    .arg(command);
                cmd
            } else {
                let mut cmd = Command::new("cmd");
                cmd.arg("/C").arg(command);
                cmd
            };
            cmd.current_dir(workdir);

            let output = run_bounded_output_streaming(
                cmd,
                timeout,
                MAX_PROCESS_STREAM_BYTES,
                Some(sink.as_ref()),
            )
            .await?;

            Ok(output.into_output())
        }
    }

    fn resolve_workdir(&self, workdir: Option<&Path>) -> Result<std::path::PathBuf, ProcessError> {
        Ok(self
            .paths
            .resolve_directory(workdir.unwrap_or_else(|| Path::new(".")))?)
    }
}

pub(crate) async fn run_bounded_output(
    command: Command,
    timeout: Duration,
    max_stream_bytes: usize,
) -> Result<CapturedOutput, ProcessError> {
    run_bounded_output_streaming(command, timeout, max_stream_bytes, None).await
}

/// [`run_bounded_output`], reporting each read chunk to `sink` while the
/// command runs. The sink is display-only: the captured output is unchanged.
pub(crate) async fn run_bounded_output_streaming(
    mut command: Command,
    timeout: Duration,
    max_stream_bytes: usize,
    sink: Option<&dyn ToolOutputSink>,
) -> Result<CapturedOutput, ProcessError> {
    command
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|error| ProcessError::Io(error.to_string()))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| ProcessError::Io("child stdout was not captured".into()))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| ProcessError::Io("child stderr was not captured".into()))?;

    let operation = async {
        let (mut stdout, mut stderr) = (Some(stdout), Some(stderr));
        let (mut stdout_bytes, mut stderr_bytes) = (Vec::new(), Vec::new());
        let (mut stdout_chunk, mut stderr_chunk) = ([0_u8; 8192], [0_u8; 8192]);
        let mut status = None;
        let mut drain_deadline = None;
        let mut tick = tokio::time::interval(Duration::from_millis(50));
        tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
        // WHY one loop instead of joining "wait" with "read to EOF": a
        // background grandchild (`server &`, a forking test runner) inherits
        // the pipes and holds them open after the command itself exits, so
        // EOF never comes and a finished command was reported as a timeout.
        // After exit, output is drained only for `OUTPUT_DRAIN_GRACE`.
        while status.is_none() || stdout.is_some() || stderr.is_some() {
            tokio::select! {
                read = read_open(&mut stdout, &mut stdout_chunk) => {
                    let read = read.map_err(|error| ProcessError::Io(error.to_string()))?;
                    if read == 0 {
                        stdout = None;
                    } else {
                        append_bounded(&mut stdout_bytes, &stdout_chunk[..read], "stdout", max_stream_bytes)?;
                        if let Some(sink) = sink {
                            sink.output(ToolOutputStream::Stdout, &stdout_chunk[..read]);
                        }
                    }
                }
                read = read_open(&mut stderr, &mut stderr_chunk) => {
                    let read = read.map_err(|error| ProcessError::Io(error.to_string()))?;
                    if read == 0 {
                        stderr = None;
                    } else {
                        append_bounded(&mut stderr_bytes, &stderr_chunk[..read], "stderr", max_stream_bytes)?;
                        if let Some(sink) = sink {
                            sink.output(ToolOutputStream::Stderr, &stderr_chunk[..read]);
                        }
                    }
                }
                exited = child.wait(), if status.is_none() => {
                    status = Some(exited.map_err(|error| ProcessError::Io(error.to_string()))?);
                    drain_deadline = Some(tokio::time::Instant::now() + OUTPUT_DRAIN_GRACE);
                }
                _ = tick.tick(), if sink.is_some() => {
                    if let Some(sink) = sink {
                        sink.tick();
                    }
                }
                () = sleep_until_some(drain_deadline) => break,
            }
        }
        let status = status.ok_or_else(|| ProcessError::Io("child exit status was lost".into()))?;
        Ok::<CapturedOutput, ProcessError>(CapturedOutput {
            status,
            stdout: stdout_bytes,
            stderr: stderr_bytes,
        })
    };

    match tokio::time::timeout(timeout, operation).await {
        Ok(Ok(output)) => Ok(output),
        Ok(Err(error)) => {
            terminate_child(&mut child).await;
            Err(error)
        }
        Err(_) => {
            terminate_child(&mut child).await;
            Err(ProcessError::Timeout(timeout))
        }
    }
}

/// How long output is still drained after the child exits.
///
/// WHY bounded: pipes held open by a background grandchild never reach EOF;
/// output written before the exit is normally already buffered in the pipe.
const OUTPUT_DRAIN_GRACE: Duration = Duration::from_millis(500);

/// Read from `stream` while it is open; a closed stream never resolves.
///
/// WHY: `select!` builds every branch's future even when disabled, so the
/// closed case must be a pending future rather than an unwrap. `read` is
/// cancel-safe, so a losing branch drops no bytes.
async fn read_open(
    stream: &mut Option<impl AsyncRead + Unpin>,
    chunk: &mut [u8],
) -> std::io::Result<usize> {
    match stream {
        Some(stream) => stream.read(chunk).await,
        None => std::future::pending().await,
    }
}

async fn sleep_until_some(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

fn append_bounded(
    output: &mut Vec<u8>,
    chunk: &[u8],
    stream_name: &'static str,
    limit: usize,
) -> Result<(), ProcessError> {
    if output.len().saturating_add(chunk.len()) > limit {
        return Err(ProcessError::OutputLimitExceeded {
            stream: stream_name,
            limit,
        });
    }
    output.extend_from_slice(chunk);
    Ok(())
}

async fn terminate_child(child: &mut tokio::process::Child) {
    if child.try_wait().ok().flatten().is_none() {
        let _ = child.kill().await;
    }
    let _ = child.wait().await;
}

pub(crate) fn argument_escapes_root(argument: &str) -> bool {
    if argument.starts_with('@') {
        // Response files can smuggle additional unchecked arguments.
        return true;
    }
    let candidate = argument
        .rsplit_once('=')
        .map(|(_, value)| value)
        .unwrap_or(argument);
    let candidate = candidate
        .strip_prefix("-C")
        .filter(|value| !value.is_empty())
        .unwrap_or(candidate)
        .trim_matches(['"', '\'']);
    let path = Path::new(candidate);
    path.is_absolute()
        || path
            .components()
            .any(|component| matches!(component, Component::ParentDir | Component::Prefix(_)))
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::Duration;

    use koteli_core::tool::{ToolOutputSink, ToolOutputStream};

    use super::{
        CommandPolicy, ProcessError, ProcessRunner, ShellPolicy, append_bounded,
        run_bounded_output, run_bounded_output_streaming,
    };
    use crate::project_path::ProjectPathResolver;

    /// T-498: the runner without a terminal names the signal too.
    #[cfg(unix)]
    #[test]
    fn a_process_killed_by_a_signal_has_no_exit_code() {
        use std::os::unix::process::ExitStatusExt;
        use std::process::ExitStatus;

        use super::{CapturedOutput, Killed};

        // As `wait` reports them: the signal alone, or the exit code above it.
        for (status, exit_code, killed) in [(9, -1, Some("Killed")), (3 << 8, 3, None)] {
            let output = CapturedOutput {
                status: ExitStatus::from_raw(status),
                stdout: Vec::new(),
                stderr: Vec::new(),
            }
            .into_output();

            assert_eq!(output.exit_code, exit_code);
            let killed = killed.map(|name| Killed::Signal(name.into()));
            assert_eq!(output.killed, killed);
        }
    }

    #[cfg(windows)]
    fn sleeping_command() -> tokio::process::Command {
        let mut command = tokio::process::Command::new("powershell");
        command.args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "Start-Sleep -Seconds 5",
        ]);
        command
    }

    #[cfg(unix)]
    fn sleeping_command() -> tokio::process::Command {
        let mut command = tokio::process::Command::new("sh");
        command.args(["-c", "sleep 5"]);
        command
    }

    #[cfg(windows)]
    fn sentinel_command(started: &Path, completed: &Path) -> tokio::process::Command {
        let mut command = tokio::process::Command::new("powershell");
        command.args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "[IO.File]::WriteAllText($env:KOTELI_TEST_STARTED_PATH, 'started'); \
             Start-Sleep -Milliseconds 500; \
             [IO.File]::WriteAllText($env:KOTELI_TEST_COMPLETED_PATH, 'completed')",
        ]);
        command
            .env("KOTELI_TEST_STARTED_PATH", started)
            .env("KOTELI_TEST_COMPLETED_PATH", completed);
        command
    }

    #[cfg(unix)]
    fn sentinel_command(started: &Path, completed: &Path) -> tokio::process::Command {
        let mut command = tokio::process::Command::new("sh");
        command
            .args([
                "-c",
                "printf started > \"$1\"; sleep 0.5; printf completed > \"$2\"",
                "sh",
            ])
            .arg(started)
            .arg(completed);
        command
    }

    async fn wait_for_file(path: &Path) {
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if path.is_file() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("child did not create its start sentinel");
    }

    #[tokio::test]
    async fn execution_permission_is_enforced_independently_of_confirmation() {
        let root = tempfile::tempdir().unwrap();
        let runner = ProcessRunner::new(
            ProjectPathResolver::new(root.path()).unwrap(),
            CommandPolicy::denied(),
        );

        let error = runner
            .run("cargo", &[], None, Duration::from_secs(1))
            .await
            .unwrap_err();

        assert!(matches!(error, ProcessError::ExecutionDenied));
    }

    #[tokio::test]
    async fn command_workdir_cannot_escape_project() {
        let root = tempfile::tempdir().unwrap();
        let runner = ProcessRunner::new(
            ProjectPathResolver::new(root.path()).unwrap(),
            CommandPolicy::development_tools(),
        );

        let error = runner
            .run(
                "cargo",
                &["--version".into()],
                Some(Path::new("..")),
                Duration::from_secs(1),
            )
            .await
            .unwrap_err();

        assert!(matches!(error, ProcessError::InvalidWorkdir(_)));
    }

    #[tokio::test]
    async fn arguments_cannot_name_parent_or_absolute_paths() {
        let root = tempfile::tempdir().unwrap();
        let runner = ProcessRunner::new(
            ProjectPathResolver::new(root.path()).unwrap(),
            CommandPolicy::development_tools(),
        );

        for argument in [
            "../outside",
            "--manifest-path=../Cargo.toml",
            "-C../outside",
            "--config=build.target-dir=../outside",
            "@../arguments",
        ] {
            let error = runner
                .run("cargo", &[argument.into()], None, Duration::from_secs(1))
                .await
                .unwrap_err();
            assert!(matches!(error, ProcessError::UnsafeArgument(_)));
        }
    }

    #[test]
    fn output_capture_rejects_bytes_beyond_the_limit() {
        let mut output = Vec::new();
        append_bounded(&mut output, &[b'x'; 32], "stdout", 32).unwrap();
        let error = append_bounded(&mut output, b"x", "stdout", 32).unwrap_err();

        assert_eq!(output.len(), 32);
        assert!(matches!(
            error,
            ProcessError::OutputLimitExceeded {
                stream: "stdout",
                limit: 32
            }
        ));
    }

    #[derive(Default)]
    struct RecordingSink {
        chunks: std::sync::Mutex<Vec<(ToolOutputStream, Vec<u8>)>>,
    }

    impl ToolOutputSink for RecordingSink {
        fn output(&self, stream: ToolOutputStream, bytes: &[u8]) {
            self.chunks
                .lock()
                .expect("recording sink")
                .push((stream, bytes.to_vec()));
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn streaming_output_reaches_the_sink_while_it_is_captured() {
        let mut command = tokio::process::Command::new("sh");
        command.args(["-c", "printf 'one\\n'; printf 'two\\n' >&2"]);
        let sink = RecordingSink::default();

        let output =
            run_bounded_output_streaming(command, Duration::from_secs(3), 1024, Some(&sink))
                .await
                .expect("streaming capture");

        assert!(output.status.success());
        assert_eq!(output.stdout, b"one\n");
        assert_eq!(output.stderr, b"two\n");
        let chunks = sink.chunks.lock().expect("recording sink");
        assert!(
            chunks
                .iter()
                .any(|(stream, bytes)| *stream == ToolOutputStream::Stdout && bytes == b"one\n"),
            "{chunks:?}"
        );
        assert!(
            chunks
                .iter()
                .any(|(stream, bytes)| *stream == ToolOutputStream::Stderr && bytes == b"two\n"),
            "{chunks:?}"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn finished_command_is_not_held_open_by_a_background_grandchild() {
        let mut command = tokio::process::Command::new("sh");
        command.args(["-c", "sleep 5 & echo done; echo warn >&2"]);
        let started = std::time::Instant::now();

        let output = run_bounded_output(command, Duration::from_secs(3), 1024)
            .await
            .expect("a command that exited must not time out");

        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(output.status.success());
        assert_eq!(output.stdout, b"done\n");
        assert_eq!(output.stderr, b"warn\n");
    }

    #[tokio::test]
    async fn bounded_process_returns_typed_timeout() {
        let error = run_bounded_output(sleeping_command(), Duration::from_millis(50), 1024)
            .await
            .unwrap_err();

        assert!(matches!(error, ProcessError::Timeout(_)));
    }

    #[tokio::test]
    async fn cancelling_capture_terminates_owned_child() {
        let root = tempfile::tempdir().unwrap();
        let started = root.path().join("started");
        let completed = root.path().join("completed");
        let capture = tokio::spawn(run_bounded_output(
            sentinel_command(&started, &completed),
            Duration::from_secs(5),
            1024,
        ));

        wait_for_file(&started).await;
        capture.abort();
        assert!(capture.await.unwrap_err().is_cancelled());

        tokio::time::sleep(Duration::from_millis(750)).await;
        assert!(
            !completed.exists(),
            "cancelled child continued running after capture future was dropped"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn command_workdir_rejects_symbolic_link_escape() {
        use std::os::unix::fs::symlink;

        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        symlink(outside.path(), root.path().join("outside-link")).unwrap();
        let runner = ProcessRunner::new(
            ProjectPathResolver::new(root.path()).unwrap(),
            CommandPolicy::development_tools(),
        );

        let error = runner
            .run(
                "cargo",
                &["--version".into()],
                Some(Path::new("outside-link")),
                Duration::from_secs(1),
            )
            .await
            .unwrap_err();

        assert!(matches!(error, ProcessError::InvalidWorkdir(_)));
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn command_workdir_rejects_reparse_escape_when_supported() {
        use std::io::ErrorKind;
        use std::os::windows::fs::symlink_dir;

        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        if let Err(error) = symlink_dir(outside.path(), root.path().join("outside-link")) {
            if matches!(
                error.kind(),
                ErrorKind::PermissionDenied | ErrorKind::Unsupported
            ) {
                return;
            }
            panic!("failed to create test directory link: {error}");
        }
        let runner = ProcessRunner::new(
            ProjectPathResolver::new(root.path()).unwrap(),
            CommandPolicy::development_tools(),
        );

        let error = runner
            .run(
                "cargo",
                &["--version".into()],
                Some(Path::new("outside-link")),
                Duration::from_secs(1),
            )
            .await
            .unwrap_err();

        assert!(matches!(error, ProcessError::InvalidWorkdir(_)));
    }

    #[tokio::test]
    async fn shell_permission_is_enforced() {
        let root = tempfile::tempdir().unwrap();
        let runner = ProcessRunner::new_shell(
            ProjectPathResolver::new(root.path()).unwrap(),
            ShellPolicy::denied(),
        );

        let error = runner
            .run_shell("echo hello", None, Duration::from_secs(1))
            .await
            .unwrap_err();

        assert!(matches!(error, ProcessError::ShellDenied));
    }

    #[tokio::test]
    async fn shell_blocked_command_is_rejected() {
        let root = tempfile::tempdir().unwrap();
        let runner = ProcessRunner::new_shell(
            ProjectPathResolver::new(root.path()).unwrap(),
            ShellPolicy::development_tools(),
        );

        let error = runner
            // WHY not `rm -rf /`: a broken check would run it.
            .run_shell("mkfs /dev/null", None, Duration::from_secs(1))
            .await
            .unwrap_err();

        assert!(matches!(error, ProcessError::BlockedCommand(_)));
    }

    /// Every policy refusal gives an audit reason, every other failure none,
    /// and no reason repeats the refused program, argument, or path.
    #[test]
    fn policy_refusals_name_the_policy_never_the_value() {
        let secret = "sk-not-a-real-key-0000";
        let refusals = [
            ProcessError::ExecutionDenied,
            ProcessError::ShellDenied,
            ProcessError::ProgramDenied(secret.into()),
            ProcessError::BlockedCommand("mkfs".into()),
            ProcessError::UnsafeArgument(format!("../{secret}")),
        ];
        for error in &refusals {
            let reason = error.policy_refusal().expect("a policy refusal");
            assert!(!reason.contains(secret), "{reason}");
        }
        assert_eq!(
            refusals[3].policy_refusal().as_deref(),
            Some("the command contains blocked pattern: mkfs")
        );

        let others = [
            ProcessError::InvalidWorkdir(super::ProjectPathError::EscapesRoot {
                path: secret.into(),
            }),
            ProcessError::Io("spawn failed".into()),
            ProcessError::Timeout(Duration::from_secs(1)),
            ProcessError::SandboxRuntimeUnavailable("podman".into()),
            ProcessError::SandboxImageUnavailable("image".into()),
            ProcessError::OutputLimitExceeded {
                stream: "stdout",
                limit: 1,
            },
        ];
        for error in &others {
            assert_eq!(error.policy_refusal(), None, "{error}");
        }
    }

    #[tokio::test]
    async fn shell_workdir_cannot_escape_project() {
        let root = tempfile::tempdir().unwrap();
        let runner = ProcessRunner::new_shell(
            ProjectPathResolver::new(root.path()).unwrap(),
            ShellPolicy::development_tools(),
        );

        let error = runner
            .run_shell("echo hello", Some(Path::new("..")), Duration::from_secs(1))
            .await
            .unwrap_err();

        assert!(matches!(error, ProcessError::InvalidWorkdir(_)));
    }
}
