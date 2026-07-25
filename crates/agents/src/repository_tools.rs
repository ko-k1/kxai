//! Repository-backed tools used by code workers.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use kxai_core::repository::Repository;
use kxai_core::tool::{Tool, ToolDef, ToolResult};
use kxai_shared::task::target_includes_path;
use serde_json::{Value, json};

const MAX_REPOSITORY_TOOL_FILE_BYTES: usize = 1024 * 1024;
const MAX_SEARCH_RESULTS: usize = 200;
const MAX_GREP_FILES: usize = 100;
const MAX_GREP_MATCHES: usize = 50;
const MAX_GREP_LINE_CHARS: usize = 500;

pub fn code_repository_tools(
    repo: Arc<dyn Repository>,
    allow_read: bool,
    writable_paths: Vec<PathBuf>,
) -> Vec<Arc<dyn Tool>> {
    let mut tools: Vec<Arc<dyn Tool>> = Vec::new();
    if allow_read {
        tools.extend([
            Arc::new(RepositoryReadFile::new(repo.clone())) as Arc<dyn Tool>,
            Arc::new(RepositorySearchFiles::new(repo.clone())) as Arc<dyn Tool>,
            Arc::new(RepositoryGrepCode::new(repo.clone())) as Arc<dyn Tool>,
        ]);
    }
    if !writable_paths.is_empty() {
        tools.push(Arc::new(RepositoryWriteFile::new(repo, writable_paths)));
    }
    tools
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
            Ok(data) if data.len() > MAX_REPOSITORY_TOOL_FILE_BYTES => ToolResult::Error(format!(
                "read_file error: {} exceeds the {}-byte tool limit",
                path.display(),
                MAX_REPOSITORY_TOOL_FILE_BYTES
            )),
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
        if content.len() > MAX_REPOSITORY_TOOL_FILE_BYTES {
            return ToolResult::Error(format!(
                "write_file error: {} exceeds the {}-byte tool limit",
                path.display(),
                MAX_REPOSITORY_TOOL_FILE_BYTES
            ));
        }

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
                for path in paths.iter().take(MAX_SEARCH_RESULTS) {
                    result.push_str(&format!("  {}\n", path.display()));
                }
                if paths.len() > MAX_SEARCH_RESULTS {
                    result.push_str(&format!(
                        "  ... and {} more matches\n",
                        paths.len() - MAX_SEARCH_RESULTS
                    ));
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
        let mut truncated = false;
        'files: for path in paths.iter().take(MAX_GREP_FILES) {
            if let Ok(data) = self.repo.read_file(path).await
                && data.len() <= MAX_REPOSITORY_TOOL_FILE_BYTES
            {
                for (index, line) in data.split(|byte| *byte == b'\n').enumerate() {
                    let line = String::from_utf8_lossy(line);
                    if re.is_match(&line) {
                        if matches.len() == MAX_GREP_MATCHES {
                            truncated = true;
                            break 'files;
                        }
                        matches.push(format!(
                            "{}:{}: {}",
                            path.display(),
                            index + 1,
                            truncate_chars(line.trim(), MAX_GREP_LINE_CHARS)
                        ));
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
        for item in &matches {
            result.push_str(&format!("  {item}\n"));
        }
        if truncated {
            result.push_str(&format!(
                "  ... additional matches omitted after the {MAX_GREP_MATCHES}-result limit\n"
            ));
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

fn truncate_chars(value: &str, max_chars: usize) -> String {
    let mut chars = value.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{prefix}...")
    } else {
        prefix
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use kxai_core::repository::Repository;
    use kxai_core::tool::{Tool, ToolResult};

    use crate::test_support::TestRepository;

    use super::{
        RepositoryGrepCode, RepositoryReadFile, RepositorySearchFiles, RepositoryWriteFile,
        code_repository_tools,
    };

    #[test]
    fn read_only_worker_toolset_omits_write_tool() {
        let tools = code_repository_tools(Arc::new(TestRepository::new()), true, Vec::new());
        let names: Vec<_> = tools.iter().map(|tool| tool.def().name).collect();

        assert!(!names.iter().any(|name| name == "write_file"));
    }

    #[test]
    fn no_read_worker_toolset_omits_read_and_search_tools() {
        let tools = code_repository_tools(
            Arc::new(TestRepository::new()),
            false,
            vec![Path::new("src/lib.rs").to_path_buf()],
        );
        let names: Vec<_> = tools.iter().map(|tool| tool.def().name).collect();

        assert_eq!(names, vec!["write_file"]);
    }

    #[tokio::test]
    async fn repository_read_tool_rejects_oversized_content() {
        let repo = Arc::new(TestRepository::new());
        repo.write_file(Path::new("large.txt"), &vec![b'x'; 1024 * 1024 + 1])
            .await
            .unwrap();
        let tool = RepositoryReadFile::new(repo);

        let result = tool.call(serde_json::json!({ "path": "large.txt" })).await;

        assert!(matches!(result, ToolResult::Error(message) if message.contains("tool limit")));
    }

    #[tokio::test]
    async fn repository_write_tool_rejects_oversized_content() {
        let repo = Arc::new(TestRepository::new());
        let tool = RepositoryWriteFile::new(repo, vec![Path::new("large.txt").to_path_buf()]);
        let content = "x".repeat(1024 * 1024 + 1);

        let result = tool
            .call(serde_json::json!({ "path": "large.txt", "content": content }))
            .await;

        assert!(matches!(result, ToolResult::Error(message) if message.contains("tool limit")));
    }

    #[tokio::test]
    async fn repository_search_tool_bounds_rendered_results() {
        let repo = Arc::new(TestRepository::new());
        for index in 0..205 {
            repo.write_file(
                Path::new(&format!("src/generated_{index}.rs")),
                b"generated",
            )
            .await
            .unwrap();
        }
        let tool = RepositorySearchFiles::new(repo);

        let result = tool.call(serde_json::json!({ "pattern": "**/*.rs" })).await;

        assert!(
            matches!(result, ToolResult::Text(message) if message.contains("and 5 more matches"))
        );
    }

    #[tokio::test]
    async fn repository_grep_tool_bounds_matches_and_line_length() {
        let repo = Arc::new(TestRepository::new());
        let mut content = format!("needle {}\n", "x".repeat(600));
        for index in 1..55 {
            content.push_str(&format!("needle line {index}\n"));
        }
        repo.write_file(Path::new("src/grep.rs"), content.as_bytes())
            .await
            .unwrap();
        let tool = RepositoryGrepCode::new(repo);

        let result = tool
            .call(serde_json::json!({
                "pattern": "needle",
                "include": "**/*.rs"
            }))
            .await;

        let ToolResult::Text(message) = result else {
            panic!("expected bounded grep text result");
        };
        assert!(message.contains("50 matches"));
        assert_eq!(
            message
                .lines()
                .filter(|line| line.contains("grep.rs:"))
                .count(),
            50
        );
        assert!(message.contains("additional matches omitted"));
        assert!(!message.contains(&"x".repeat(501)));
    }
}
