//! Repository-backed tools used by code workers.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use koteli_core::repository::Repository;
use koteli_core::tool::{Tool, ToolDef, ToolResult};
use koteli_shared::context::truncate_chars;
use koteli_shared::task::target_includes_path;
use koteli_shared::text_window::{DEFAULT_LINE_LIMIT, LineWindow, MAX_LINE_LIMIT};
use serde_json::{Value, json};

const MAX_REPOSITORY_TOOL_FILE_BYTES: usize = 1024 * 1024;
const MAX_SEARCH_RESULTS: usize = 200;
const MAX_GREP_FILES: usize = 100;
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
            Arc::new(RepositoryDataAnalyze::new(repo.clone())) as Arc<dyn Tool>,
        ]);
    }
    if !writable_paths.is_empty() {
        tools.push(Arc::new(RepositoryEditFile::new(
            repo.clone(),
            writable_paths.clone(),
        )));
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
            description: "Read the contents of a file and return it as text. Supports offset (1-indexed line to start from) and limit (max lines to return). Use offset+limit to paginate large files.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Relative path to the file" },
                    "offset": { "type": "integer", "description": "1-indexed line number to start reading from", "default": 1 },
                    "limit": { "type": "integer", "description": format!("Maximum lines to return (default {DEFAULT_LINE_LIMIT}, max {MAX_LINE_LIMIT})"), "default": DEFAULT_LINE_LIMIT }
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
        let window = LineWindow::new(
            args.get("offset").and_then(Value::as_u64),
            args.get("limit").and_then(Value::as_u64),
        );

        match self.repo.read_file(&path).await {
            Ok(data) if data.len() > MAX_REPOSITORY_TOOL_FILE_BYTES => ToolResult::Error(format!(
                "read_file error: {} exceeds the {}-byte tool limit",
                path.display(),
                MAX_REPOSITORY_TOOL_FILE_BYTES
            )),
            Ok(data) => ToolResult::Text(truncate_text(
                window.render(&String::from_utf8_lossy(&data)),
            )),
            Err(e) => ToolResult::Error(format!("read_file error: {e}")),
        }
    }
}

pub struct RepositoryEditFile {
    repo: Arc<dyn Repository>,
    writable_paths: Vec<PathBuf>,
}

impl RepositoryEditFile {
    pub fn new(repo: Arc<dyn Repository>, writable_paths: Vec<PathBuf>) -> Self {
        Self {
            repo,
            writable_paths,
        }
    }
}

