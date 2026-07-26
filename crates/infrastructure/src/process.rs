mod sandbox;

use std::collections::BTreeSet;
use std::path::{Component, Path};
use std::process::ExitStatus;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;

pub use sandbox::{SandboxDiff, ShellSandbox};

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
    blocked_commands: Vec<String>,
    sandboxed: bool,
}

impl ShellPolicy {
    pub fn denied() -> Self {
        Self {
            allow_shell: false,
            max_timeout: Duration::from_secs(60),
            blocked_commands: Vec::new(),
            sandboxed: false,
        }
    }

    pub fn development_tools() -> Self {
        Self {
            allow_shell: true,
            max_timeout: Duration::from_secs(120),
            blocked_commands: vec!["rm -rf /".into(), "mkfs".into(), "dd if=/dev/zero".into()],
            sandboxed: true,
        }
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
        for blocked in &self.blocked_commands {
            if command.contains(blocked.as_str()) {
                return Err(ProcessError::BlockedCommand(blocked.clone()));
            }
        }
        Ok(())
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
    #[error("{stream} exceeded the {limit}-byte capture limit")]
    OutputLimitExceeded { stream: &'static str, limit: usize },
}

#[derive(Debug)]
pub struct ProcessOutput {
    pub exit_code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

#[derive(Debug)]
pub(crate) struct CapturedOutput {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct ProcessRunner {
    paths: ProjectPathResolver,
    policy: CommandPolicy,
    shell_policy: Option<ShellPolicy>,
}

impl ProcessRunner {
    pub fn new(paths: ProjectPathResolver, policy: CommandPolicy) -> Self {
        Self {
            paths,
            policy,
            shell_policy: None,
        }
    }

    pub fn new_shell(paths: ProjectPathResolver, shell_policy: ShellPolicy) -> Self {
        Self {
            paths,
            policy: CommandPolicy::denied(),
            shell_policy: Some(shell_policy),
        }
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
        let workdir = self
            .paths
            .resolve_directory(workdir.unwrap_or_else(|| Path::new(".")))?;
        let timeout = requested_timeout.min(self.policy.max_timeout);

        let mut command = Command::new(program);
        command
            .args(args)
            .current_dir(workdir)
            .kill_on_drop(true)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let output = run_bounded_output(command, timeout, MAX_PROCESS_STREAM_BYTES).await?;

        Ok(ProcessOutput {
            exit_code: output.status.code().unwrap_or(-1),
            stdout: output.stdout,
            stderr: output.stderr,
        })
    }

    pub async fn run_shell(
        &self,
        command: &str,
        workdir: Option<&Path>,
        requested_timeout: Duration,
    ) -> Result<ProcessOutput, ProcessError> {
        let shell_policy = self
            .shell_policy
            .as_ref()
            .ok_or(ProcessError::ShellDenied)?;
        shell_policy.validate(command)?;

        let workdir = self
            .paths
            .resolve_directory(workdir.unwrap_or_else(|| Path::new(".")))?;
        let timeout = requested_timeout.min(shell_policy.max_timeout);

        #[cfg(unix)]
        let mut cmd = {
            let mut cmd = Command::new("bash");
            cmd.arg("-c").arg(command);
            cmd
        };

        #[cfg(windows)]
        let mut cmd = {
            if which::which("pwsh").is_ok() {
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
            }
        };

        cmd.current_dir(workdir)
            .kill_on_drop(true)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let output = run_bounded_output(cmd, timeout, MAX_PROCESS_STREAM_BYTES).await?;

        Ok(ProcessOutput {
            exit_code: output.status.code().unwrap_or(-1),
            stdout: output.stdout,
            stderr: output.stderr,
        })
    }

    /// Run a shell command in a sandboxed environment.
    ///
    /// Creates a temporary copy of the project, executes the command there,
    /// and only applies filesystem changes back if the command succeeds (exit 0).
    /// On failure or timeout, the sandbox is discarded (rollback).
    pub async fn run_shell_sandboxed(
        &self,
        command: &str,
        workdir: Option<&Path>,
        requested_timeout: Duration,
    ) -> Result<ProcessOutput, ProcessError> {
        let shell_policy = self
            .shell_policy
            .as_ref()
            .ok_or(ProcessError::ShellDenied)?;
        shell_policy.validate(command)?;

        let real_root = self.paths.root().to_path_buf();
        let sandbox = ShellSandbox::new(&real_root).await?;

        let sandbox_workdir = if let Some(wd) = workdir {
            Some(sandbox.resolve_workdir(wd)?)
        } else {
            None
        };

        let timeout = requested_timeout.min(shell_policy.max_timeout);

        #[cfg(unix)]
        let mut cmd = {
            let mut cmd = Command::new("bash");
            cmd.arg("-c").arg(command);
            cmd
        };

        #[cfg(windows)]
        let mut cmd = {
            if which::which("pwsh").is_ok() {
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
            }
        };

        cmd.current_dir(sandbox_workdir.as_deref().unwrap_or(sandbox.sandbox_root()))
            .kill_on_drop(true)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let output = run_bounded_output(cmd, timeout, MAX_PROCESS_STREAM_BYTES).await?;

        let exit_code = output.status.code().unwrap_or(-1);
        let mut result = ProcessOutput {
            exit_code,
            stdout: output.stdout,
            stderr: output.stderr,
        };

        if exit_code == 0 {
            let diff = sandbox.commit().await?;
            if !diff.is_empty() {
                let summary = diff.summary();
                let note = format!("\n\n[sandbox: {summary}]");
                result.stdout.extend_from_slice(note.as_bytes());
            }
        } else {
            sandbox.rollback();
        }

        Ok(result)
    }
}

pub(crate) async fn run_bounded_output(
    mut command: Command,
    timeout: Duration,
    max_stream_bytes: usize,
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
        let wait = async {
            child
                .wait()
                .await
                .map_err(|error| ProcessError::Io(error.to_string()))
        };
        let capture = async {
            tokio::try_join!(
                read_bounded_stream(stdout, "stdout", max_stream_bytes),
                read_bounded_stream(stderr, "stderr", max_stream_bytes)
            )
        };
        let (status, (stdout, stderr)) = tokio::try_join!(wait, capture)?;
        Ok::<CapturedOutput, ProcessError>(CapturedOutput {
            status,
            stdout,
            stderr,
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

async fn read_bounded_stream(
    mut stream: impl AsyncRead + Unpin,
    stream_name: &'static str,
    limit: usize,
) -> Result<Vec<u8>, ProcessError> {
    let mut output = Vec::new();
    let mut chunk = [0_u8; 8192];
    loop {
        let read = stream
            .read(&mut chunk)
            .await
            .map_err(|error| ProcessError::Io(error.to_string()))?;
        if read == 0 {
            return Ok(output);
        }
        if output.len().saturating_add(read) > limit {
            return Err(ProcessError::OutputLimitExceeded {
                stream: stream_name,
                limit,
            });
        }
        output.extend_from_slice(&chunk[..read]);
    }
}

async fn terminate_child(child: &mut tokio::process::Child) {
    if child.try_wait().ok().flatten().is_none() {
        let _ = child.kill().await;
    }
    let _ = child.wait().await;
}

fn argument_escapes_root(argument: &str) -> bool {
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

    use tokio::io::AsyncWriteExt;

    use super::{
        CommandPolicy, ProcessError, ProcessRunner, ShellPolicy, read_bounded_stream,
        run_bounded_output,
    };
    use crate::project_path::ProjectPathResolver;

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
            "[IO.File]::WriteAllText($env:KXAI_TEST_STARTED_PATH, 'started'); \
             Start-Sleep -Milliseconds 500; \
             [IO.File]::WriteAllText($env:KXAI_TEST_COMPLETED_PATH, 'completed')",
        ]);
        command
            .env("KXAI_TEST_STARTED_PATH", started)
            .env("KXAI_TEST_COMPLETED_PATH", completed);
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

    #[tokio::test]
    async fn output_capture_rejects_bytes_beyond_the_limit() {
        let (mut writer, reader) = tokio::io::duplex(64);
        let write = tokio::spawn(async move {
            writer.write_all(&[b'x'; 33]).await.unwrap();
        });

        let error = read_bounded_stream(reader, "stdout", 32).await.unwrap_err();
        write.await.unwrap();

        assert!(matches!(
            error,
            ProcessError::OutputLimitExceeded {
                stream: "stdout",
                limit: 32
            }
        ));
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
            .run_shell("rm -rf /", None, Duration::from_secs(1))
            .await
            .unwrap_err();

        assert!(matches!(error, ProcessError::BlockedCommand(_)));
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
