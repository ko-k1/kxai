//! Capability-aware file-reading tool adapter.

use async_trait::async_trait;
use kxai_core::tool::{Tool, ToolDef, ToolResult};
use serde_json::{Value, json};

use crate::project_path::{ProjectPathError, ProjectPathResolver};

const MAX_READ_BYTES: u64 = 1024 * 1024;

pub struct ReadFile {
    resolver: Result<ProjectPathResolver, ProjectPathError>,
}

impl ReadFile {
    pub fn new(root_dir: impl Into<String>) -> Self {
        Self {
            resolver: ProjectPathResolver::new(root_dir.into()),
        }
    }
}

#[async_trait]
impl Tool for ReadFile {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "read_file".into(),
            description: "Read the contents of a file. Returns the file content, truncated to max_lines if specified.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Relative path to the file" },
                    "max_lines": { "type": "integer", "description": "Maximum lines to return", "default": 200 }
                },
                "required": ["path"]
            }),
            is_destructive: false,
        }
    }

    async fn call(&self, args: Value) -> ToolResult {
        let path_str = match args.get("path").and_then(|v| v.as_str()) {
            Some(p) => p,
            None => return ToolResult::Error("missing 'path' argument".into()),
        };
        let max_lines = args
            .get("max_lines")
            .and_then(|v| v.as_u64())
            .unwrap_or(200) as usize;

        let resolver = match &self.resolver {
            Ok(resolver) => resolver,
            Err(error) => return ToolResult::Error(error.to_string()),
        };
        let full_path = match resolver.resolve_file(path_str) {
            Ok(path) => path,
            Err(error) => return ToolResult::Error(error.to_string()),
        };
        if let Err(error) = resolver.enforce_file_size(&full_path, MAX_READ_BYTES) {
            return ToolResult::Error(error.to_string());
        }

        let ext = full_path.extension().and_then(|e| e.to_str()).unwrap_or("");
        if is_binary_ext(ext) {
            return ToolResult::Error(format!("cannot read binary file: {path_str}"));
        }

        match tokio::fs::read_to_string(&full_path).await {
            Ok(content) => {
                let lines: Vec<&str> = content.lines().collect();
                let total = lines.len();
                let truncated = if lines.len() > max_lines {
                    &lines[..max_lines]
                } else {
                    &lines[..]
                };
                let display = truncated.join("\n");
                let summary = if total > max_lines {
                    format!(
                        "{}\n...\n(file truncated: showing first {max_lines} of {total} lines)",
                        display
                    )
                } else {
                    format!("```{}\n{}\n```", ext, display)
                };
                ToolResult::Text(summary)
            }
            Err(e) => ToolResult::Error(format!("read error: {e}")),
        }
    }
}

fn is_binary_ext(ext: &str) -> bool {
    matches!(
        ext,
        "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "bmp"
            | "ico"
            | "svg"
            | "woff"
            | "woff2"
            | "ttf"
            | "eot"
            | "mp3"
            | "mp4"
            | "wav"
            | "ogg"
            | "pyc"
            | "class"
            | "o"
            | "so"
            | "dll"
            | "exe"
            | "zip"
            | "tar"
            | "gz"
            | "bz2"
            | "7z"
            | "rar"
    )
}

#[cfg(test)]
mod tests {
    use kxai_core::tool::{Tool, ToolResult};

    use super::ReadFile;

    #[tokio::test]
    async fn read_tool_rejects_parent_traversal() {
        let root = tempfile::tempdir().unwrap();
        let tool = ReadFile::new(root.path().to_string_lossy());

        let result = tool
            .call(serde_json::json!({ "path": "../outside.txt" }))
            .await;

        assert!(matches!(result, ToolResult::Error(_)));
    }
}
