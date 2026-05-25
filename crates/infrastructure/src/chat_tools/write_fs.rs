use async_trait::async_trait;
use kxai_core::tool::{Tool, ToolDef, ToolResult};
use serde_json::{Value, json};
use std::path::Path;

pub struct WriteFile {
    root_dir: String,
}

impl WriteFile {
    pub fn new(root_dir: impl Into<String>) -> Self {
        Self {
            root_dir: root_dir.into(),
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

        let full_path = Path::new(&self.root_dir).join(path_str);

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
