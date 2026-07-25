//! Policy-constrained process tool adapter.

use std::path::Path;
use std::time::Duration;

use async_trait::async_trait;
use kxai_core::tool::{Tool, ToolDef, ToolResult};
use serde_json::{Value, json};

use crate::process::{CommandPolicy, ProcessRunner};
use crate::project_path::ProjectPathResolver;

pub struct RunCommand {
    runner: Result<ProcessRunner, String>,
}

impl RunCommand {
    pub fn new(root_dir: impl AsRef<Path>, policy: CommandPolicy) -> Self {
        let runner = ProjectPathResolver::new(root_dir)
            .map(|paths| ProcessRunner::new(paths, policy))
            .map_err(|error| error.to_string());
        Self { runner }
    }
}

#[async_trait]
impl Tool for RunCommand {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "run_command".into(),
            description: "Run an authorized development program directly, without a shell. The program, arguments, and workdir are checked against project policy.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "program": {
                        "type": "string",
                        "enum": ["cargo", "git", "rustc"],
                        "description": "Authorized program to execute"
                    },
                    "args": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Program arguments; absolute and parent-relative paths are forbidden"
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
                "required": ["program"]
            }),
            is_destructive: true,
        }
    }

    async fn call(&self, args: Value) -> ToolResult {
        let runner = match &self.runner {
            Ok(runner) => runner,
            Err(error) => return ToolResult::Error(error.clone()),
        };
        let Some(program) = args.get("program").and_then(Value::as_str) else {
            return ToolResult::Error("missing 'program' argument".into());
        };
        let command_args = match args.get("args") {
            None => Vec::new(),
            Some(Value::Array(values)) => {
                let mut arguments = Vec::with_capacity(values.len());
                for value in values {
                    let Some(argument) = value.as_str() else {
                        return ToolResult::Error("'args' must contain only string values".into());
                    };
                    arguments.push(argument.to_owned());
                }
                arguments
            }
            Some(_) => return ToolResult::Error("'args' must be an array".into()),
        };
        let timeout_secs = args
            .get("timeout_secs")
            .and_then(Value::as_u64)
            .unwrap_or(60);
        let workdir = args.get("workdir").and_then(Value::as_str).map(Path::new);

        match runner
            .run(
                program,
                &command_args,
                workdir,
                Duration::from_secs(timeout_secs),
            )
            .await
        {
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

    use super::RunCommand;

    #[tokio::test]
    async fn denied_runner_rejects_execution_even_when_tool_is_called() {
        let root = tempfile::tempdir().unwrap();
        let tool = RunCommand::new(root.path(), crate::process::CommandPolicy::denied());

        let result = tool
            .call(serde_json::json!({
                "program": "cargo",
                "args": ["--version"]
            }))
            .await;

        assert!(matches!(result, ToolResult::Error(message) if message.contains("not authorized")));
    }
}
