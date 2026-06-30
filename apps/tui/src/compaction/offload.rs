use regex::Regex;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CommandFamily {
    Git,
    Npm,
    Cargo,
    Docker,
    Pip,
    Make,
    Test,
    Fs,
    Grep,
    Generic,
}

impl CommandFamily {
    pub fn name(&self) -> &'static str {
        match self {
            CommandFamily::Git => "git",
            CommandFamily::Npm => "npm",
            CommandFamily::Cargo => "cargo",
            CommandFamily::Docker => "docker",
            CommandFamily::Pip => "pip",
            CommandFamily::Make => "make",
            CommandFamily::Test => "test",
            CommandFamily::Fs => "fs",
            CommandFamily::Grep => "grep",
            CommandFamily::Generic => "generic",
        }
    }
}

pub fn detect_family(command: &str) -> CommandFamily {
    let trimmed = command.trim();
    let first_token = trimmed.split_whitespace().next().unwrap_or("");

    match first_token {
        "git" => CommandFamily::Git,
        "npm" | "yarn" | "bun" | "pnpm" => CommandFamily::Npm,
        "cargo" | "rustc" | "rustup" => CommandFamily::Cargo,
        "docker" => CommandFamily::Docker,
        "pip" | "pipx" | "pip3" => CommandFamily::Pip,
        "make" | "cmake" => CommandFamily::Make,
        "pytest" | "jest" | "mocha" | "vitest" | "go" if trimmed.contains("test") => {
            CommandFamily::Test
        }
        "grep" | "rg" | "ag" | "ack" => CommandFamily::Grep,
        "ls" | "find" | "tree" | "cat" | "head" | "tail" | "wc" | "sort" | "uniq" | "du" | "df" => {
            CommandFamily::Fs
        }
        _ => {
            if trimmed.contains("npx ")
                || trimmed.contains("poetry run ")
                || trimmed.contains("uv run ")
            {
                return detect_family(
                    trimmed
                        .split_once(' ')
                        .map(|(_, rest)| rest)
                        .unwrap_or(trimmed),
                );
            }
            CommandFamily::Generic
        }
    }
}

pub fn filter_by_family(content: &str, family: CommandFamily) -> String {
    match family {
        CommandFamily::Git => filter_git(content),
        CommandFamily::Npm => filter_npm(content),
        CommandFamily::Cargo => filter_cargo(content),
        CommandFamily::Docker => filter_docker(content),
        CommandFamily::Pip => filter_pip(content),
        CommandFamily::Make => filter_make(content),
        CommandFamily::Test => filter_test(content),
        CommandFamily::Fs => filter_fs(content),
        CommandFamily::Grep => filter_grep(content),
        CommandFamily::Generic => filter_generic(content),
    }
}

fn filter_git(content: &str) -> String {
    let has_error = content.contains("fatal:") || content.contains("error:");
    if has_error {
        return content.to_string();
    }

    let first_200 = content.chars().take(200).collect::<String>();
    if first_200.contains("git status") || first_200.contains("--short") {
        let mut changed = Vec::new();
        let mut untracked = Vec::new();
        for line in content.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            if line.starts_with("??") || line.starts_with("? ") {
                untracked.push(
                    line.trim_start_matches("??")
                        .trim_start_matches("? ")
                        .trim(),
                );
            } else if line.len() >= 2 && !line.starts_with('#') {
                changed.push(line);
            }
        }
        let mut result = String::new();
        if !changed.is_empty() {
            result.push_str(&format!("Changed ({}):\n", changed.len()));
            for c in changed.iter().take(30) {
                result.push_str(&format!("  {c}\n"));
            }
            if changed.len() > 30 {
                result.push_str(&format!("  ... {} more\n", changed.len() - 30));
            }
        }
        if !untracked.is_empty() {
            if untracked.len() > 20 {
                result.push_str(&format!("Untracked: {} files\n", untracked.len()));
            } else {
                result.push_str("Untracked:\n");
                for u in &untracked {
                    result.push_str(&format!("  {u}\n"));
                }
            }
        }
        return if result.is_empty() {
            content.to_string()
        } else {
            result
        };
    }

    if content.contains("diff --git") {
        let mut lines = Vec::new();
        let mut in_hunk = false;
        for line in content.lines() {
            if line.starts_with("diff --git")
                || line.starts_with("index ")
                || line.starts_with("--- ")
                || line.starts_with("+++ ")
            {
                lines.push(line);
                in_hunk = false;
            } else if line.starts_with("@@ ") {
                lines.push(line);
                in_hunk = true;
            } else if in_hunk {
                if line.len() < 120 {
                    lines.push(line);
                } else {
                    lines.push(&line[..120]);
                }
            }
        }
        return lines.join("\n");
    }

    let first_500 = content.chars().take(500).collect::<String>();
    if first_500.contains("git log") {
        let mut count = 0;
        let lines: Vec<&str> = content
            .lines()
            .filter(|l| {
                if count >= 30 {
                    return false;
                }
                if l.starts_with("commit ") || l.starts_with("Author:") || l.starts_with("Date:") {
                    return false;
                }
                count += 1;
                true
            })
            .collect();
        return lines.join("\n");
    }

    content.to_string()
}