#[async_trait]
impl Tool for RepositoryEditFile {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "edit_file".into(),
            description: "Replace exact text in an existing UTF-8 file. By default old_text must occur exactly once; set replace_all to replace every occurrence.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Relative path to the existing file" },
                    "old_text": { "type": "string", "description": "Exact text to replace; must be non-empty" },
                    "new_text": { "type": "string", "description": "Replacement text" },
                    "replace_all": { "type": "boolean", "description": "Replace every occurrence instead of requiring exactly one", "default": false }
                },
                "required": ["path", "old_text", "new_text"]
            }),
            is_destructive: true,
        }
    }

    async fn call(&self, args: Value) -> ToolResult {
        let Some(path) = path_arg(&args) else {
            return ToolResult::Error("missing 'path' argument".into());
        };
        let Some(old_text) = args.get("old_text").and_then(Value::as_str) else {
            return ToolResult::Error("missing 'old_text' argument".into());
        };
        let Some(new_text) = args.get("new_text").and_then(Value::as_str) else {
            return ToolResult::Error("missing 'new_text' argument".into());
        };
        if old_text.is_empty() {
            return ToolResult::Error("'old_text' must not be empty".into());
        }
        let replace_all = args
            .get("replace_all")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        if !path_is_writable(&self.writable_paths, &path) {
            return ToolResult::Error(format!(
                "path '{}' is not in the writable scope of this task",
                path.display()
            ));
        }

        let data = match self.repo.read_file(&path).await {
            Ok(data) if data.len() > MAX_REPOSITORY_TOOL_FILE_BYTES => {
                return ToolResult::Error(format!(
                    "edit_file error: {} exceeds the {}-byte tool limit",
                    path.display(),
                    MAX_REPOSITORY_TOOL_FILE_BYTES
                ));
            }
            Ok(data) => data,
            Err(error) => return ToolResult::Error(format!("edit_file read error: {error}")),
        };
        let content = match String::from_utf8(data) {
            Ok(content) => content,
            Err(_) => {
                return ToolResult::Error(format!(
                    "edit_file error: {} is not valid UTF-8 text",
                    path.display()
                ));
            }
        };
        let occurrences = content.matches(old_text).count();
        if occurrences == 0 {
            return ToolResult::Error(format!(
                "edit_file error: old_text was not found in {}",
                path.display()
            ));
        }
        if !replace_all && occurrences != 1 {
            return ToolResult::Error(format!(
                "edit_file error: old_text occurs {occurrences} times in {}; provide more context or set replace_all",
                path.display()
            ));
        }
        let replacement_count = if replace_all { occurrences } else { 1 };
        let source_lines = content
            .match_indices(old_text)
            .take(replacement_count)
            .map(|(byte_index, _)| {
                content[..byte_index]
                    .bytes()
                    .filter(|byte| *byte == b'\n')
                    .count()
                    + 1
            })
            .collect::<Vec<_>>();
        let edited_len = content
            .len()
            .checked_sub(old_text.len().saturating_mul(replacement_count))
            .and_then(|length| length.checked_add(new_text.len().checked_mul(replacement_count)?));
        if edited_len.is_none_or(|length| length > MAX_REPOSITORY_TOOL_FILE_BYTES) {
            return ToolResult::Error(format!(
                "edit_file error: {} exceeds the {}-byte tool limit after editing",
                path.display(),
                MAX_REPOSITORY_TOOL_FILE_BYTES
            ));
        }
        let edited = if replace_all {
            content.replace(old_text, new_text)
        } else {
            content.replacen(old_text, new_text, 1)
        };
        match self.repo.write_file(&path, edited.as_bytes()).await {
            Ok(()) => {
                let location = if source_lines.len() == 1 {
                    format!(" at line {}", source_lines[0])
                } else {
                    format!(
                        " at lines {}",
                        source_lines
                            .iter()
                            .map(usize::to_string)
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                };
                ToolResult::Text(format!(
                    "edited {} ({} replacement{}{location})",
                    path.display(),
                    occurrences,
                    if occurrences == 1 { "" } else { "s" }
                ))
            }
            Err(error) => ToolResult::Error(format!("edit_file write error: {error}")),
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

        if !path_is_writable(&self.writable_paths, &path) {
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

fn path_is_writable(writable_paths: &[PathBuf], path: &std::path::Path) -> bool {
    writable_paths
        .iter()
        .any(|writable| target_includes_path(&writable.to_string_lossy(), path))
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
            description: "Search file contents for a regex pattern. Returns matching lines with file paths and line numbers.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "pattern": { "type": "string", "description": "Regex pattern to search" },
                    "path_glob": { "type": "string", "description": "Optional file glob filter (e.g. '*.rs')" },
                    "max_results": { "type": "integer", "description": "Maximum results to return", "default": 30 }
                },
                "required": ["pattern"]
            }),
            is_destructive: false,
        }
    }

    async fn call(&self, args: Value) -> ToolResult {
        let pattern_str = match args.get("pattern").and_then(|v| v.as_str()) {
            Some(p) => p,
            None => return ToolResult::Error("missing 'pattern' argument".into()),
        };
        let max_results = args
            .get("max_results")
            .and_then(|v| v.as_u64())
            .unwrap_or(30) as usize;
        let path_filter = args.get("path_glob").and_then(|v| v.as_str());
        let re = match regex::Regex::new(pattern_str) {
            Ok(re) => re,
            Err(e) => return ToolResult::Error(format!("invalid regex pattern: {e}")),
        };

        let scope = match self.repo.glob("**/*").await {
            Ok(paths) => paths,
            Err(e) => {
                return ToolResult::Error(format!("grep_code failed to enumerate files: {e}"));
            }
        };
        let paths: Vec<_> = if let Some(filter) = path_filter {
            let matcher = match globset::Glob::new(filter) {
                Ok(g) => g.compile_matcher(),
                Err(e) => {
                    return ToolResult::Error(format!("invalid path_glob pattern: {e}"));
                }
            };
            scope.into_iter().filter(|p| matcher.is_match(p)).collect()
        } else {
            scope
        };

        let mut results = Vec::new();
        let mut skipped = Vec::new();
        let mut files_scanned = 0;

        for path in paths.iter().take(MAX_GREP_FILES) {
            match self.repo.read_file(path).await {
                Ok(data) if data.len() <= MAX_REPOSITORY_TOOL_FILE_BYTES => {
                    files_scanned += 1;
                    let content = String::from_utf8_lossy(&data);
                    for (line_number, line) in content.lines().enumerate() {
                        if re.is_match(line) {
                            results.push(format!(
                                "{}:{}: {}",
                                path.display(),
                                line_number + 1,
                                truncate_chars(line.trim(), MAX_GREP_LINE_CHARS)
                            ));
                            if results.len() >= max_results {
                                break;
                            }
                        }
                    }
                }
                Ok(_) => {
                    skipped.push(format!(
                        "{} (exceeds {}-byte limit)",
                        path.display(),
                        MAX_REPOSITORY_TOOL_FILE_BYTES
                    ));
                }
                Err(e) => {
                    skipped.push(format!("{} ({})", path.display(), e));
                }
            }
            if results.len() >= max_results {
                break;
            }
        }

        let mut output = if results.is_empty() {
            format!("No matches found across {files_scanned} files.")
        } else {
            format!(
                "{} matches across {files_scanned} files:\n{}",
                results.len(),
                results.join("\n")
            )
        };

        if !skipped.is_empty() {
            output.push_str(&format!(
                "\n{} files skipped: {}",
                skipped.len(),
                skipped.join("; ")
            ));
        }

        ToolResult::Text(output)
    }
}

