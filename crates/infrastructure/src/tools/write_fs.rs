//! Capability-aware file-writing tool adapter.

use async_trait::async_trait;
use koteli_core::tool::{Tool, ToolDef, ToolResult};
use serde_json::{Value, json};

use crate::project_path::{ProjectPathError, ProjectPathResolver};

const MAX_WRITE_BYTES: usize = 1024 * 1024;

pub struct WriteFile {
    resolver: Result<ProjectPathResolver, ProjectPathError>,
}

impl WriteFile {
    pub fn new(root_dir: impl Into<String>) -> Self {
        Self {
            resolver: ProjectPathResolver::new(root_dir.into()),
        }
    }
}

#[async_trait]
impl Tool for WriteFile {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "write_file".into(),
            description: "Write content to a file. Creates parent directories if create_parents is true. WARNING: overwrites existing files without confirmation.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Relative path to the file" },
                    "content": { "type": "string", "description": "Content to write" },
                    "create_parents": { "type": "boolean", "description": "Create parent directories if they don't exist", "default": false }
                },
                "required": ["path", "content"]
            }),
            is_destructive: true,
        }
    }

    async fn call(&self, args: Value) -> ToolResult {
        let path_str = match args.get("path").and_then(|v| v.as_str()) {
            Some(p) => p,
            None => return ToolResult::Error("missing 'path' argument".into()),
        };
        let content = match args.get("content").and_then(|v| v.as_str()) {
            Some(c) => c,
            None => return ToolResult::Error("missing 'content' argument".into()),
        };
        let create_parents = args
            .get("create_parents")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if content.len() > MAX_WRITE_BYTES {
            return ToolResult::Error(format!(
                "content exceeds maximum write size of {MAX_WRITE_BYTES} bytes"
            ));
        }

        let resolver = match &self.resolver {
            Ok(resolver) => resolver,
            Err(error) => return ToolResult::Error(error.to_string()),
        };
        let full_path = match resolver.resolve_write(path_str) {
            Ok(path) => path,
            Err(error) => return ToolResult::Error(error.to_string()),
        };

        if let Some(parent) = full_path.parent()
            && create_parents
            && !parent.exists()
            && let Err(e) = tokio::fs::create_dir_all(parent).await
        {
            return ToolResult::Error(format!("failed to create parent directories: {e}"));
        }

        match tokio::fs::write(&full_path, content).await {
            Ok(_) => ToolResult::Text(format!("wrote {} bytes to {path_str}", content.len())),
            Err(e) => ToolResult::Error(format!("write error: {e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use koteli_core::tool::{Tool, ToolResult};

    use super::WriteFile;

    #[tokio::test]
    async fn write_tool_rejects_parent_traversal() {
        let root = tempfile::tempdir().unwrap();
        let tool = WriteFile::new(root.path().to_string_lossy());

        let result = tool
            .call(serde_json::json!({
                "path": "../outside.txt",
                "content": "blocked",
                "create_parents": true
            }))
            .await;

        assert!(matches!(result, ToolResult::Error(_)));
        assert!(!root.path().parent().unwrap().join("outside.txt").exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn write_tool_rejects_symbolic_link_escape() {
        use std::os::unix::fs::symlink;

        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("secret.txt");
        std::fs::write(&target, b"original").unwrap();
        symlink(&target, root.path().join("link.txt")).unwrap();
        let tool = WriteFile::new(root.path().to_string_lossy());

        let result = tool
            .call(serde_json::json!({
                "path": "link.txt",
                "content": "changed"
            }))
            .await;

        assert!(matches!(result, ToolResult::Error(_)));
        assert_eq!(std::fs::read(&target).unwrap(), b"original");
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn write_tool_rejects_reparse_escape_when_supported() {
        use std::io::ErrorKind;
        use std::os::windows::fs::symlink_file;

        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("secret.txt");
        std::fs::write(&target, b"original").unwrap();
        if let Err(error) = symlink_file(&target, root.path().join("link.txt")) {
            if matches!(
                error.kind(),
                ErrorKind::PermissionDenied | ErrorKind::Unsupported
            ) {
                return;
            }
            panic!("failed to create test file link: {error}");
        }
        let tool = WriteFile::new(root.path().to_string_lossy());

        let result = tool
            .call(serde_json::json!({
                "path": "link.txt",
                "content": "changed"
            }))
            .await;

        assert!(matches!(result, ToolResult::Error(_)));
        assert_eq!(std::fs::read(&target).unwrap(), b"original");
    }
}
