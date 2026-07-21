use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use kxai_core::tool::{Tool, ToolDef, ToolResult};
use kxai_shared::task::target_includes_path;
use serde_json::{Value, json};

use crate::repository::Repository;

pub fn worker_repository_tools(
    repo: Arc<dyn Repository>,
    writable_paths: Vec<PathBuf>,
) -> Vec<Arc<dyn Tool>> {
    vec![
        Arc::new(RepositoryReadFile::new(repo.clone())),
        Arc::new(RepositoryWriteFile::new(repo.clone(), writable_paths)),
        Arc::new(RepositorySearchFiles::new(repo.clone())),
        Arc::new(RepositoryGrepCode::new(repo)),
    ]
}

pub struct RepositoryReadFile {
    repo: Arc<dyn Repository>,
}

impl RepositoryReadFile {
    pub fn new(repo: Arc<dyn Repository>) -> Self {
        Self { repo }
    }
}

#[async_trait]
impl Tool for RepositoryReadFile {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "read_file".into(),
            description: "Read the contents of a file and return it as text.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Relative path to the file" }
                },
                "required": ["path"]
            }),
            is_destructive: false,
        }
    }

    async fn call(&self, args: Value) -> ToolResult {
        let Some(path) = path_arg(&args) else {
            return ToolResult::Error("missing 'path' argument".into());
        };

        match self.repo.read_file(&path).await {
            Ok(data) => ToolResult::Text(truncate_text(String::from_utf8_lossy(&data).to_string())),
            Err(e) => ToolResult::Error(format!("read_file error: {e}")),
        }
    }
}

pub struct RepositoryWriteFile {
    repo: Arc<dyn Repository>,
    writable_paths: Vec<PathBuf>,
}

impl RepositoryWriteFile {
    pub fn new(repo: Arc<dyn Repository>, writable_paths: Vec<PathBuf>) -> Self {
        Self {
            repo,
            writable_paths,
        }
    }
}

#[async_trait]
impl Tool for RepositoryWriteFile {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "write_file".into(),
            description: "Write content to a file, creating parent directories if needed. WARNING: overwrites existing files.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Relative path to the file" },
                    "content": { "type": "string", "description": "Content to write" }
                },
                "required": ["path", "content"]
            }),
            is_destructive: true,
        }
    }

    async fn call(&self, args: Value) -> ToolResult {
        let Some(path) = path_arg(&args) else {
            return ToolResult::Error("missing 'path' argument".into());
        };
        let Some(content) = args.get("content").and_then(|value| value.as_str()) else {
            return ToolResult::Error("missing 'content' argument".into());
        };

        if !self
            .writable_paths
            .iter()
            .any(|writable| target_includes_path(&writable.to_string_lossy(), &path))
        {
            return ToolResult::Error(format!(
                "path '{}' is not in the writable scope of this task",
                path.display()
            ));
        }

        match self.repo.write_file(&path, content.as_bytes()).await {
            Ok(()) => ToolResult::Text(format!(
                "wrote {} lines to {}",
                content.lines().count(),
                path.display()
            )),
            Err(e) => ToolResult::Error(format!("write_file error: {e}")),
        }
    }
}

pub struct RepositorySearchFiles {
    repo: Arc<dyn Repository>,
}

impl RepositorySearchFiles {
    pub fn new(repo: Arc<dyn Repository>) -> Self {
        Self { repo }
    }
}

#[async_trait]
impl Tool for RepositorySearchFiles {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "search_files".into(),
            description: "Search for files matching a glob pattern. Use ** for recursive matching."
                .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "pattern": { "type": "string", "description": "Glob pattern (e.g. **/*.rs)" }
                },
                "required": ["pattern"]
            }),
            is_destructive: false,
        }
    }

    async fn call(&self, args: Value) -> ToolResult {
        let Some(pattern) = args.get("pattern").and_then(|value| value.as_str()) else {
            return ToolResult::Error("missing 'pattern' argument".into());
        };

        match self.repo.glob(pattern).await {
            Ok(paths) => {
                let mut result = format!("{} matches for '{}':\n", paths.len(), pattern);
                for path in &paths {
                    result.push_str(&format!("  {}\n", path.display()));
                }
                ToolResult::Text(result)
            }
            Err(e) => ToolResult::Error(format!("search_files error: {e}")),
        }
    }
}

pub struct RepositoryGrepCode {
    repo: Arc<dyn Repository>,
}

impl RepositoryGrepCode {
    pub fn new(repo: Arc<dyn Repository>) -> Self {
        Self { repo }
    }
}

#[async_trait]
impl Tool for RepositoryGrepCode {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "grep_code".into(),
            description:
                "Search file contents for a regex pattern, optionally filtered by a file glob."
                    .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "pattern": { "type": "string", "description": "Regex pattern" },
                    "include": { "type": "string", "description": "Optional file glob filter" }
                },
                "required": ["pattern"]
            }),
            is_destructive: false,
        }
    }

    async fn call(&self, args: Value) -> ToolResult {
        let Some(pattern) = args.get("pattern").and_then(|value| value.as_str()) else {
            return ToolResult::Error("missing 'pattern' argument".into());
        };
        let include_glob = args
            .get("include")
            .and_then(|value| value.as_str())
            .unwrap_or("**/*");
        let re = match regex::Regex::new(pattern) {
            Ok(re) => re,
            Err(e) => return ToolResult::Error(format!("invalid regex: {e}")),
        };
        let paths = match self.repo.glob(include_glob).await {
            Ok(paths) => paths,
            Err(e) => return ToolResult::Error(format!("grep_code glob error: {e}")),
        };

        let mut matches = Vec::new();
        for path in paths.iter().take(100) {
            if let Ok(data) = self.repo.read_file(path).await {
                for (index, line) in data.split(|byte| *byte == b'\n').enumerate() {
                    let line = String::from_utf8_lossy(line);
                    if re.is_match(&line) {
                        matches.push(format!("{}:{}: {}", path.display(), index + 1, line.trim()));
                    }
                }
            }
        }

        let mut result = format!(
            "{} matches for '{}' (glob: {}):\n",
            matches.len(),
            pattern,
            include_glob
        );
        for item in matches.iter().take(50) {
            result.push_str(&format!("  {item}\n"));
        }
        if matches.len() > 50 {
            result.push_str(&format!("  ... and {} more matches\n", matches.len() - 50));
        }
        ToolResult::Text(result)
    }
}

fn path_arg(args: &Value) -> Option<PathBuf> {
    args.get("path")
        .and_then(|value| value.as_str())
        .map(PathBuf::from)
}

fn truncate_text(text: String) -> String {
    const MAX_BYTES: usize = 80_000;
    if text.len() <= MAX_BYTES {
        return text;
    }

    let split_at = text
        .char_indices()
        .map(|(index, _)| index)
        .take_while(|index| *index <= MAX_BYTES)
        .last()
        .unwrap_or(0);
    format!(
        "{}...\n[truncated {} bytes]",
        &text[..split_at],
        text.len() - split_at
    )
}
