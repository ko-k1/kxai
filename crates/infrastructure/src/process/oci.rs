use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use koteli_core::tool::ToolOutputSink;
use serde::{Deserialize, Serialize};
use tokio::process::Command;

use super::{MAX_PROCESS_STREAM_BYTES, ProcessError, ProcessOutput, run_bounded_output_streaming};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum OciRuntime {
    #[default]
    Auto,
    Docker,
    Podman,
}

/// Where a chat turn's commands run (`[agent_shell] mode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentShellMode {
    /// No commands.
    Disabled,
    /// In a container, on a filtered copy of the project whose changes are
    /// written back when the command ends.
    Oci,
    /// On the host, in the project (ADR-0025 Decision 1).
    #[default]
    #[serde(alias = "transactional_host", alias = "untrusted_host")]
    Host,
}

/// `[agent_shell]`.
#[derive(Debug, Clone, Serialize, Default)]
pub struct AgentShellConfig {
    pub mode: AgentShellMode,
    /// The old name `mode` was written with, read as `host`.
    #[serde(skip)]
    pub old_mode_name: Option<&'static str>,
}

impl AgentShellConfig {
    /// What to tell the user of the old name `mode` was written with.
    pub fn warning(&self) -> Option<String> {
        self.old_mode_name.map(|name| {
            format!(
                "koteli.toml's [agent_shell] mode = \"{name}\" is now \"host\": commands run in \
                 the project; the old name is read until the next release \
                 (docs/migrations/2026-12-commands-and-writes-in-the-project.md)"
            )
        })
    }
}

/// `mode` as written, its old names kept apart so a warning can name them.
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum AgentShellModeName {
    Disabled,
    Oci,
    Host,
    TransactionalHost,
    UntrustedHost,
}

