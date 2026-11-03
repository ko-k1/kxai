//! Bounded repository file-discovery support.

use async_trait::async_trait;
use globset::{Glob, GlobSet, GlobSetBuilder};
use koteli_core::repository::is_reserved_repository_path;
use koteli_core::tool::{Tool, ToolConcurrency, ToolDef, ToolResult};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::project_path::{ProjectPathError, ProjectPathResolver};

pub struct SearchFiles {
    resolver: Result<ProjectPathResolver, ProjectPathError>,
    ignore_set: Option<GlobSet>,
}

impl SearchFiles {
    pub fn new(root_dir: impl AsRef<Path>) -> Self {
        Self {
            resolver: ProjectPathResolver::new(root_dir),
            ignore_set: None,
        }
    }

    pub fn with_ignore(root_dir: impl AsRef<Path>, ignore_set: Option<GlobSet>) -> Self {
        Self {
            resolver: ProjectPathResolver::new(root_dir),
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
    fn concurrency(&self) -> ToolConcurrency {
        ToolConcurrency::Shared
    }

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

        let resolver = match &self.resolver {
            Ok(resolver) => resolver,
            Err(error) => return ToolResult::Error(error.to_string()),
        };
        let mut results = Vec::new();

        match visit_repository(resolver, Path::new("."), &self.ignore_set, |rel, is_dir| {
            if results.len() >= max_results {
                return false;
            }
            if !is_dir && globset.is_match(rel) {
                results.push(rel.to_string_lossy().to_string());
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
    resolver: &ProjectPathResolver,
    start: &Path,
    ignore_set: &Option<GlobSet>,
    mut visitor: impl FnMut(&Path, bool) -> bool,
) -> Result<(), String> {
    let start = resolver
        .resolve_directory(start)
        .map_err(|error| error.to_string())?;
    let mut visited = HashSet::from([start.clone()]);
    visit_dir(&start, resolver, ignore_set, &mut visited, &mut visitor)?;
    Ok(())
}

fn visit_dir(
    dir: &Path,
    resolver: &ProjectPathResolver,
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
        let discovered = entry.path();
        let rel = discovered
            .strip_prefix(resolver.root())
            .map_err(|_| "repository entry escaped its root".to_string())?;
        if is_ignored(rel, ignore_set) {
            continue;
        }

        let path = match resolver.resolve_without_links(rel) {
            Ok(path) => path,
            _ => continue,
        };
        let metadata = match std::fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(_) => continue,
        };
        let is_dir = metadata.is_dir();
        if !visitor(rel, is_dir) {
            return Ok(false);
        }
        if is_dir
            && visited.insert(path.clone())
            && !visit_dir(&path, resolver, ignore_set, visited, visitor)?
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn is_ignored(rel: &Path, ignore_set: &Option<GlobSet>) -> bool {
    if rel.starts_with(".git")
        || is_reserved_repository_path(rel)
        || rel.starts_with(Path::new(".koteli/session"))
    {
        return true;
    }
    ignore_set
        .as_ref()
        .is_some_and(|set| set.is_match(rel) || set.is_match(format!("{}/", rel.to_string_lossy())))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use koteli_core::tool::{Tool, ToolResult};

    use super::{SearchFiles, visit_repository};
    use crate::project_path::ProjectPathResolver;

    #[test]
    fn traversal_start_must_be_project_relative() {
        let root = tempfile::tempdir().unwrap();
        let resolver = ProjectPathResolver::new(root.path()).unwrap();

        let result = visit_repository(&resolver, Path::new(".."), &None, |_, _| true);

        assert!(result.is_err());
    }

    #[tokio::test]
    async fn search_returns_project_relative_paths() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("src")).unwrap();
        std::fs::write(root.path().join("src/lib.rs"), b"pub fn value() {}").unwrap();
        let tool = SearchFiles::new(root.path());

        let result = tool.call(serde_json::json!({ "pattern": "**/*.rs" })).await;

        let ToolResult::Text(output) = result else {
            panic!("search did not return text");
        };
        assert!(
            output
                .lines()
                .any(|line| line.replace('\\', "/") == "src/lib.rs")
        );
        assert!(!output.contains(root.path().to_string_lossy().as_ref()));
    }
}
