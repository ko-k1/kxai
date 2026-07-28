//! Shell command tool adapter.

use std::path::Path;
use std::time::Duration;

use async_trait::async_trait;
use kxai_core::tool::{Tool, ToolDef, ToolResult};
use serde_json::{Value, json};

use crate::process::{ProcessRunner, ShellPolicy};
use crate::project_path::ProjectPathResolver;

pub struct Bash {
    runner: Result<ProcessRunner, String>,
}

impl Bash {
    pub fn new(root_dir: impl AsRef<Path>, policy: ShellPolicy) -> Self {
        let runner = ProjectPathResolver::new(root_dir)
            .map(|paths| ProcessRunner::new_shell(paths, policy))
            .map_err(|error| error.to_string());
        Self { runner }
    }
}

#[async_trait]
impl Tool for Bash {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "bash".into(),
            description: "Execute a shell command. Supports pipelines, redirects, and shell syntax. Unix uses bash/sh, Windows uses pwsh/powershell/cmd. When sandboxed, runs in an isolated copy and only applies changes on success.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "command": {
                        "type": "string",
                        "description": "Shell command to execute (e.g., 'ls -la | grep .rs')"
                    },
                    "timeout_secs": {
                        "type": "integer",
                        "description": "Timeout in seconds, capped by policy",
                        "default": 60
                    },
                    "workdir": {
                        "type": "string",
                        "description": "Project-relative working directory"
                    }
                },
                "required": ["command"]
            }),
            is_destructive: true,
        }
    }

    async fn call(&self, args: Value) -> ToolResult {
        let runner = match &self.runner {
            Ok(runner) => runner,
            Err(error) => return ToolResult::Error(error.clone()),
        };
        let Some(command) = args.get("command").and_then(Value::as_str) else {
            return ToolResult::Error("missing 'command' argument".into());
        };
        let timeout_secs = args
            .get("timeout_secs")
            .and_then(Value::as_u64)
            .unwrap_or(60);
        let workdir = args.get("workdir").and_then(Value::as_str).map(Path::new);

        let use_sandbox = runner
            .shell_policy()
            .map(|p| p.is_sandboxed())
            .unwrap_or(false);

        let output = if use_sandbox {
            Err(crate::process::ProcessError::SandboxRuntimeUnavailable(
                "copy-based host sandbox was removed; use transactional WorkspaceBash with [agent_sandbox]"
                    .into(),
            ))
        } else {
            runner
                .run_shell(command, workdir, Duration::from_secs(timeout_secs))
                .await
        };

        match output {
            Ok(output) => {
                let mut parts = vec![format!("exit code: {}", output.exit_code)];
                if !output.stdout.is_empty() {
                    parts.push(format!(
                        "stdout:\n{}",
                        truncate_output(&String::from_utf8_lossy(&output.stdout), 4000)
                    ));
                }
                if !output.stderr.is_empty() {
                    parts.push(format!(
                        "stderr:\n{}",
                        truncate_output(&String::from_utf8_lossy(&output.stderr), 4000)
                    ));
                }
                ToolResult::Text(parts.join("\n\n"))
            }
            Err(error) => ToolResult::Error(error.to_string()),
        }
    }
}

fn truncate_output(value: &str, max_chars: usize) -> String {
    let mut chars = value.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{prefix}...\n[output truncated at {max_chars} characters]")
    } else {
        prefix
    }
}

#[cfg(test)]
mod tests {
    use kxai_core::tool::{Tool, ToolResult};
    use std::fs;

    use super::Bash;

    #[tokio::test]
    async fn denied_runner_rejects_execution_even_when_tool_is_called() {
        let root = tempfile::tempdir().unwrap();
        let tool = Bash::new(root.path(), crate::process::ShellPolicy::denied());

        let result = tool
            .call(serde_json::json!({
                "command": "echo hello"
            }))
            .await;

        assert!(matches!(result, ToolResult::Error(message) if message.contains("not authorized")));
    }

    #[tokio::test]
    async fn legacy_copy_sandbox_fails_closed() {
        let root = tempfile::tempdir().unwrap();
        let policy = crate::process::ShellPolicy::development_tools().with_sandbox(true);
        let tool = Bash::new(root.path(), policy);

        let result = tool
            .call(serde_json::json!({
                "command": "echo hello"
            }))
            .await;

        assert!(matches!(result, ToolResult::Error(message) if message.contains("WorkspaceBash")));
    }

    #[tokio::test]
    async fn non_sandboxed_runner_applies_directly() {
        let root = tempfile::tempdir().unwrap();

        let policy = crate::process::ShellPolicy::development_tools().with_sandbox(false);
        let tool = Bash::new(root.path(), policy);

        let result = tool
            .call(serde_json::json!({
                "command": "echo 'direct write' > direct.txt",
                "workdir": "."
            }))
            .await;

        assert!(matches!(result, ToolResult::Text(text) if text.contains("exit code: 0")));
        assert!(root.path().join("direct.txt").exists());
        let content = fs::read(root.path().join("direct.txt")).unwrap();
        let content_str = String::from_utf8_lossy(&content);
        assert!(
            content_str.contains("direct write"),
            "file content should contain 'direct write', got: {content_str:?}"
        );
    }
}