/// Repository-backed `data_analyze` tool: bounded CSV/JSON summary.
///
/// WHY: Phase-1 generalization needs a non-code read tool. It answers
/// through the `Repository` port (capability- and ignore-checked by the
/// caller) and never touches the filesystem, network, or environment.
pub struct RepositoryDataAnalyze {
    repo: Arc<dyn Repository>,
}

impl RepositoryDataAnalyze {
    /// Build the tool over `repo`.
    pub fn new(repo: Arc<dyn Repository>) -> Self {
        Self { repo }
    }
}

const MAX_DATA_ANALYZE_ROWS: usize = 20;
const MAX_DATA_ANALYZE_OUTPUT_BYTES: usize = 8 * 1024;

#[async_trait]
impl Tool for RepositoryDataAnalyze {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "data_analyze".into(),
            description: "Summarize a CSV or JSON data file: row/column counts, column names, sample rows, and numeric min/max/mean. Read-only; use read_file for full content.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Relative path to a .csv, .json, or text data file" },
                    "max_rows": { "type": "integer", "description": "Sample rows to show (default 5, max 20)", "default": 5 }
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
        let max_rows = args
            .get("max_rows")
            .and_then(Value::as_u64)
            .map_or(5, |value| (value as usize).clamp(1, MAX_DATA_ANALYZE_ROWS));

        let data = match self.repo.read_file(&path).await {
            Ok(data) if data.len() > MAX_REPOSITORY_TOOL_FILE_BYTES => {
                return ToolResult::Error(format!(
                    "data_analyze error: {} exceeds the {}-byte tool limit",
                    path.display(),
                    MAX_REPOSITORY_TOOL_FILE_BYTES
                ));
            }
            Ok(data) => data,
            Err(error) => return ToolResult::Error(format!("data_analyze error: {error}")),
        };
        let content = match String::from_utf8(data) {
            Ok(content) => content,
            Err(_) => {
                return ToolResult::Error(format!(
                    "data_analyze error: {} is not valid UTF-8 text",
                    path.display()
                ));
            }
        };
        let output = if is_json_path(&path, &content) {
            summarize_json(&content, max_rows)
        } else {
            summarize_csv(&content, max_rows)
        };
        ToolResult::Text(truncate_bytes(output, MAX_DATA_ANALYZE_OUTPUT_BYTES))
    }
}

fn is_json_path(path: &std::path::Path, content: &str) -> bool {
    if path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
    {
        return true;
    }
    let trimmed = content.trim_start();
    trimmed.starts_with('{') || trimmed.starts_with('[')
}

