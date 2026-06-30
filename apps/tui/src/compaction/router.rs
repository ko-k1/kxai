use std::collections::HashMap;

use regex::Regex;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ContentType {
    Code,
    Json,
    Diff,
    Log,
    Markdown,
    Csv,
    Xml,
    Yaml,
    Html,
    Sql,
    Shell,
    Config,
    Text,
    Binary,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Language {
    TypeScript,
    JavaScript,
    Python,
    Rust,
    Go,
    Java,
    C,
    Cpp,
    Ruby,
    Swift,
    Kotlin,
    Scala,
    Php,
    CSharp,
    Unknown,
}

#[derive(Debug, Clone)]
pub struct ContentAnalysis {
    pub content_type: ContentType,
    pub language: Language,
    pub size: usize,
    pub lines: usize,
    pub is_structured: bool,
    pub has_errors: bool,
    pub is_repetitive: bool,
    pub compression_candidates: Vec<String>,
}

struct TypePattern {
    type_: ContentType,
    pattern: &'static str,
    weight: u32,
}

const TYPE_PATTERNS: &[TypePattern] = &[
    TypePattern {
        type_: ContentType::Diff,
        pattern: r"^diff --git",
        weight: 3,
    },
    TypePattern {
        type_: ContentType::Log,
        pattern: r"^\d{4}-\d{2}-\d{2}",
        weight: 2,
    },
    TypePattern {
        type_: ContentType::Log,
        pattern: r"^(?:\[INFO\]|\[WARN\]|\[ERROR\]|\[DEBUG\])",
        weight: 2,
    },
    TypePattern {
        type_: ContentType::Json,
        pattern: r"^\s*[\{\[]",
        weight: 3,
    },
    TypePattern {
        type_: ContentType::Csv,
        pattern: r"^[^,\n]+,[^,\n]+(,[^,\n]+)*\n",
        weight: 2,
    },
    TypePattern {
        type_: ContentType::Xml,
        pattern: r"^\s*<\?xml",
        weight: 3,
    },
    TypePattern {
        type_: ContentType::Yaml,
        pattern: r"^[\s-]*\w+:\s",
        weight: 2,
    },
    TypePattern {
        type_: ContentType::Html,
        pattern: r"^\s*<!DOCTYPE|^\s*<html",
        weight: 3,
    },
    TypePattern {
        type_: ContentType::Sql,
        pattern: r"^(SELECT|INSERT|UPDATE|DELETE|CREATE|ALTER|DROP)\s",
        weight: 3,
    },
    TypePattern {
        type_: ContentType::Markdown,
        pattern: r"^#{1,6}\s|^[-*]\s|^\d+\.\s",
        weight: 2,
    },
    TypePattern {
        type_: ContentType::Shell,
        pattern: r"^\$ |^#!/",
        weight: 3,
    },
];

const EXT_TO_TYPE: &[(&str, ContentType)] = &[
    ("json", ContentType::Json),
    ("jsonl", ContentType::Json),
    ("yaml", ContentType::Yaml),
    ("yml", ContentType::Yaml),
    ("xml", ContentType::Xml),
    ("html", ContentType::Html),
    ("htm", ContentType::Html),
    ("csv", ContentType::Csv),
    ("sql", ContentType::Sql),
    ("md", ContentType::Markdown),
    ("mdx", ContentType::Markdown),
    ("diff", ContentType::Diff),
    ("patch", ContentType::Diff),
    ("log", ContentType::Log),
    ("sh", ContentType::Shell),
    ("bash", ContentType::Shell),
    ("zsh", ContentType::Shell),
    ("toml", ContentType::Config),
    ("ini", ContentType::Config),
    ("cfg", ContentType::Config),
    ("conf", ContentType::Config),
];

const EXT_TO_LANG: &[(&str, Language)] = &[
    ("ts", Language::TypeScript),
    ("tsx", Language::TypeScript),
    ("js", Language::JavaScript),
    ("jsx", Language::JavaScript),
    ("py", Language::Python),
    ("rb", Language::Ruby),
    ("rs", Language::Rust),
    ("go", Language::Go),
    ("java", Language::Java),
    ("c", Language::C),
    ("cpp", Language::Cpp),
    ("h", Language::C),
    ("hpp", Language::Cpp),
    ("swift", Language::Swift),
    ("kt", Language::Kotlin),
    ("scala", Language::Scala),
    ("php", Language::Php),
    ("cs", Language::CSharp),
];

const LANG_PATTERNS: &[(&str, &str)] = &[
    (
        "typescript",
        r#"(?:import|export)\s+.*from\s+['"]|:\s*(string|number|boolean|any|void|never)\b"#,
    ),
    (
        "javascript",
        r"const\s+\w+\s*=\s*(?:require|function|=>)|module\.exports",
    ),
    (
        "python",
        r"def\s+\w+|import\s+\w+|from\s+\w+\s+import|class\s+\w+:",
    ),
    (
        "rust",
        r"fn\s+\w+|let\s+mut\s+\w+|pub\s+(?:fn|struct|enum)|impl\s+\w+",
    ),
    ("go", r"func\s+\w+|package\s+\w+|import\s+\("),
    (
        "java",
        r"public\s+class|private\s+void|import\s+java\.|package\s+\w+;",
    ),
    ("c", r#"#include\s+[<"]|int\s+main\s*\(|void\s+\w+\s*\("#),
    (
        "cpp",
        r#"#include\s+[<"]|std::|using\s+namespace|class\s+\w+"#,
    ),
    (
        "ruby",
        r#"def\s+\w+|require\s+['"]|class\s+\w+|module\s+\w+"#,
    ),
    (
        "swift",
        r"import\s+\w+|func\s+\w+|let\s+\w+|var\s+\w+|class\s+\w+",
    ),
    (
        "kotlin",
        r"fun\s+\w+|val\s+\w+|var\s+\w+|class\s+\w+|import\s+\w+",
    ),
    (
        "scala",
        r"def\s+\w+|val\s+\w+|var\s+\w+|object\s+\w+|trait\s+\w+",
    ),
    ("php", r"<\?php|function\s+\w+|class\s+\w+|\$\w+"),
    (
        "csharp",
        r"using\s+\w+|namespace\s+\w+|public\s+class|private\s+void",
    ),
];

fn lang_from_str(s: &str) -> Language {
    match s {
        "typescript" => Language::TypeScript,
        "javascript" => Language::JavaScript,
        "python" => Language::Python,
        "rust" => Language::Rust,
        "go" => Language::Go,
        "java" => Language::Java,
        "c" => Language::C,
        "cpp" => Language::Cpp,
        "ruby" => Language::Ruby,
        "swift" => Language::Swift,
        "kotlin" => Language::Kotlin,
        "scala" => Language::Scala,
        "php" => Language::Php,
        "csharp" => Language::CSharp,
        _ => Language::Unknown,
    }
}

fn detect_type(content: &str, file_path: Option<&str>) -> ContentType {
    let mut scores = HashMap::new();

    for tp in TYPE_PATTERNS {
        if let Ok(re) = Regex::new(tp.pattern) {
            if re.is_match(content) {
                *scores.entry(tp.type_).or_insert(0u32) += tp.weight;
            }
        }
    }

    if let Some(path) = file_path {
        let ext = path.rsplit('.').next().unwrap_or("").to_lowercase();
        for (e, ct) in EXT_TO_TYPE {
            if *e == ext {
                *scores.entry(*ct).or_insert(0) += 10;
            }
        }
    }

    scores
        .into_iter()
        .max_by_key(|(_, s)| *s)
        .map(|(t, _)| t)
        .unwrap_or(ContentType::Text)
}

pub fn analyze_content(content: &str, file_path: Option<&str>) -> ContentAnalysis {
    let lines: Vec<&str> = content.lines().collect();
    let size = content.len();
    let line_count = lines.len();

    let language = if let Some(path) = file_path {
        let ext = path.rsplit('.').next().unwrap_or("").to_lowercase();
        EXT_TO_LANG
            .iter()
            .find(|(e, _)| *e == ext)
            .map(|(_, l)| *l)
            .unwrap_or(Language::Unknown)
    } else {
        Language::Unknown
    };

    let mut content_type = detect_type(content, file_path);
    if content_type == ContentType::Text && language != Language::Unknown {
        content_type = ContentType::Code;
    }

    if content_type == ContentType::Text && language == Language::Unknown {
        for (_lang_str, pattern) in LANG_PATTERNS {
            if let Ok(re) = Regex::new(pattern) {
                if re.is_match(content) {
                    content_type = ContentType::Code;
                    break;
                }
            }
        }
    }

    let is_structured = matches!(
        content_type,
        ContentType::Json | ContentType::Xml | ContentType::Yaml | ContentType::Csv
    );
    let has_errors = content.contains("error")
        || content.contains("fail")
        || content.contains("panic")
        || content.contains("fatal")
        || content.contains("exception")
        || content.contains("unauthorized");
    let is_repetitive = detect_repetitive(&lines);

    let compression_candidates = determine_candidates(content_type, is_repetitive);

    ContentAnalysis {
        content_type,
        language,
        size,
        lines: line_count,
        is_structured,
        has_errors,
        is_repetitive,
        compression_candidates,
    }
}

fn detect_repetitive(lines: &[&str]) -> bool {
    if lines.len() < 10 {
        return false;
    }
    let unique: std::collections::HashSet<&str> = lines.iter().map(|l| l.trim()).collect();
    (unique.len() as f64) / (lines.len() as f64) < 0.5
}

fn determine_candidates(content_type: ContentType, is_repetitive: bool) -> Vec<String> {
    let mut candidates = vec!["secrets".into(), "whitespace".into()];

    match content_type {
        ContentType::Code => candidates.push("skeleton".into()),
        ContentType::Json => {
            candidates.push("json-sample".into());
            candidates.push("key-alias".into());
            candidates.push("smart-crusher".into());
        }
        ContentType::Diff => candidates.push("diff-fold".into()),
        ContentType::Log => candidates.push("log-fold".into()),
        ContentType::Shell => candidates.push("skeleton".into()),
        _ => {}
    }

    if is_repetitive {
        candidates.push("dedup".into());
    }

    candidates
}

pub fn get_compression_pipeline(analysis: &ContentAnalysis) -> &[String] {
    &analysis.compression_candidates
}