fn filter_npm(content: &str) -> String {
    let lines: Vec<&str> = content.lines().collect();
    let mut result = String::new();
    let mut warnings = Vec::new();
    let mut errors = Vec::new();
    let mut adding = false;

    for line in &lines {
        if line.contains("added") || line.contains("removed") || line.contains("changed") {
            result.push_str(line);
            result.push('\n');
            adding = false;
        } else if line.contains("warning") || line.contains("WARN") {
            warnings.push(*line);
        } else if line.contains("error") || line.contains("ERR!") {
            errors.push(*line);
        }
    }

    if !warnings.is_empty() {
        result.push_str(&format!("Warnings ({}):\n", warnings.len()));
        for w in warnings.iter().take(5) {
            result.push_str(w);
            result.push('\n');
        }
        if warnings.len() > 5 {
            result.push_str(&format!("  ... {} more warnings\n", warnings.len() - 5));
        }
    }

    if !errors.is_empty() {
        result.push_str(&format!("Errors ({}):\n", errors.len()));
        for e in errors.iter().take(10) {
            result.push_str(e);
            result.push('\n');
        }
    }

    if result.is_empty() {
        content.to_string()
    } else {
        result
    }
}

fn filter_cargo(content: &str) -> String {
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    let mut capturing = false;
    let mut capture_buf = String::new();
    let mut capture_type = "";

    for line in content.lines() {
        if line.contains("error[") || line.starts_with("error:") {
            if capturing {
                flush_capture(&mut errors, &mut warnings, &mut capture_buf, capture_type);
            }
            capturing = true;
            capture_type = "error";
            capture_buf.clear();
            capture_buf.push_str(line);
            capture_buf.push('\n');
        } else if line.contains("warning[") || line.starts_with("warning:") {
            if capturing {
                flush_capture(&mut errors, &mut warnings, &mut capture_buf, capture_type);
            }
            capturing = true;
            capture_type = "warning";
            capture_buf.clear();
            capture_buf.push_str(line);
            capture_buf.push('\n');
        } else if capturing {
            if line.trim().is_empty() {
                flush_capture(&mut errors, &mut warnings, &mut capture_buf, capture_type);
                capturing = false;
            } else {
                capture_buf.push_str(line);
                capture_buf.push('\n');
            }
        }
    }
    if capturing {
        flush_capture(&mut errors, &mut warnings, &mut capture_buf, capture_type);
    }

    let mut result = String::new();
    if !errors.is_empty() {
        result.push_str(&format!("Errors ({}):\n", errors.len()));
        for e in errors.iter().take(5) {
            result.push_str("---\n");
            result.push_str(e);
        }
        if errors.len() > 5 {
            result.push_str(&format!("... {} more errors\n", errors.len() - 5));
        }
    }
    if !warnings.is_empty() {
        result.push_str(&format!("Warnings ({}):\n", warnings.len()));
        for w in warnings.iter().take(5) {
            result.push_str("---\n");
            result.push_str(w);
        }
        if warnings.len() > 5 {
            result.push_str(&format!("... {} more warnings\n", warnings.len() - 5));
        }
    }
    if result.is_empty() {
        // Build succeeded — summarize
        let lines: Vec<&str> = content
            .lines()
            .filter(|l| {
                l.contains("Compiling")
                    || l.contains("Finished")
                    || l.contains("error")
                    || l.contains("warning")
            })
            .collect();
        lines.join("\n")
    } else {
        result
    }
}

fn filter_docker(content: &str) -> String {
    let lines: Vec<&str> = content.lines().collect();
    if lines.is_empty() {
        return content.to_string();
    }

    let first_line = lines[0];
    if first_line.contains("CONTAINER ID")
        || first_line.contains("IMAGE") && first_line.contains("STATUS")
    {
        let header = lines[0];
        let mut result = String::new();
        result.push_str(header);
        result.push('\n');
        let re = Regex::new(r"\S+\s+\S+\s+\S+\s+\S+\s+(\S+(?:\s+\S+)*)\s+\S+").unwrap();
        for line in lines.iter().skip(1).take(50) {
            if let Some(caps) = re.captures(line) {
                result.push_str(&format!("{}\n", &caps[1]));
            }
        }
        return result;
    }

    let mut result = String::new();
    for line in &lines {
        if line.contains("Successfully") || line.contains("error") || line.contains("Error") {
            result.push_str(line);
            result.push('\n');
        } else if !line.contains(" ---> ") && !line.contains("Step ") && !line.trim().is_empty() {
            result.push_str(line);
            result.push('\n');
        }
    }
    if result.is_empty() {
        content.to_string()
    } else {
        result
    }
}