fn summarize_csv(content: &str, max_rows: usize) -> String {
    let mut lines = content.lines().filter(|line| !line.trim().is_empty());
    let Some(header) = lines.next() else {
        return "data_analyze: file is empty".to_owned();
    };
    let columns: Vec<String> = header
        .split(',')
        .map(|cell| cell.trim().to_string())
        .collect();
    let rows: Vec<Vec<String>> = lines
        .map(|line| {
            line.split(',')
                .map(|cell| cell.trim().to_string())
                .collect()
        })
        .collect();
    let mut output = format!(
        "{} rows x {} columns\ncolumns: {}\n",
        rows.len(),
        columns.len(),
        columns.join(", ")
    );
    for (index, row) in rows.iter().take(max_rows).enumerate() {
        output.push_str(&format!("row {}: {}\n", index + 1, row.join(", ")));
    }
    if rows.len() > max_rows {
        output.push_str(&format!("... and {} more rows\n", rows.len() - max_rows));
    }
    // WHY numeric summary: min/max/mean answers "what is this data" without dumping it.
    for (col_index, column) in columns.iter().enumerate() {
        let numbers: Vec<f64> = rows
            .iter()
            .filter_map(|row| row.get(col_index)?.parse::<f64>().ok())
            .collect();
        if numbers.len() == rows.len() && !numbers.is_empty() {
            let min = numbers.iter().cloned().fold(f64::INFINITY, f64::min);
            let max = numbers.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
            let mean = numbers.iter().sum::<f64>() / numbers.len() as f64;
            output.push_str(&format!("{column}: min={min}, max={max}, mean={mean:.2}\n"));
        }
    }
    output
}

