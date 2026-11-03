//! Capability-aware repository text-search tool adapter.

use async_trait::async_trait;
use globset::{Glob, GlobSet};
use koteli_core::tool::{Tool, ToolConcurrency, ToolDef, ToolResult};
use regex::Regex;
use serde_json::{Value, json};
use std::path::Path;

use super::search::visit_repository;
use crate::project_path::{ProjectPathError, ProjectPathResolver};

const MAX_GREP_FILE_BYTES: u64 = 1024 * 1024;

pub struct GrepCode {
    resolver: Result<ProjectPathResolver, ProjectPathError>,
    ignore_set: Option<GlobSet>,
}

impl GrepCode {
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
}

#[async_trait]
impl Tool for GrepCode {
    fn concurrency(&self) -> ToolConcurrency {
        ToolConcurrency::Shared
    }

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
        let matcher = match path_filter {
            Some(filter) => match Glob::new(filter) {
                Ok(glob) => Some(glob.compile_matcher()),
                Err(e) => return ToolResult::Error(format!("invalid path_glob: {e}")),
            },
            None => None,
        };

        let re = match Regex::new(pattern_str) {
            Ok(r) => r,
            Err(e) => return ToolResult::Error(format!("invalid regex pattern: {e}")),
        };

        let resolver = match &self.resolver {
            Ok(resolver) => resolver,
            Err(error) => return ToolResult::Error(error.to_string()),
        };
        let mut files = Vec::new();
        match visit_repository(
            resolver,
            Path::new("."),
            &self.ignore_set,
            |relative, is_dir| {
                if !is_dir && files.len() < 10_000 {
                    files.push(relative.to_path_buf());
                }
                files.len() < 10_000
            },
        ) {
            Ok(_) => {
                let mut results = Vec::new();
                let mut skipped = Vec::new();
                let mut files_scanned = 0;
                for relative in files {
                    if results.len() >= max_results {
                        break;
                    }
                    let extension = relative
                        .extension()
                        .and_then(|value| value.to_str())
                        .unwrap_or("");
                    if let Some(matcher) = &matcher
                        && !matcher.is_match(&relative)
                    {
                        continue;
                    }
                    if is_binary_ext(extension) {
                        continue;
                    }
                    let path = match resolver.resolve_file(&relative) {
                        Ok(path) => path,
                        Err(_) => continue,
                    };
                    if resolver
                        .enforce_file_size(&path, MAX_GREP_FILE_BYTES)
                        .is_err()
                    {
                        skipped.push(format!(
                            "{} (exceeds {}-byte limit)",
                            relative.display(),
                            MAX_GREP_FILE_BYTES
                        ));
                        continue;
                    }
                    let content = match std::fs::read_to_string(&path) {
                        Ok(content) => content,
                        Err(e) => {
                            skipped.push(format!("{} ({})", relative.display(), e));
                            continue;
                        }
                    };
                    files_scanned += 1;
                    for (index, line) in content.lines().enumerate() {
                        if results.len() >= max_results {
                            break;
                        }
                        if re.is_match(line) {
                            results.push(format!(
                                "{}:{}: {}",
                                relative.display(),
                                index + 1,
                                line.trim()
                            ));
                        }
                    }
                }
                let mut output = if results.is_empty() {
                    format!("No matches found across {} files.", files_scanned)
                } else {
                    format!(
                        "{} matches across {} files:\n{}",
                        results.len(),
                        files_scanned,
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
            Err(e) => ToolResult::Error(format!("grep failed: {e}")),
        }
    }
}

fn is_binary_ext(ext: &str) -> bool {
    matches!(
        ext,
        "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "bmp"
            | "ico"
            | "svg"
            | "woff"
            | "woff2"
            | "ttf"
            | "eot"
            | "mp3"
            | "mp4"
            | "wav"
            | "ogg"
            | "pyc"
            | "class"
            | "o"
            | "so"
            | "dll"
            | "exe"
            | "zip"
            | "tar"
            | "gz"
            | "bz2"
            | "7z"
            | "rar"
    )
}
