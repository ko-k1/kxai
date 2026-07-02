use async_trait::async_trait;
use globset::{Glob, GlobSet, GlobSetBuilder};
use kxai_core::tool::{Tool, ToolDef, ToolResult};
use serde_json::{Value, json};
use std::path::Path;

pub struct SearchFiles {
    root_dir: String,
    ignore_set: Option<GlobSet>,
}

impl SearchFiles {
    pub fn new(root_dir: impl Into<String>) -> Self {
        Self {
            root_dir: root_dir.into(),
            ignore_set: None,
        }
    }

    pub fn with_ignore(root_dir: impl Into<String>, ignore_set: Option<GlobSet>) -> Self {
        Self {
            root_dir: root_dir.into(),
            ignore_set,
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

        match walk_dir(
            root,
            root,
            &globset,
            max_results,
            &mut results,
            &self.ignore_set,
        ) {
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
    root: &Path,
    globset: &GlobSet,
    max: usize,
    results: &mut Vec<String>,
    ignore_set: &Option<GlobSet>,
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
            if !is_ignored(&path, root, ignore_set) {
                walk_dir(&path, root, globset, max, results, ignore_set)?;
            }
        } else if !is_ignored(&path, root, ignore_set) {
            let rel = path.strip_prefix(root).unwrap_or(&path);
            if globset.is_match(rel) {
                results.push(path.to_string_lossy().to_string());
            }
        }
    }
    Ok(())
}

fn is_ignored(path: &Path, root: &Path, ignore_set: &Option<GlobSet>) -> bool {
    match ignore_set {
        Some(set) => {
            let rel = path.strip_prefix(root).unwrap_or(path);
            set.is_match(rel)
        }
        None => false,
    }
}
