//! Capability-aware exact file-editing tool adapter.

use async_trait::async_trait;
use koteli_core::tool::{Tool, ToolDef, ToolResult};
use serde_json::{Value, json};

use crate::project_path::{ProjectPathError, ProjectPathResolver};

const MAX_EDIT_BYTES: u64 = 1024 * 1024;

pub struct EditFile {
    resolver: Result<ProjectPathResolver, ProjectPathError>,
}

impl EditFile {
    pub fn new(root_dir: impl Into<String>) -> Self {
        Self {
            resolver: ProjectPathResolver::new(root_dir.into()),
        }
    }
}

#[async_trait]
impl Tool for EditFile {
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
        let Some(path_str) = args.get("path").and_then(Value::as_str) else {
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

        let resolver = match &self.resolver {
            Ok(resolver) => resolver,
            Err(error) => return ToolResult::Error(error.to_string()),
        };
        let full_path = match resolver.resolve_file(path_str) {
            Ok(path) => path,
            Err(error) => return ToolResult::Error(error.to_string()),
        };
        if let Err(error) = resolver.enforce_file_size(&full_path, MAX_EDIT_BYTES) {
            return ToolResult::Error(error.to_string());
        }

        let content = match tokio::fs::read_to_string(&full_path).await {
            Ok(content) => content,
            Err(error) => return ToolResult::Error(format!("edit read error: {error}")),
        };
        let occurrences = content.matches(old_text).count();
        if occurrences == 0 {
            return ToolResult::Error(format!(
                "edit_file error: old_text was not found in {path_str}"
            ));
        }
        if !replace_all && occurrences != 1 {
            return ToolResult::Error(format!(
                "edit_file error: old_text occurs {occurrences} times in {path_str}; provide more context or set replace_all"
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
        if edited_len.is_none_or(|length| length > MAX_EDIT_BYTES as usize) {
            return ToolResult::Error(format!(
                "edited content exceeds maximum file size of {MAX_EDIT_BYTES} bytes"
            ));
        }

        let edited = if replace_all {
            content.replace(old_text, new_text)
        } else {
            content.replacen(old_text, new_text, 1)
        };
        match tokio::fs::write(&full_path, edited).await {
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
                    "edited {path_str} ({occurrences} replacement{}{location})",
                    if occurrences == 1 { "" } else { "s" }
                ))
            }
            Err(error) => ToolResult::Error(format!("edit write error: {error}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use koteli_core::tool::{Tool, ToolResult};

    use super::EditFile;

    #[tokio::test]
    async fn edit_file_replaces_one_exact_match() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("lib.rs"), "fn old() {}\n").unwrap();
        let tool = EditFile::new(root.path().to_string_lossy());

        let result = tool
            .call(serde_json::json!({
                "path": "lib.rs",
                "old_text": "old",
                "new_text": "new"
            }))
            .await;

        assert!(matches!(result, ToolResult::Text(message) if message.contains("1 replacement")));
        assert_eq!(
            std::fs::read_to_string(root.path().join("lib.rs")).unwrap(),
            "fn new() {}\n"
        );
    }

    #[tokio::test]
    async fn edit_file_reports_real_source_line_for_the_replacement() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join("lib.rs"),
            "first\nsecond\nfn old() {}\nfourth\n",
        )
        .unwrap();
        let tool = EditFile::new(root.path().to_string_lossy());

        let result = tool
            .call(serde_json::json!({
                "path": "lib.rs",
                "old_text": "fn old() {}",
                "new_text": "fn new() {}"
            }))
            .await;

        assert!(matches!(
            result,
            ToolResult::Text(message) if message.contains("at line 3")
        ));
    }

    #[tokio::test]
    async fn edit_file_rejects_missing_and_ambiguous_matches_without_writing() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("values.txt");
        std::fs::write(&path, "same same").unwrap();
        let tool = EditFile::new(root.path().to_string_lossy());

        let ambiguous = tool
            .call(serde_json::json!({
                "path": "values.txt",
                "old_text": "same",
                "new_text": "changed"
            }))
            .await;
        let missing = tool
            .call(serde_json::json!({
                "path": "values.txt",
                "old_text": "absent",
                "new_text": "changed"
            }))
            .await;

        assert!(matches!(ambiguous, ToolResult::Error(message) if message.contains("2 times")));
        assert!(matches!(missing, ToolResult::Error(message) if message.contains("not found")));
        assert_eq!(std::fs::read_to_string(path).unwrap(), "same same");
    }

    #[tokio::test]
    async fn edit_file_replace_all_changes_every_match() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("values.txt");
        std::fs::write(&path, "same same").unwrap();
        let tool = EditFile::new(root.path().to_string_lossy());

        let result = tool
            .call(serde_json::json!({
                "path": "values.txt",
                "old_text": "same",
                "new_text": "changed",
                "replace_all": true
            }))
            .await;

        assert!(matches!(result, ToolResult::Text(message) if message.contains("2 replacements")));
        assert_eq!(std::fs::read_to_string(path).unwrap(), "changed changed");
    }

    #[tokio::test]
    async fn edit_file_rejects_parent_traversal() {
        let root = tempfile::tempdir().unwrap();
        let tool = EditFile::new(root.path().to_string_lossy());

        let result = tool
            .call(serde_json::json!({
                "path": "../outside.txt",
                "old_text": "old",
                "new_text": "new"
            }))
            .await;

        assert!(matches!(result, ToolResult::Error(_)));
    }
}