fn filter_pip(content: &str) -> String {
    let mut result = String::new();
    let mut req_count = 0u32;
    let mut last_was_req = false;

    for line in content.lines() {
        if line.contains("Requirement already satisfied") {
            req_count += 1;
            last_was_req = true;
        } else {
            if last_was_req && req_count > 0 {
                result.push_str(&format!(
                    "Requirement already satisfied: {req_count} packages\n"
                ));
                req_count = 0;
                last_was_req = false;
            }
            if line.contains("Collecting") || line.contains("Downloading") {
                continue;
            }
            if line.contains("error") || line.contains("warning") || line.contains("Successfully") {
                result.push_str(line);
                result.push('\n');
            } else if !line.trim().is_empty() {
                result.push_str(line);
                result.push('\n');
            }
        }
    }

    if last_was_req && req_count > 0 {
        result.push_str(&format!(
            "Requirement already satisfied: {req_count} packages\n"
        ));
    }

    if result.is_empty() {
        content.to_string()
    } else {
        result
    }
}

fn filter_make(content: &str) -> String {
    let lines: Vec<&str> = content.lines().collect();
    let mut result = String::new();
    let mut capturing = false;

    for line in &lines {
        let trimmed = line.trim();
        if trimmed.contains("error") || trimmed.contains("warning") {
            result.push_str(line);
            result.push('\n');
            capturing = true;
        } else if capturing && trimmed.starts_with('[') && trimmed.ends_with(']') {
            continue;
        } else if capturing {
            result.push_str(line);
            result.push('\n');
        }
    }

    if !capturing {
        let summary: Vec<&str> = lines
            .iter()
            .filter(|l| !l.trim().starts_with('[') || l.contains("error") || l.contains("warning"))
            .copied()
            .collect();
        return summary.join("\n");
    }

    result
}

fn filter_test(content: &str) -> String {
    let mut failures = Vec::new();
    let mut capturing = false;
    let mut capture_buf = String::new();
    let mut summary = String::new();

    for line in content.lines() {
        if line.contains("FAILED") || line.starts_with("FAIL ") {
            if capturing {
                failures.push(capture_buf.clone());
            }
            capturing = true;
            capture_buf.clear();
            capture_buf.push_str(line);
            capture_buf.push('\n');
        } else if capturing && line.trim().is_empty() {
            failures.push(capture_buf.clone());
            capturing = false;
        } else if capturing {
            capture_buf.push_str(line);
            capture_buf.push('\n');
        }

        if line.contains("==")
            && (line.contains("passed") || line.contains("failed") || line.contains("error"))
        {
            summary.push_str(line);
            summary.push('\n');
        }
        if line.starts_with("ok")
            || line.starts_with("FAIL")
            || line.starts_with("PASS") && line.contains('\t')
        {
            summary.push_str(line);
            summary.push('\n');
        }
    }
    if capturing {
        failures.push(capture_buf);
    }

    let mut result = String::new();
    if !failures.is_empty() {
        result.push_str(&format!("Failures ({}):\n", failures.len()));
        for f in failures.iter().take(5) {
            result.push_str("---\n");
            result.push_str(f);
        }
        if failures.len() > 5 {
            result.push_str(&format!("... {} more failures\n", failures.len() - 5));
        }
    }
    if !summary.is_empty() {
        result.push_str(&summary);
    }
    if result.is_empty() {
        content.to_string()
    } else {
        result
    }
}

fn filter_fs(content: &str) -> String {
    let lines: Vec<&str> = content.lines().collect();
    if lines.len() < 20 {
        return content.to_string();
    }

    let mut dirs = Vec::new();
    let mut files = Vec::new();

    for line in &lines {
        let trimmed = line.trim();
        if trimmed.ends_with('/') {
            dirs.push(*line);
        } else if !trimmed.is_empty() && !trimmed.starts_with("total ") {
            files.push(*line);
        }
    }

    let mut result = String::new();
    if !dirs.is_empty() {
        result.push_str(&format!("Directories ({}):\n", dirs.len()));
        for d in dirs.iter().take(30) {
            result.push_str(d);
            result.push('\n');
        }
        if dirs.len() > 30 {
            result.push_str(&format!("  ... {} more directories\n", dirs.len() - 30));
        }
    }
    if !files.is_empty() {
        result.push_str(&format!("Files ({}):\n", files.len()));
        for f in files.iter().take(50) {
            result.push_str(f);
            result.push('\n');
        }
        if files.len() > 50 {
            result.push_str(&format!("  ... {} more files\n", files.len() - 50));
        }
    }

    if result.is_empty() {
        content.to_string()
    } else {
        result
    }
}

