use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use koteli_core::repository::{Repository, WorkspaceRepository};
use koteli_core::tool::{Tool, ToolDef, ToolResult};
use serde_json::{Value, json};

use crate::process::{OciSandboxRunner, ProcessRunner, ShellPolicy};
use crate::project_path::ProjectPathResolver;

use super::AgentIgnorePolicy;

/// OCI-backed shell tool whose filesystem changes are reconciled into the
/// same per-turn overlay used by repository file tools.
pub struct WorkspaceBash {
    workspace: Arc<WorkspaceRepository>,
    policy: Arc<AgentIgnorePolicy>,
    runner: WorkspaceShellRunner,
}

enum WorkspaceShellRunner {
    Oci(OciSandboxRunner),
    UntrustedHost,
}

impl WorkspaceBash {
    pub fn new(
        workspace: Arc<WorkspaceRepository>,
        policy: Arc<AgentIgnorePolicy>,
        runner: OciSandboxRunner,
    ) -> Self {
        Self {
            workspace,
            policy,
            runner: WorkspaceShellRunner::Oci(runner),
        }
    }

    pub fn untrusted_host(
        workspace: Arc<WorkspaceRepository>,
        policy: Arc<AgentIgnorePolicy>,
    ) -> Self {
        Self {
            workspace,
            policy,
            runner: WorkspaceShellRunner::UntrustedHost,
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
                .read_file(&path)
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
    ) -> Result<(), String> {
        let current_paths = walk_files(root)?;
        let mut current = BTreeMap::new();
        for path in current_paths {
            if !self.policy.allows(&path, false) {
                continue;
            }
            let content = tokio::fs::read(root.join(&path))
                .await
                .map_err(|error| error.to_string())?;
            current.insert(path, content);
        }

        let paths: BTreeSet<_> = baseline.keys().chain(current.keys()).cloned().collect();
        for path in paths {
            match (baseline.get(&path), current.get(&path)) {
                (Some(before), Some(after)) if before == after => {}
                (_, Some(after)) => self
                    .workspace
                    .write_file(&path, after)
                    .await
                    .map_err(|error| error.to_string())?,
                (Some(_), None) => self
                    .workspace
                    .delete_file(&path)
                    .await
                    .map_err(|error| error.to_string())?,
                (None, None) => {}
            }
        }
        Ok(())
    }
}

#[async_trait]
impl Tool for WorkspaceBash {
    fn def(&self) -> ToolDef {
        let description = match &self.runner {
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
                    "workdir": { "type": "string", "description": "Project-relative working directory" }
                },
                "required": ["command"]
            }),
            is_destructive: true,
        }
    }

    fn requires_confirmation(&self, args: &Value) -> bool {
        match &self.runner {
            WorkspaceShellRunner::Oci(_) => false,
            WorkspaceShellRunner::UntrustedHost => args
                .get("command")
                .and_then(Value::as_str)
                .is_none_or(command_requires_confirmation),
        }
    }

    async fn call(&self, args: Value) -> ToolResult {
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
        let materialization = match tempfile::tempdir() {
            Ok(directory) => directory,
            Err(error) => return ToolResult::Error(error.to_string()),
        };
        let baseline = match self.materialize(materialization.path()).await {
            Ok(baseline) => baseline,
            Err(error) => return ToolResult::Error(error),
        };
        let output = match &self.runner {
            WorkspaceShellRunner::Oci(runner) => {
                runner
                    .run(materialization.path(), command, workdir, timeout)
                    .await
            }
            WorkspaceShellRunner::UntrustedHost => {
                let paths = match ProjectPathResolver::new(materialization.path()) {
                    Ok(paths) => paths,
                    Err(error) => return ToolResult::Error(error.to_string()),
                };
                ProcessRunner::new_shell(
                    paths,
                    ShellPolicy::development_tools().with_sandbox(false),
                )
                .run_shell(command, workdir, timeout)
                .await
            }
        };
        let output = match output {
            Ok(output) => output,
            Err(error) => return ToolResult::Error(error.to_string()),
        };
        if let Err(error) = self.reconcile(materialization.path(), baseline).await {
            return ToolResult::Error(format!("failed to stage sandbox changes: {error}"));
        }

        let mut parts = vec![format!("exit code: {}", output.exit_code)];
        if !output.stdout.is_empty() {
            parts.push(format!(
                "stdout:\n{}",
                truncate(&String::from_utf8_lossy(&output.stdout), 4000)
            ));
        }
        if !output.stderr.is_empty() {
            parts.push(format!(
                "stderr:\n{}",
                truncate(&String::from_utf8_lossy(&output.stderr), 4000)
            ));
        }
        ToolResult::Text(parts.join("\n\n"))
    }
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

fn walk_files(root: &Path) -> Result<Vec<PathBuf>, String> {
    fn visit(root: &Path, directory: &Path, paths: &mut Vec<PathBuf>) -> Result<(), String> {
        let entries = std::fs::read_dir(directory)
            .map_err(|error| format!("read_dir {}: {error}", directory.display()))?;
        for entry in entries {
            let entry = entry.map_err(|error| error.to_string())?;
            let metadata = entry
                .metadata()
                .map_err(|error| format!("metadata {}: {error}", entry.path().display()))?;
            if metadata.is_dir() {
                visit(root, &entry.path(), paths)?;
            } else if metadata.is_file() {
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

fn truncate(value: &str, maximum: usize) -> String {
    let mut characters = value.chars();
    let prefix: String = characters.by_ref().take(maximum).collect();
    if characters.next().is_some() {
        format!("{prefix}...\n[output truncated at {maximum} characters]")
    } else {
        prefix
    }
}

#[cfg(test)]
mod tests {
    use super::command_requires_confirmation;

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
