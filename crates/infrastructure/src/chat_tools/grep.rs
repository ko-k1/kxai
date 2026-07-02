use async_trait::async_trait;
use globset::GlobSet;
use kxai_core::tool::{Tool, ToolDef, ToolResult};
use regex::Regex;
use serde_json::{Value, json};
use std::path::Path;

pub struct GrepCode {
    root_dir: String,
    ignore_set: Option<GlobSet>,
}

impl GrepCode {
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
}

#[async_trait]
impl Tool for GrepCode {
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

        let re = match Regex::new(pattern_str) {
            Ok(r) => r,
            Err(e) => return ToolResult::Error(format!("invalid regex pattern: {e}")),
        };

        let root = Path::new(&self.root_dir);
        let mut results = Vec::new();

        let search = GrepSearch {
            root,
            re: &re,
            path_filter,
            max: max_results,
            ignore_set: &self.ignore_set,
        };

        match grep_dir(root, &search, &mut results, 0) {
            Ok(_) => {
                if results.is_empty() {
                    ToolResult::Text("No matches found.".into())
                } else {
                    ToolResult::Text(results.join("\n"))
                }
            }
            Err(e) => ToolResult::Error(format!("grep failed: {e}")),
        }
    }
}

struct GrepSearch<'a> {
    root: &'a Path,
    re: &'a Regex,
    path_filter: Option<&'a str>,
    max: usize,
    ignore_set: &'a Option<globset::GlobSet>,
}

fn grep_dir(
    dir: &Path,
    search: &GrepSearch<'_>,
    results: &mut Vec<String>,
    depth: usize,
) -> Result<(), String> {
    if results.len() >= search.max || depth > 50 {
        return Ok(());
    }
    let entries = std::fs::read_dir(dir).map_err(|e| format!("read_dir error: {e}"))?;
    for entry in entries {
        if results.len() >= search.max {
            break;
        }
        let entry = entry.map_err(|e| format!("entry error: {e}"))?;
        let path = entry.path();
        if path.is_dir() {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !name.starts_with('.')
                && name != "target"
                && name != "node_modules"
                && !is_ignored(&path, search.root, search.ignore_set)
            {
                grep_dir(&path, search, results, depth + 1)?;
            }
        } else if !is_ignored(&path, search.root, search.ignore_set) {
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
            if let Some(filter) = search.path_filter {
                let filter_ext = filter.trim_start_matches("*.");
                if ext != filter_ext {
                    continue;
                }
            }
            if is_binary_ext(ext) {
                continue;
            }
            let content = match std::fs::read_to_string(&path) {
                Ok(c) => c,
                Err(_) => continue,
            };
            for (i, line) in content.lines().enumerate() {
                if results.len() >= search.max {
                    break;
                }
                if search.re.is_match(line) {
                    let rel = path.to_string_lossy();
                    results.push(format!("{}:{}: {}", rel, i + 1, line.trim()));
                }
            }
        }
    }
    Ok(())
}

fn is_ignored(path: &Path, root: &Path, ignore_set: &Option<globset::GlobSet>) -> bool {
    match ignore_set {
        Some(set) => {
            let rel = path.strip_prefix(root).unwrap_or(path);
            set.is_match(rel)
        }
        None => false,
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