fn filter_grep(content: &str) -> String {
    let lines: Vec<&str> = content.lines().collect();
    if lines.len() < 50 {
        return content.to_string();
    }

    let mut seen = std::collections::HashSet::new();
    let mut unique: Vec<&str> = Vec::new();

    for line in &lines {
        if seen.insert(line.trim()) && unique.len() < 100 {
            unique.push(line);
        }
    }

    let mut result = String::new();
    for line in &unique {
        result.push_str(line);
        result.push('\n');
    }
    if lines.len() > 100 {
        result.push_str(&format!(
            "... {} unique lines shown (was {})\n",
            unique.len(),
            lines.len()
        ));
    }
    result
}

fn filter_generic(content: &str) -> String {
    let lines: Vec<&str> = content.lines().collect();
    if lines.len() <= 80 {
        return content.to_string();
    }

    let mut result = String::new();
    // head
    for line in lines.iter().take(20) {
        result.push_str(line);
        result.push('\n');
    }
    result.push_str("...\n");
    // tail
    for line in lines.iter().rev().take(20).rev() {
        result.push_str(line);
        result.push('\n');
    }
    result
}

fn flush_capture(
    errors: &mut Vec<String>,
    warnings: &mut Vec<String>,
    buf: &mut String,
    type_: &str,
) {
    if buf.is_empty() {
        return;
    }
    match type_ {
        "error" => errors.push(buf.clone()),
        "warning" => warnings.push(buf.clone()),
        _ => {}
    }
    buf.clear();
}

pub fn diff_fold(content: &str) -> String {
    let mut result = String::new();
    let mut context_count = 0u32;
    let mut in_context = false;
    let context_re = Regex::new(r"^[^+-]").unwrap();

    for line in content.lines() {
        if line.starts_with("@@ ")
            || line.starts_with("diff --git")
            || line.starts_with("--- ")
            || line.starts_with("+++ ")
            || line.starts_with("index ")
        {
            if in_context && context_count > 3 {
                result.push_str(&format!("... {context_count} context lines omitted\n"));
            }
            in_context = false;
            context_count = 0;
            result.push_str(line);
            result.push('\n');
        } else if line.starts_with('+') || line.starts_with('-') {
            if in_context && context_count > 3 {
                result.push_str(&format!("... {context_count} context lines omitted\n"));
            }
            in_context = false;
            context_count = 0;
            result.push_str(line);
            result.push('\n');
        } else if context_re.is_match(line) {
            in_context = true;
            context_count += 1;
        } else {
            if in_context && context_count > 3 {
                result.push_str(&format!("... {context_count} context lines omitted\n"));
            }
            in_context = false;
            context_count = 0;
            result.push_str(line);
            result.push('\n');
        }
    }
    if in_context && context_count > 3 {
        result.push_str(&format!("... {context_count} context lines omitted\n"));
    }
    result
}

pub fn log_fold(content: &str) -> String {
    let mut result = String::new();
    let lines: Vec<&str> = content.lines().collect();
    let mut i = 0;

    while i < lines.len() {
        let current = lines[i].trim().to_string();
        if current.is_empty() {
            result.push('\n');
            i += 1;
            continue;
        }

        let mut count = 1usize;
        while i + count < lines.len() && lines[i + count].trim() == current {
            count += 1;
        }

        if count > 1 {
            result.push_str(&format!("{count} x {current}\n"));
        } else {
            result.push_str(lines[i]);
            result.push('\n');
        }
        i += count;
    }
    result
}

pub fn fold_repeated_lines(content: &str) -> String {
    let lines: Vec<&str> = content.lines().collect();
    if lines.len() < 5 {
        return content.to_string();
    }

    let mut result = String::new();
    let mut i = 0;

    while i < lines.len() {
        let current = lines[i];
        let mut count = 1usize;

        while i + count < lines.len() && lines[i + count] == current {
            count += 1;
        }

        if count > 4 {
            result.push_str(&format!("{count} x {current}\n"));
        } else {
            for _ in 0..count {
                result.push_str(current);
                result.push('\n');
            }
        }
        i += count as usize;
    }
    result
}

pub struct OffloadResult {
    pub output: String,
    pub cache_keys: Vec<String>,
    pub steps_applied: Vec<String>,
}

pub fn estimate_bloat(content: &str) -> f32 {
    let lines = content.lines().count();
    if content.contains("diff --git") {
        0.6
    } else if lines > 100 {
        0.7
    } else if lines > 20 {
        0.3
    } else {
        0.0
    }
}