impl<'de> Deserialize<'de> for AgentShellConfig {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct File {
            #[serde(default)]
            mode: Option<AgentShellModeName>,
        }
        let file = File::deserialize(deserializer)?;
        let (mode, old_mode_name) = match file.mode {
            None => (AgentShellMode::default(), None),
            Some(AgentShellModeName::Disabled) => (AgentShellMode::Disabled, None),
            Some(AgentShellModeName::Oci) => (AgentShellMode::Oci, None),
            Some(AgentShellModeName::Host) => (AgentShellMode::Host, None),
            // WHY read, not refused (ADR-0025 Decision 1): a configuration
            // written for the old name must not stop the daemon.
            Some(AgentShellModeName::TransactionalHost) => {
                (AgentShellMode::Host, Some("transactional_host"))
            }
            Some(AgentShellModeName::UntrustedHost) => {
                (AgentShellMode::Host, Some("untrusted_host"))
            }
        };
        Ok(Self {
            mode,
            old_mode_name,
        })
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AgentSandboxConfig {
    #[serde(default)]
    pub runtime: OciRuntime,
    pub image: String,
    #[serde(default = "default_pid_limit")]
    pub pid_limit: u32,
}

fn default_pid_limit() -> u32 {
    256
}

#[derive(Debug, Clone)]
pub struct OciSandboxRunner {
    executable: String,
    image: String,
    pid_limit: u32,
}

/// One more host directory a build container sees.
#[derive(Debug, Clone)]
pub struct ContainerMount {
    pub source: PathBuf,
    /// Absolute path inside the container.
    pub target: String,
    pub read_only: bool,
}

/// What a build container gets beyond the sandbox every container gets: the
/// directories and variables cargo needs, and the host user to run as.
#[derive(Debug, Clone, Default)]
pub struct BuildContainer {
    pub mounts: Vec<ContainerMount>,
    /// The container's only variables besides the image's own; nothing of
    /// the host environment is passed.
    pub env: Vec<(String, String)>,
    /// `uid:gid` to run as, so files written into host directories stay the
    /// host user's.
    pub user: Option<String>,
}

impl OciSandboxRunner {
    /// Resolve a configured runtime and verify that the selected image is
    /// already present locally. No pull is attempted.
    pub fn detect(config: &AgentSandboxConfig) -> Result<Self, ProcessError> {
        if config.image.trim().is_empty() {
            return Err(ProcessError::SandboxImageUnavailable(
                "image must be configured".into(),
            ));
        }
        let candidates: &[&str] = match config.runtime {
            OciRuntime::Auto => &["docker", "podman"],
            OciRuntime::Docker => &["docker"],
            OciRuntime::Podman => &["podman"],
        };
        let executable = candidates
            .iter()
            .find(|candidate| which::which(candidate).is_ok())
            .ok_or_else(|| {
                ProcessError::SandboxRuntimeUnavailable(format!(
                    "expected {}",
                    candidates.join(" or ")
                ))
            })?
            .to_string();
        let inspected = std::process::Command::new(&executable)
            .args(["image", "inspect", config.image.trim()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|error| ProcessError::SandboxRuntimeUnavailable(error.to_string()))?;
        if !inspected.success() {
            return Err(ProcessError::SandboxImageUnavailable(
                config.image.trim().into(),
            ));
        }
        Ok(Self {
            executable,
            image: config.image.trim().into(),
            pid_limit: config.pid_limit.max(1),
        })
    }

    /// A runner that starts `executable` as its runtime, for tests that
    /// stand in a fake runtime recording what it is asked to run.
    #[cfg(test)]
    pub(crate) fn with_executable(executable: impl Into<String>, image: impl Into<String>) -> Self {
        Self {
            executable: executable.into(),
            image: image.into(),
            pid_limit: default_pid_limit(),
        }
    }

    pub async fn run(
        &self,
        materialization: &Path,
        command: &str,
        workdir: Option<&Path>,
        timeout: Duration,
    ) -> Result<ProcessOutput, ProcessError> {
        self.run_in_container(
            materialization,
            &shell_command(command),
            workdir,
            timeout,
            None,
            None,
        )
        .await
    }

    /// [`Self::run`], reporting container output to `sink` while it runs.
    pub async fn run_streaming(
        &self,
        materialization: &Path,
        command: &str,
        workdir: Option<&Path>,
        timeout: Duration,
        sink: &dyn ToolOutputSink,
    ) -> Result<ProcessOutput, ProcessError> {
        self.run_in_container(
            materialization,
            &shell_command(command),
            workdir,
            timeout,
            Some(sink),
            None,
        )
        .await
    }

    /// Run `program` with `args` as argv in the container, with no shell.
    pub async fn run_program(
        &self,
        materialization: &Path,
        program: &str,
        args: &[String],
        workdir: Option<&Path>,
        timeout: Duration,
    ) -> Result<ProcessOutput, ProcessError> {
        let command: Vec<String> = std::iter::once(program.to_owned())
            .chain(args.iter().cloned())
            .collect();
        self.run_in_container(materialization, &command, workdir, timeout, None, None)
            .await
    }

    /// Run `command` as argv in a build container: the sandbox's
    /// restrictions, `workspace` at `/workspace`, and `build`'s mounts,
    /// variables, and user. The image is never pulled.
    pub async fn run_build(
        &self,
        workspace: &Path,
        command: &[String],
        build: &BuildContainer,
        timeout: Duration,
    ) -> Result<ProcessOutput, ProcessError> {
        self.run_in_container(workspace, command, None, timeout, None, Some(build))
            .await
    }

    async fn run_in_container(
        &self,
        materialization: &Path,
        command: &[String],
        workdir: Option<&Path>,
        timeout: Duration,
        sink: Option<&dyn ToolOutputSink>,
        build: Option<&BuildContainer>,
    ) -> Result<ProcessOutput, ProcessError> {
        let materialization = materialization
            .canonicalize()
            .map_err(|error| ProcessError::Io(error.to_string()))?;
        let workdir = container_workdir(workdir)?;
        let name = format!("koteli-{}", uuid::Uuid::now_v7());
        let build = match build {
            Some(build) => Some(canonical_build(build)?),
            None => None,
        };
        // WHY a user for every container: under rootful Docker the
        // container's root has no capabilities left, so it cannot write into
        // a workspace the daemon's user owns. A build names its user; any
        // other container runs as the workspace's owner.
        let user = build
            .as_ref()
            .and_then(|build| build.user.clone())
            .or_else(|| path_owner(&materialization));
        let arguments = self.arguments(
            &name,
            &materialization,
            &workdir,
            command,
            build.as_ref(),
            user.as_deref(),
        );
        let mut cleanup = ContainerCleanup::new(self.executable.clone(), name);
        let mut process = Command::new(&self.executable);
        process.args(arguments);
        let output =
            run_bounded_output_streaming(process, timeout, MAX_PROCESS_STREAM_BYTES, sink).await;
        if output.is_err() {
            cleanup.force_remove().await;
        }
        let output = output?;
        if output.status.code() == Some(125) {
            cleanup.force_remove().await;
            return Err(ProcessError::Io(format!(
                "OCI runtime failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        cleanup.disarm();
        Ok(ProcessOutput {
            exit_code: output.status.code().unwrap_or(-1),
            stdout: output.stdout,
            stderr: output.stderr,
        })
    }

    fn arguments(
        &self,
        name: &str,
        materialization: &Path,
        workdir: &str,
        command: &[String],
        build: Option<&BuildContainer>,
        user: Option<&str>,
    ) -> Vec<String> {
        let mut arguments: Vec<String> = vec![
            "run".into(),
            "--name".into(),
            name.into(),
            "--rm".into(),
            "--network".into(),
            "none".into(),
            "--read-only".into(),
            "--tmpfs".into(),
            "/tmp:rw,noexec,nosuid,size=64m".into(),
            "--cap-drop".into(),
            "ALL".into(),
            "--security-opt".into(),
            "no-new-privileges".into(),
            "--pids-limit".into(),
            self.pid_limit.to_string(),
            "--mount".into(),
            // WHY no `rw` field: a bind mount is writable by default, and
            // Docker refuses a bare `rw` (Podman takes it) before the
            // container starts.
            format!("type=bind,src={},dst=/workspace", materialization.display()),
            "--workdir".into(),
            workdir.into(),
        ];
        if let Some(user) = user {
            arguments.extend(["--user".to_owned(), user.to_owned()]);
            // WHY: rootless Podman maps the container's users onto
            // subordinate ids; `keep-id` makes the given uid the host user's.
            if is_podman(&self.executable) {
                arguments.push("--userns=keep-id".to_owned());
            }
        }
        if let Some(build) = build {
            arguments.extend(self.build_arguments(build));
        }
        arguments.push(self.image.clone());
        // WHY after the image: everything after it is the container's
        // command, which no runtime option can reinterpret.
        arguments.extend(command.iter().cloned());
        arguments
    }

    fn build_arguments(&self, build: &BuildContainer) -> Vec<String> {
        // WHY never pull: `run` pulls a missing image by default, and
        // koteli only runs images the user already has.
        let mut arguments = vec!["--pull".to_owned(), "never".to_owned()];
        for mount in &build.mounts {
            let mut spec = format!(
                "type=bind,src={},dst={}",
                mount.source.display(),
                mount.target
            );
            // WHY only `ro`: writable is the default, and Docker refuses
            // a bare `rw` field.
            if mount.read_only {
                spec.push_str(",ro");
            }
            arguments.extend(["--mount".to_owned(), spec]);
        }
        for (name, value) in &build.env {
            arguments.extend(["--env".to_owned(), format!("{name}={value}")]);
        }
        arguments
    }
}

/// `uid:gid` of the user owning `path`; `None` where ids do not apply.
fn path_owner(path: &Path) -> Option<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(path)
            .ok()
            .map(|metadata| format!("{}:{}", metadata.uid(), metadata.gid()))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

fn is_podman(executable: &str) -> bool {
    Path::new(executable)
        .file_stem()
        .is_some_and(|stem| stem == "podman")
}

/// `build` with every mount source canonical, refusing one the runtime's
/// `--mount` syntax would misread or that is not an absolute target.
fn canonical_build(build: &BuildContainer) -> Result<BuildContainer, ProcessError> {
    let mut mounts = Vec::with_capacity(build.mounts.len());
    for mount in &build.mounts {
        let source = mount
            .source
            .canonicalize()
            .map_err(|error| ProcessError::Io(format!("{}: {error}", mount.source.display())))?;
        // INVARIANT: a comma would end the `src=` field and start a mount
        // option of the path's choosing.
        let rendered = source.to_string_lossy();
        if rendered.contains(',') || mount.target.contains(',') || !mount.target.starts_with('/') {
            return Err(ProcessError::UnsafeArgument(format!(
                "{} -> {}",
                rendered, mount.target
            )));
        }
        mounts.push(ContainerMount {
            source,
            target: mount.target.clone(),
            read_only: mount.read_only,
        });
    }
    Ok(BuildContainer {
        mounts,
        env: build.env.clone(),
        user: build.user.clone(),
    })
}

/// The container command that runs `command` in the image's shell.
fn shell_command(command: &str) -> Vec<String> {
    vec!["/bin/sh".into(), "-lc".into(), command.into()]
}

fn container_workdir(workdir: Option<&Path>) -> Result<String, ProcessError> {
    let Some(path) = workdir else {
        return Ok("/workspace".into());
    };
    let mut relative = Vec::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::Normal(part) => relative.push(part.to_string_lossy().to_string()),
            _ => {
                return Err(ProcessError::UnsafeArgument(
                    path.to_string_lossy().into_owned(),
                ));
            }
        }
    }
    if relative.is_empty() {
        Ok("/workspace".into())
    } else {
        Ok(format!("/workspace/{}", relative.join("/")))
    }
}

struct ContainerCleanup {
    runtime: String,
    name: String,
    active: bool,
}

impl ContainerCleanup {
    fn new(runtime: String, name: String) -> Self {
        Self {
            runtime,
            name,
            active: true,
        }
    }

    async fn force_remove(&mut self) {
        if !self.active {
            return;
        }
        let _ = Command::new(&self.runtime)
            .args(["rm", "-f", &self.name])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await;
        self.active = false;
    }

    fn disarm(&mut self) {
        self.active = false;
    }
}

impl Drop for ContainerCleanup {
    fn drop(&mut self) {
        if self.active {
            let _ = std::process::Command::new(&self.runtime)
                .args(["rm", "-f", &self.name])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shell(text: &str) -> Result<AgentShellConfig, toml::de::Error> {
        toml::from_str(text)
    }

    #[test]
    fn the_shell_mode_is_host_by_default_and_its_old_names_are_read_as_it_with_a_warning() {
        for (text, mode) in [
            ("", AgentShellMode::Host),
            ("mode = \"host\"", AgentShellMode::Host),
            ("mode = \"oci\"", AgentShellMode::Oci),
            ("mode = \"disabled\"", AgentShellMode::Disabled),
        ] {
            let config = shell(text).unwrap();
            assert_eq!((config.mode, config.warning()), (mode, None), "{text}");
        }
        for old in ["transactional_host", "untrusted_host"] {
            let config = shell(&format!("mode = \"{old}\"")).unwrap();
            assert_eq!(config.mode, AgentShellMode::Host);
            let warning = config.warning().unwrap();
            assert!(
                warning.contains(&format!("mode = \"{old}\" is now \"host\"")),
                "{warning}"
            );
        }
        assert!(shell("mode = \"hostt\"").is_err());
        assert!(shell("mode = \"host\"\nextra = 1").is_err());
    }

    #[test]
    fn arguments_apply_the_hard_isolation_contract() {
        let runner = OciSandboxRunner {
            executable: "docker".into(),
            image: "local/image:test".into(),
            pid_limit: 128,
        };
        let args = runner.arguments(
            "koteli-test",
            Path::new("/materialized"),
            "/workspace/src",
            &shell_command("pwd"),
            None,
            None,
        );
        let rendered = args.join(" ");

        for required in [
            "--network none",
            "--read-only",
            "--tmpfs /tmp:rw,noexec,nosuid,size=64m",
            "--cap-drop ALL",
            "--security-opt no-new-privileges",
            "--pids-limit 128",
            "type=bind,src=/materialized,dst=/workspace --workdir",
            "--workdir /workspace/src",
            "local/image:test /bin/sh -lc pwd",
        ] {
            assert!(
                rendered.contains(required),
                "missing {required}: {rendered}"
            );
        }
        assert!(!rendered.contains("pull"));
        assert_mounts_parse_in_docker_and_podman(&args);
    }

    /// Docker's `--mount` takes only `key=value` fields and the bare `ro` or
    /// `readonly`; a bare `rw`, which Podman accepts, makes Docker refuse
    /// the whole `run` (exit 125) before the container starts.
    fn assert_mounts_parse_in_docker_and_podman(args: &[String]) {
        let mounts: Vec<&String> = args
            .windows(2)
            .filter(|pair| pair[0] == "--mount")
            .map(|pair| &pair[1])
            .collect();
        assert!(!mounts.is_empty(), "{args:?}");
        for mount in mounts {
            for field in mount.split(',') {
                assert!(
                    field.contains('=') || field == "ro" || field == "readonly",
                    "field {field:?} of --mount {mount}"
                );
            }
        }
    }

    #[test]
    fn a_program_runs_as_argv_after_the_image_with_no_shell() {
        let runner = OciSandboxRunner {
            executable: "docker".into(),
            image: "local/image:test".into(),
            pid_limit: 128,
        };
        let command = [
            "python3".to_owned(),
            "convert.py".into(),
            "$(touch pwned) 12kg".into(),
        ];
        let args = runner.arguments(
            "koteli-test",
            Path::new("/m"),
            "/workspace",
            &command,
            None,
            None,
        );

        let image = args
            .iter()
            .position(|arg| arg == "local/image:test")
            .unwrap();
        assert_eq!(&args[image + 1..], &command);
        assert!(!args.iter().any(|arg| arg == "/bin/sh"), "{args:?}");
        assert!(args[..image].iter().any(|arg| arg == "--network"));
    }

    fn build() -> BuildContainer {
        BuildContainer {
            mounts: vec![
                ContainerMount {
                    source: "/slot/target".into(),
                    target: "/target".into(),
                    read_only: false,
                },
                ContainerMount {
                    source: "/slot/cargo-home".into(),
                    target: "/cargo-home".into(),
                    read_only: true,
                },
            ],
            env: vec![("CARGO_NET_OFFLINE".into(), "true".into())],
            user: Some("1000:1000".into()),
        }
    }

    #[test]
    fn a_build_container_keeps_the_sandbox_and_adds_its_mounts_before_the_image() {
        let runner = OciSandboxRunner::with_executable("docker", "local/rust:test");
        let command = ["cargo".to_owned(), "check".into()];
        let args = runner.arguments(
            "koteli-test",
            Path::new("/slot/checkout"),
            "/workspace",
            &command,
            Some(&build()),
            Some("1000:1000"),
        );
        let image = args
            .iter()
            .position(|arg| arg == "local/rust:test")
            .unwrap();
        let before = args[..image].join(" ");

        for required in [
            "--network none",
            "--read-only",
            "--cap-drop ALL",
            "--pull never",
            "--user 1000:1000",
            "type=bind,src=/slot/checkout,dst=/workspace ",
            "type=bind,src=/slot/target,dst=/target ",
            "type=bind,src=/slot/cargo-home,dst=/cargo-home,ro",
            "--env CARGO_NET_OFFLINE=true",
        ] {
            assert!(before.contains(required), "missing {required}: {before}");
        }
        assert_eq!(&args[image + 1..], &command);
        assert!(!before.contains("keep-id"), "{before}");
        assert_mounts_parse_in_docker_and_podman(&args);
    }

    #[test]
    fn podman_keeps_the_host_user_for_a_build_container() {
        let runner = OciSandboxRunner::with_executable("/usr/bin/podman", "local/rust:test");
        let args = runner.arguments(
            "koteli-test",
            Path::new("/m"),
            "/workspace",
            &["cargo".to_owned()],
            Some(&build()),
            Some("1000:1000"),
        );
        assert!(args.iter().any(|arg| arg == "--userns=keep-id"), "{args:?}");
    }

    #[test]
    fn a_mount_the_mount_syntax_would_misread_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let comma = dir.path().join("a,ro=false");
        std::fs::create_dir(&comma).unwrap();
        let mut unsafe_build = build();
        unsafe_build.mounts = vec![ContainerMount {
            source: comma,
            target: "/target".into(),
            read_only: true,
        }];
        assert!(matches!(
            canonical_build(&unsafe_build),
            Err(ProcessError::UnsafeArgument(_))
        ));
        unsafe_build.mounts = vec![ContainerMount {
            source: dir.path().into(),
            target: "relative".into(),
            read_only: true,
        }];
        assert!(matches!(
            canonical_build(&unsafe_build),
            Err(ProcessError::UnsafeArgument(_))
        ));
    }

    /// A runtime executable that records its arguments and succeeds.
    #[cfg(unix)]
    fn recording_runtime(dir: &Path, name: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let script = dir.join(name);
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\n",
                dir.join("calls.log").display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        script
    }

    // WHY: under rootful Docker the container's root has no capabilities,
    // so it cannot write into a workspace the daemon's user owns; `mkdir`
    // in the shell failed with "Permission denied" until the shell ran as
    // that owner.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_shell_container_runs_as_the_owner_of_its_workspace() {
        use std::os::unix::fs::MetadataExt;
        let runtime = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let metadata = std::fs::metadata(workspace.path()).unwrap();
        let owner = format!("{}:{}", metadata.uid(), metadata.gid());

        for name in ["docker", "podman"] {
            let executable = recording_runtime(runtime.path(), name);
            let runner =
                OciSandboxRunner::with_executable(executable.to_string_lossy(), "local/image:test");
            runner
                .run(
                    workspace.path(),
                    "mkdir made",
                    None,
                    Duration::from_secs(10),
                )
                .await
                .unwrap();
        }
        let calls = std::fs::read_to_string(runtime.path().join("calls.log")).unwrap();
        let calls: Vec<&str> = calls.lines().collect();
        assert_eq!(calls.len(), 2, "{calls:?}");
        for call in &calls {
            let (before, _) = call.split_once("local/image:test").unwrap();
            assert!(before.contains(&format!("--user {owner} ")), "{call}");
        }
        assert!(!calls[0].contains("keep-id"), "docker: {}", calls[0]);
        assert!(
            calls[1].contains("--userns=keep-id"),
            "podman: {}",
            calls[1]
        );
    }

    #[test]
    fn workdir_is_stable_and_cannot_escape() {
        assert_eq!(container_workdir(None).unwrap(), "/workspace");
        assert_eq!(
            container_workdir(Some(Path::new("src/bin"))).unwrap(),
            "/workspace/src/bin"
        );
        assert!(container_workdir(Some(Path::new("../outside"))).is_err());
    }
}