fn summarize_json(content: &str, max_rows: usize) -> String {
    let value: serde_json::Value = match serde_json::from_str(content) {
        Ok(value) => value,
        Err(error) => return format!("data_analyze error: invalid JSON: {error}"),
    };
    match &value {
        serde_json::Value::Array(items) => {
            let mut output = format!("JSON array with {} items\n", items.len());
            if let Some(serde_json::Value::Object(first)) = items.first() {
                let keys: Vec<&String> = first.keys().collect();
                output.push_str(&format!(
                    "keys: {}\n",
                    keys.iter()
                        .map(|key| key.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            for (index, item) in items.iter().take(max_rows).enumerate() {
                let preview = serde_json::to_string(item).unwrap_or_default();
                output.push_str(&format!(
                    "item {}: {}\n",
                    index + 1,
                    truncate_chars_preview(&preview, 300)
                ));
            }
            if items.len() > max_rows {
                output.push_str(&format!("... and {} more items\n", items.len() - max_rows));
            }
            output
        }
        serde_json::Value::Object(map) => {
            format!(
                "JSON object with {} keys: {}\n",
                map.len(),
                map.keys()
                    .map(|key| key.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        }
        _ => "JSON scalar value".to_owned(),
    }
}

fn truncate_chars_preview(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    text.chars().take(max_chars).collect::<String>() + "..."
}

fn truncate_bytes(text: String, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text;
    }
    let split_at = text
        .char_indices()
        .map(|(index, _)| index)
        .take_while(|index| *index <= max_bytes)
        .last()
        .unwrap_or(0);
    format!(
        "{}...\n[truncated {} bytes]",
        &text[..split_at],
        text.len() - split_at
    )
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

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use koteli_core::repository::Repository;
    use koteli_core::tool::{Tool, ToolResult};

    use crate::test_support::TestRepository;

    use super::{
        RepositoryDataAnalyze, RepositoryEditFile, RepositoryGrepCode, RepositoryReadFile,
        RepositorySearchFiles, RepositoryWriteFile, code_repository_tools,
    };

    #[test]
    fn read_only_worker_toolset_omits_write_tool() {
        let tools = code_repository_tools(Arc::new(TestRepository::new()), true, Vec::new());
        let names: Vec<_> = tools.iter().map(|tool| tool.def().name).collect();

        assert!(!names.iter().any(|name| name == "write_file"));
        assert!(!names.iter().any(|name| name == "edit_file"));
    }

    #[test]
    fn read_only_worker_toolset_includes_data_analyze() {
        let tools = code_repository_tools(Arc::new(TestRepository::new()), true, Vec::new());
        let names: Vec<_> = tools.iter().map(|tool| tool.def().name).collect();

        assert!(names.iter().any(|name| name == "data_analyze"));
    }

    #[test]
    fn no_read_worker_toolset_omits_read_and_search_tools() {
        let tools = code_repository_tools(
            Arc::new(TestRepository::new()),
            false,
            vec![Path::new("src/lib.rs").to_path_buf()],
        );
        let names: Vec<_> = tools.iter().map(|tool| tool.def().name).collect();

        assert_eq!(names, vec!["edit_file", "write_file"]);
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
    async fn data_analyze_summarizes_csv_with_stats() {
        let repo = Arc::new(TestRepository::new());
        repo.write_file(Path::new("data.csv"), b"name,age\nana,30\nbob,40\n")
            .await
            .unwrap();
        let tool = RepositoryDataAnalyze::new(repo);

        let result = tool.call(serde_json::json!({ "path": "data.csv" })).await;

        let ToolResult::Text(message) = result else {
            panic!("expected text summary");
        };
        assert!(message.contains("2 rows x 2 columns"), "{message}");
        assert!(message.contains("age"), "{message}");
        assert!(message.contains("min=30"), "{message}");
    }

    #[tokio::test]
    async fn data_analyze_rejects_missing_path_and_invalid_json() {
        let repo = Arc::new(TestRepository::new());
        let tool = RepositoryDataAnalyze::new(repo.clone());
        let missing = tool.call(serde_json::json!({})).await;
        assert!(matches!(missing, ToolResult::Error(message) if message.contains("'path'")));

        repo.write_file(Path::new("bad.json"), b"{ invalid")
            .await
            .unwrap();
        let invalid = tool.call(serde_json::json!({ "path": "bad.json" })).await;
        let ToolResult::Text(message) = invalid else {
            panic!("expected text error for invalid JSON");
        };
        assert!(message.contains("invalid JSON"), "{message}");
    }

    #[tokio::test]
    async fn repository_read_tool_returns_whole_small_file_without_paging_footer() {
        let repo = Arc::new(TestRepository::new());
        repo.write_file(Path::new("a.txt"), b"alpha\nbeta\ngamma")
            .await
            .unwrap();
        let tool = RepositoryReadFile::new(repo);

        let result = tool.call(serde_json::json!({ "path": "a.txt" })).await;

        let ToolResult::Text(message) = result else {
            panic!("expected text result");
        };
        assert_eq!(message, "alpha\nbeta\ngamma");
    }

    #[tokio::test]
    async fn repository_read_tool_pages_with_offset_and_limit() {
        let repo = Arc::new(TestRepository::new());
        repo.write_file(Path::new("b.txt"), b"line1\nline2\nline3\nline4\nline5")
            .await
            .unwrap();
        let tool = RepositoryReadFile::new(repo);

        let result = tool
            .call(serde_json::json!({ "path": "b.txt", "offset": 3, "limit": 2 }))
            .await;

        let ToolResult::Text(message) = result else {
            panic!("expected text result");
        };
        assert!(message.starts_with("line3\nline4"), "got: {message}");
        assert!(!message.contains("line1"), "got: {message}");
        assert!(!message.contains("line5"), "got: {message}");
        assert!(message.contains("lines 3–4 of 5 total"), "got: {message}");
        assert!(message.contains("offset=5"), "got: {message}");
    }

    #[tokio::test]
    async fn repository_read_tool_truncates_beyond_default_limit() {
        let repo = Arc::new(TestRepository::new());
        let content = (1..=250)
            .map(|index| format!("line{index}"))
            .collect::<Vec<_>>()
            .join("\n");
        repo.write_file(Path::new("long.txt"), content.as_bytes())
            .await
            .unwrap();
        let tool = RepositoryReadFile::new(repo);

        let result = tool.call(serde_json::json!({ "path": "long.txt" })).await;

        let ToolResult::Text(message) = result else {
            panic!("expected text result");
        };
        assert!(
            message.contains("lines 1–200 of 250 total"),
            "got: {message}"
        );
        assert!(message.contains("offset=201"), "got: {message}");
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
    async fn repository_edit_tool_replaces_exact_text_and_enforces_scope() {
        let repo = Arc::new(TestRepository::new());
        repo.write_file(Path::new("src/lib.rs"), b"fn old() {}\n")
            .await
            .unwrap();
        let tool =
            RepositoryEditFile::new(repo.clone(), vec![Path::new("src/lib.rs").to_path_buf()]);

        let result = tool
            .call(serde_json::json!({
                "path": "src/lib.rs",
                "old_text": "old",
                "new_text": "new"
            }))
            .await;
        let denied = tool
            .call(serde_json::json!({
                "path": "src/other.rs",
                "old_text": "old",
                "new_text": "new"
            }))
            .await;

        assert!(matches!(result, ToolResult::Text(message) if message.contains("1 replacement")));
        assert!(matches!(denied, ToolResult::Error(message) if message.contains("writable scope")));
        assert_eq!(
            repo.read_file(Path::new("src/lib.rs")).await.unwrap(),
            b"fn new() {}\n"
        );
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
                "path_glob": "**/*.rs",
                "max_results": 50
            }))
            .await;

        let ToolResult::Text(message) = result else {
            panic!("expected bounded grep text result");
        };
        assert!(message.contains("50 matches across"));
        assert_eq!(
            message
                .lines()
                .filter(|line| line.contains("grep.rs:"))
                .count(),
            50
        );
        assert!(!message.contains(&"x".repeat(501)));
    }
}
