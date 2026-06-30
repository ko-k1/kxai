use regex::Regex;

use crate::compaction::router::Language;

pub fn extract_skeleton(content: &str, _language: Language) -> String {
    let lines: Vec<&str> = content.lines().collect();
    if lines.len() < 50 {
        return content.to_string();
    }

    let mut signatures = Vec::new();
    let mut body_depth = 0i32;
    let mut in_body = false;
    let mut current_sig = String::new();
    let mut sig_line = 0usize;

    let sig_re = Regex::new(r"^\s*(?:pub\s+|private\s+|protected\s+|export\s+|async\s+|static\s+|inline\s+)*(?:fn\s+\w+|def\s+\w+|function\s+\w+|class\s+\w+|struct\s+\w+|enum\s+\w+|impl\s+|trait\s+\w+|interface\s+\w+|type\s+\w+|pub\s+(?:fn|struct|enum|impl|trait|mod)\s+|func\s+\w+|fun\s+\w+|sub\s+\w+)").unwrap();
    let brace_open = Regex::new(r"[\{\(]").unwrap();
    let brace_close = Regex::new(r"[\}\)]").unwrap();

    for (idx, line) in lines.iter().enumerate() {
        if sig_re.is_match(line) {
            if in_body {
                signatures.push(format!("// ... body omitted (see line {})", sig_line + 1));
                in_body = false;
            }
            if !current_sig.is_empty() {
                signatures.push(current_sig.clone());
            }
            current_sig = line.to_string();
            sig_line = idx;
            body_depth = 0;
            in_body = false;

            if line.contains('{') || line.contains(":") && _language == Language::Python {
                in_body = true;
                body_depth += brace_open.find_iter(line).count() as i32;
                body_depth -= brace_close.find_iter(line).count() as i32;
                if body_depth <= 0 {
                    in_body = false;
                    signatures.push(current_sig.clone());
                    current_sig.clear();
                }
            }
        } else if in_body {
            body_depth += brace_open.find_iter(line).count() as i32;
            body_depth -= brace_close.find_iter(line).count() as i32;
            if body_depth <= 0 {
                in_body = false;
                signatures.push(format!("// ... body omitted (see line {})", sig_line + 1));
                current_sig.clear();
            }
        } else if !current_sig.is_empty() {
            current_sig.push('\n');
            current_sig.push_str(line);
            if line.contains('{') || line.trim().ends_with(':') {
                in_body = true;
                body_depth += brace_open.find_iter(line).count() as i32;
            }
        }
    }

    if in_body {
        signatures.push(format!("// ... body omitted (see line {})", sig_line + 1));
    }
    if !current_sig.is_empty() {
        signatures.push(current_sig);
    }

    let mut result = format!("// File skeleton: {} declarations\n", signatures.len());
    for sig in &signatures {
        result.push_str(sig);
        result.push('\n');
    }
    if lines.len() > signatures.len() {
        result.push_str(&format!(
            "// ... {} lines omitted\n",
            lines.len() - signatures.len()
        ));
    }
    result
}
