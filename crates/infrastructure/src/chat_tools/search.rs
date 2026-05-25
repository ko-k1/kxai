use async_trait::async_trait;
use globset::{Glob, GlobSet, GlobSetBuilder};
use kxai_core::tool::{Tool, ToolDef, ToolResult};
use serde_json::{Value, json};
use std::path::Path;

pub struct SearchFiles {
    root_dir: String,
}

impl SearchFiles {
    pub fn new(root_dir: impl Into<String>) -> Self {
        Self {
            root_dir: root_dir.into(),
        }
    }

    fn build_globset(pattern: &str) -> Result<GlobSet, String> {
        let mut builder = GlobSetBuilder::new();
        builder.add(Glob::new(pattern).map_err(|e| format!("invalid glob pattern: {e}"))?);
        builder
            .build()
            .map_err(|e| format!("glob build error: {e}"))
    }
}

#[async_trait]
impl Tool for SearchFiles {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "search_files".into(),
            description: "Search for files matching a glob pattern (e.g. '**/*.rs', 'src/**/*.toml'). Returns matching file paths.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "pattern": { "type": "string", "description": "Glob pattern to match" },
                    "max_results": { "type": "integer", "description": "Maximum results to return", "default": 50 }
                },
                "required": ["pattern"]
            }),
            is_destructive: false,
        }
    }

    async fn call(&self, args: Value) -> ToolResult {
        let pattern = match args.get("pattern").and_then(|v| v.as_str()) {
            Some(p) => p,
            None => return ToolResult::Error("missing 'pattern' argument".into()),
        };
        let max_results = args
            .get("max_results")
            .and_then(|v| v.as_u64())
            .unwrap_or(50) as usize;

        let globset = match Self::build_globset(pattern) {
            Ok(g) => g,
            Err(e) => return ToolResult::Error(e),
        };

        let root = Path::new(&self.root_dir);
        let mut results = Vec::new();

        match walk_dir(root, &globset, max_results, &mut results) {
            Ok(_) => {
                if results.is_empty() {
                    ToolResult::Text("No matching files found.".into())
                } else {
                    ToolResult::Text(results.join("\n"))
                }
            }
            Err(e) => ToolResult::Error(format!("search failed: {e}")),
        }
    }
}

fn walk_dir(
    dir: &Path,
    globset: &GlobSet,
    max: usize,
    results: &mut Vec<String>,
) -> Result<(), String> {
    if results.len() >= max {
        return Ok(());
    }
    let entries = std::fs::read_dir(dir).map_err(|e| format!("read_dir error: {e}"))?;
    for entry in entries {
        if results.len() >= max {
            break;
        }
        let entry = entry.map_err(|e| format!("entry error: {e}"))?;
        let path = entry.path();
        if path.is_dir() {
            walk_dir(&path, globset, max, results)?;
        } else if globset.is_match(&path) {
            results.push(path.to_string_lossy().to_string());
        }
    }
    Ok(())
}
