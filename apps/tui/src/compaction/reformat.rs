use std::sync::LazyLock;

use regex::Regex;

static THINKING_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"</?(?:antThinking|thinking|reasoning|scratchpad|inner_monologue)[^>]*>").unwrap()
});
static ANSI_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\x1B(?:[@-Z\\-_]|\[[0-?]*[ -/]*[@-~])").unwrap());
static TIMESTAMP_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:?\d{2})?").unwrap()
});
static PID_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\bpid[=: ]\d+|\[PID:\d+\]|\(\d+\)").unwrap());
static ELAPSED_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b\d+\.\d+ms\b|\b\d+ms\b").unwrap());
static URL_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"https?://[^\s'\"<>]{100,}"#).unwrap());
static BASE64_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"data:[^;]+;base64,[A-Za-z0-9+/=]{50,}").unwrap());

pub fn strip_thinking_blocks(content: &str) -> String {
    THINKING_RE.replace_all(content, "").to_string()
}

pub fn strip_ansi(content: &str) -> String {
    ANSI_RE.replace_all(content, "").to_string()
}

pub fn normalize_whitespace(content: &str) -> String {
    let mut result = content.replace("\x0d\n", "\n");
    let re = Regex::new(r"\n{3,}").unwrap();
    result = re.replace_all(&result, "\n\n").to_string();
    result = result.trim_end().to_string();
    result = result.replace('\t', "  ");
    result
}

pub fn normalize_log_noise(content: &str) -> String {
    let s = TIMESTAMP_RE.replace_all(content, "[TIMESTAMP]");
    let s = PID_RE.replace_all(&s, "[PID]");
    let s = ELAPSED_RE.replace_all(&s, "[Xms]");
    s.to_string()
}

pub fn shorten_urls(content: &str) -> String {
    URL_RE.replace_all(content, "[URL]").to_string()
}

pub fn strip_base64(content: &str) -> String {
    BASE64_RE.replace_all(content, "data:[BASE64]").to_string()
}

pub fn shorten_paths(content: &str, project_root: &str) -> String {
    if project_root.is_empty() {
        return content.to_string();
    }
    let root_normalized = project_root.replace('\\', "/");
    content.replace(&root_normalized, ".")
}

pub fn minimize_table_whitespace(content: &str) -> String {
    let mut result = String::new();
    for line in content.lines() {
        if line.contains('|') && line.contains("---") {
            result.push_str(line);
            result.push('\n');
            continue;
        }
        let trimmed = line
            .split('|')
            .map(|s| s.trim())
            .collect::<Vec<_>>()
            .join("|");
        if trimmed != line {
            result.push_str(&trimmed);
        } else {
            result.push_str(line);
        }
        result.push('\n');
    }
    result
}

pub fn clean_json_values(content: &str) -> String {
    let mut in_json = false;
    let mut depth = 0i32;
    let mut result = String::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('{') || trimmed.starts_with('[') {
            in_json = true;
        }
        if in_json {
            depth += trimmed.matches('{').count() as i32;
            depth += trimmed.matches('[').count() as i32;
            depth -= trimmed.matches('}').count() as i32;
            depth -= trimmed.matches(']').count() as i32;

            let cleaned = remove_null_empty(trimmed);
            result.push_str(&cleaned);
            result.push('\n');

            if depth <= 0 {
                in_json = false;
                depth = 0;
            }
        } else {
            result.push_str(line);
            result.push('\n');
        }
    }
    result
}

