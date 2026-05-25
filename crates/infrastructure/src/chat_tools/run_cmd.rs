use async_trait::async_trait;
use kxai_core::tool::{Tool, ToolDef, ToolResult};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::process::Command;

pub struct RunCommand;

impl Default for RunCommand {
    fn default() -> Self {
        Self::new()
    }
}

impl RunCommand {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl Tool for RunCommand {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "run_command".into(),
            description: "Run a shell command and return its output. Has a configurable timeout. Use for building, testing, linting, and other shell operations.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "command": { "type": "string", "description": "Command to run" },
                    "timeout_secs": { "type": "integer", "description": "Timeout in seconds", "default": 60 },
                    "workdir": { "type": "string", "description": "Working directory (defaults to project root)" }
                },
                "required": ["command"]
            }),
            is_destructive: true,
        }
    }

    async fn call(&self, args: Value) -> ToolResult {
        let command_str = match args.get("command").and_then(|v| v.as_str()) {
            Some(c) => c,
            None => return ToolResult::Error("missing 'command' argument".into()),
        };
        let timeout_secs = args
            .get("timeout_secs")
            .and_then(|v| v.as_u64())
            .unwrap_or(60);

        let mut cmd = if cfg!(target_os = "windows") {
            let mut c = Command::new("cmd");
            c.args(["/C", command_str]);
            c
        } else {
            let mut c = Command::new("sh");
            c.args(["-c", command_str]);
            c
        };

        if let Some(wd) = args.get("workdir").and_then(|v| v.as_str()) {
            cmd.current_dir(wd);
        }

        let output = tokio::time::timeout(Duration::from_secs(timeout_secs), cmd.output()).await;

        match output {
            Ok(Ok(out)) => {
                let stdout = String::from_utf8_lossy(&out.stdout);
                let stderr = String::from_utf8_lossy(&out.stderr);
                let exit_code = out.status.code().unwrap_or(-1);

                let mut parts = Vec::new();
                parts.push(format!("exit code: {exit_code}"));

                if !stdout.is_empty() {
                    let max = 4000;
                    let truncated = if stdout.len() > max {
                        format!("{}...\n(stdout truncated at {max} chars)", &stdout[..max])
                    } else {
                        stdout.to_string()
                    };
                    parts.push(format!("stdout:\n{truncated}"));
                }
                if !stderr.is_empty() {
                    parts.push(format!("stderr:\n{stderr}"));
                }

                ToolResult::Text(parts.join("\n\n"))
            }
            Ok(Err(e)) => ToolResult::Error(format!("command execution error: {e}")),
            Err(_) => ToolResult::Error(format!("command timed out after {timeout_secs}s")),
        }
    }
}
