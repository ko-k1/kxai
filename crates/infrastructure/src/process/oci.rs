use std::path::{Component, Path};
use std::process::Stdio;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::process::Command;

use super::{MAX_PROCESS_STREAM_BYTES, ProcessError, ProcessOutput, run_bounded_output};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum OciRuntime {
    #[default]
    Auto,
    Docker,
    Podman,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentShellMode {
    Disabled,
    Oci,
    #[default]
    #[serde(alias = "untrusted_host")]
    TransactionalHost,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(deny_unknown_fields)]
pub struct AgentShellConfig {
    #[serde(default)]
    pub mode: AgentShellMode,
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

    pub async fn run(
        &self,
        materialization: &Path,
        command: &str,
        workdir: Option<&Path>,
        timeout: Duration,
    ) -> Result<ProcessOutput, ProcessError> {
        let materialization = materialization
            .canonicalize()
            .map_err(|error| ProcessError::Io(error.to_string()))?;
        let workdir = container_workdir(workdir)?;
        let name = format!("koteli-{}", uuid::Uuid::now_v7());
        let arguments = self.arguments(&name, &materialization, &workdir, command);
        let mut cleanup = ContainerCleanup::new(self.executable.clone(), name);
        let mut process = Command::new(&self.executable);
        process.args(arguments);
        let output = run_bounded_output(process, timeout, MAX_PROCESS_STREAM_BYTES).await;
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
        command: &str,
    ) -> Vec<String> {
        vec![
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
            format!(
                "type=bind,src={},dst=/workspace,rw",
                materialization.display()
            ),
            "--workdir".into(),
            workdir.into(),
            self.image.clone(),
            "/bin/sh".into(),
            "-lc".into(),
            command.into(),
        ]
    }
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
            "pwd",
        );
        let rendered = args.join(" ");

        for required in [
            "--network none",
            "--read-only",
            "--tmpfs /tmp:rw,noexec,nosuid,size=64m",
            "--cap-drop ALL",
            "--security-opt no-new-privileges",
            "--pids-limit 128",
            "dst=/workspace,rw",
            "--workdir /workspace/src",
            "local/image:test /bin/sh -lc pwd",
        ] {
            assert!(
                rendered.contains(required),
                "missing {required}: {rendered}"
            );
        }
        assert!(!rendered.contains("pull"));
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