fn remove_null_empty(line: &str) -> String {
    let re = Regex::new(r#""[^"]*"\s*:\s*(null|""|\[\s*\]|false)"#).unwrap();
    let mut result = line.to_string();
    loop {
        let new = re.replace_all(&result, "").to_string();
        if new == result {
            break;
        }
        result = new;
    }
    result
}

pub fn group_by_directory(content: &str) -> String {
    let mut lines: Vec<&str> = content.lines().collect();
    if lines.len() < 10 {
        return content.to_string();
    }

    let mut dirs: std::collections::HashMap<String, Vec<&str>> = std::collections::HashMap::new();
    let mut non_path = Vec::new();

    for line in &lines {
        let trimmed = line.trim();
        if let Some(idx) = trimmed.rfind('/') {
            let dir = trimmed[..idx].to_string();
            dirs.entry(dir).or_default().push(line);
        } else {
            non_path.push(*line);
        }
    }

    let mut result = String::new();
    for line in non_path {
        result.push_str(line);
        result.push('\n');
    }
    for (dir, entries) in &dirs {
        if entries.len() >= 3 {
            result.push_str(&format!("─── {} ({}) ───\n", dir, entries.len()));
            for e in entries.iter().take(5) {
                result.push_str(e.trim_start());
                result.push('\n');
            }
            if entries.len() > 5 {
                result.push_str(&format!("... and {} more files\n", entries.len() - 5));
            }
        } else {
            for e in entries {
                result.push_str(e);
                result.push('\n');
            }
        }
    }
    result
}

const KEY_ALIASES: &[(&str, &str)] = &[
    ("description", "desc"),
    ("identifier", "id"),
    ("attributes", "attrs"),
    ("properties", "props"),
    ("configuration", "config"),
    ("environment", "env"),
    ("arguments", "args"),
    ("parameters", "params"),
    ("implementation", "impl"),
    ("additional", "addl"),
    ("information", "info"),
    ("response", "resp"),
    ("request", "req"),
    ("reference", "ref"),
    ("message", "msg"),
    ("content", "ctnt"),
    ("filename", "file"),
    ("directory", "dir"),
    ("application", "app"),
    ("authentication", "auth"),
    ("authorization", "authz"),
];

pub fn alias_json_keys(content: &str) -> String {
    let mut legend = String::from("<!--K:");
    let mut has_alias = false;
    let mut result = content.to_string();

    for (long, short) in KEY_ALIASES {
        let pattern = format!("\"{long}\"");
        let replacement = format!("\"{short}\"");
        if result.contains(&pattern) {
            if has_alias {
                legend.push(',');
            }
            legend.push_str(&format!("{short}={long}"));
            result = result.replace(&pattern, &replacement);
            has_alias = true;
        }
    }

    if has_alias {
        legend.push_str("-->\n");
        result = legend + &result;
    }
    result
}

pub fn toon_convert(content: &str) -> String {
    let trimmed = content.trim();
    if !trimmed.starts_with('[') || !trimmed.ends_with(']') {
        return content.to_string();
    }

    let items: Vec<serde_json::Value> = match serde_json::from_str(trimmed) {
        Ok(serde_json::Value::Array(arr)) => arr,
        _ => return content.to_string(),
    };

    if items.is_empty() || items.len() > 200 {
        return content.to_string();
    }

    let all_objects: Vec<&serde_json::Value> = items.iter().filter(|v| v.is_object()).collect();
    if all_objects.len() < 2 {
        return content.to_string();
    }

    let keys: Vec<&String> = all_objects[0].as_object().unwrap().keys().collect();
    if keys.len() > 15 || keys.is_empty() {
        return content.to_string();
    }

    let mut result = String::new();
    result.push_str(&format!(
        "|{}|\n",
        keys.iter()
            .map(|k| alias_key(k))
            .collect::<Vec<_>>()
            .join("|")
    ));
    result.push_str(&format!(
        "|{}|\n",
        keys.iter().map(|_| "---").collect::<Vec<_>>().join("|")
    ));

    for obj in all_objects.iter().take(50) {
        let row: Vec<String> = keys
            .iter()
            .map(|k| {
                obj.get(*k)
                    .map(|v| match v {
                        serde_json::Value::String(s) => s.chars().take(40).collect(),
                        other => other.to_string(),
                    })
                    .unwrap_or_default()
            })
            .collect();
        result.push_str(&format!("|{}|\n", row.join("|")));
    }

    if all_objects.len() > 50 {
        result.push_str(&format!("... {} more rows\n", all_objects.len() - 50));
    }

    result
}

fn alias_key(key: &str) -> String {
    for (long, short) in KEY_ALIASES {
        if key == *long {
            return short.to_string();
        }
    }
    key.to_string()
}
