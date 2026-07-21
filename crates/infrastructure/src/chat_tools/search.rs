use async_trait::async_trait;
use globset::{Glob, GlobSet, GlobSetBuilder};
use kxai_core::tool::{Tool, ToolDef, ToolResult};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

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

        match visit_repository(root, root, &self.ignore_set, |rel, is_dir| {
            if results.len() >= max_results {
                return false;
            }
            if !is_dir && globset.is_match(rel) {
                results.push(root.join(rel).to_string_lossy().to_string());
            }
            results.len() < max_results
        }) {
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

pub fn visit_repository(
    root: &Path,
    start: &Path,
    ignore_set: &Option<GlobSet>,
    mut visitor: impl FnMut(&Path, bool) -> bool,
) -> Result<(), String> {
    let canonical_root = std::fs::canonicalize(root)
        .map_err(|error| format!("canonicalize repository root: {error}"))?;
    let canonical_start = std::fs::canonicalize(start)
        .map_err(|error| format!("canonicalize repository path: {error}"))?;
    if !canonical_start.starts_with(&canonical_root) {
        return Err("repository path escaped its root".into());
    }
    let mut visited = HashSet::from([canonical_start.clone()]);
    visit_dir(
        &canonical_start,
        &canonical_root,
        &canonical_root,
        ignore_set,
        &mut visited,
        &mut visitor,
    )?;
    Ok(())
}

fn visit_dir(
    dir: &Path,
    root: &Path,
    canonical_root: &Path,
    ignore_set: &Option<GlobSet>,
    visited: &mut HashSet<PathBuf>,
    visitor: &mut impl FnMut(&Path, bool) -> bool,
) -> Result<bool, String> {
    let mut entries = std::fs::read_dir(dir)
        .map_err(|error| format!("read_dir {}: {error}", dir.display()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("directory entry error: {error}"))?;
    entries.sort_by_key(std::fs::DirEntry::file_name);

    for entry in entries {
        let path = entry.path();
        let rel = path.strip_prefix(root).unwrap_or(&path);
        if is_ignored(rel, ignore_set) {
            continue;
        }

        let canonical = match std::fs::canonicalize(&path) {
            Ok(path) if path.starts_with(canonical_root) => path,
            _ => continue,
        };
        let metadata = match std::fs::metadata(&path) {
            Ok(metadata) => metadata,
            Err(_) => continue,
        };
        let is_dir = metadata.is_dir();
        if !visitor(rel, is_dir) {
            return Ok(false);
        }
        if is_dir
            && visited.insert(canonical)
            && !visit_dir(&path, root, canonical_root, ignore_set, visited, visitor)?
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn is_ignored(rel: &Path, ignore_set: &Option<GlobSet>) -> bool {
    if rel.starts_with(".git")
        || rel.starts_with(Path::new(".kxai/store"))
        || rel.starts_with(Path::new(".kxai/session"))
    {
        return true;
    }
    ignore_set
        .as_ref()
        .is_some_and(|set| set.is_match(rel) || set.is_match(format!("{}/", rel.to_string_lossy())))
}
