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
            description: "Read the contents of a file with line numbers. Supports offset (1-indexed line to start from) and limit (max lines to return). Use offset+limit to paginate large files.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Relative path to the file" },
                    "offset": { "type": "integer", "description": "1-indexed line number to start reading from", "default": 1 },
                    "limit": { "type": "integer", "description": "Maximum lines to return (default 200, max 2000)", "default": 200 }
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
        let offset = args
            .get("offset")
            .and_then(|v| v.as_u64())
            .unwrap_or(1)
            .max(1) as usize;
        let limit = args
            .get("limit")
            .and_then(|v| v.as_u64())
            .unwrap_or(200)
            .min(2000) as usize;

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
                let start = (offset - 1).min(total);
                let end = (start + limit).min(total);
                let selected = &lines[start..end];
                let line_count = selected.len();

                let numbered: Vec<String> = selected
                    .iter()
                    .enumerate()
                    .map(|(i, line)| format!("{}: {}", start + i + 1, line))
                    .collect();
                let display = numbered.join("\n");

                let mut footer = String::new();
                if start > 0 || end < total {
                    footer.push_str(&format!(
                        "\n(lines {}–{} of {total} total)",
                        start + 1,
                        end
                    ));
                }
                if end < total {
                    footer.push_str(&format!(
                        "\n(use offset={} to read more)",
                        end + 1
                    ));
                }

                let header = format!("```{}", ext);
                let summary = format!("{header}\n{display}\n```{footer}");
                let _ = line_count;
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
    use std::fs;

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

    #[tokio::test]
    async fn read_tool_returns_numbered_lines() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("a.txt"), "alpha\nbeta\ngamma").unwrap();
        let tool = ReadFile::new(root.path().to_string_lossy());

        let result = tool
            .call(serde_json::json!({ "path": "a.txt", "limit": 2 }))
            .await;

        match result {
            ToolResult::Text(text) => {
                assert!(text.contains("1: alpha"), "expected line numbers: {text}");
                assert!(text.contains("2: beta"), "expected line numbers: {text}");
                assert!(!text.contains("gamma"), "should be truncated: {text}");
                assert!(text.contains("lines 1–2 of 3 total"));
                assert!(text.contains("offset=3"));
            }
            other => panic!("expected text, got: {other:?}"),
        }
    }

    #[tokio::test]
    async fn read_tool_offset_starts_from_line() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("b.txt"), "line1\nline2\nline3\nline4\nline5").unwrap();
        let tool = ReadFile::new(root.path().to_string_lossy());

        let result = tool
            .call(serde_json::json!({ "path": "b.txt", "offset": 3, "limit": 2 }))
            .await;

        match result {
            ToolResult::Text(text) => {
                assert!(text.contains("3: line3"), "expected offset: {text}");
                assert!(text.contains("4: line4"), "expected offset: {text}");
                assert!(!text.contains("line1"), "should not include before offset: {text}");
                assert!(!text.contains("line5"), "should be truncated: {text}");
                assert!(text.contains("lines 3–4 of 5 total"));
                assert!(text.contains("offset=5"));
            }
            other => panic!("expected text, got: {other:?}"),
        }
    }

    #[tokio::test]
    async fn read_tool_full_file_no_offset_footer() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("c.txt"), "a\nb").unwrap();
        let tool = ReadFile::new(root.path().to_string_lossy());

        let result = tool
            .call(serde_json::json!({ "path": "c.txt" }))
            .await;

        match result {
            ToolResult::Text(text) => {
                assert!(text.contains("1: a"));
                assert!(text.contains("2: b"));
                assert!(!text.contains("offset="), "no footer needed for full file: {text}");
            }
            other => panic!("expected text, got: {other:?}"),
        }
    }
}
