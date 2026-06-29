use std::sync::LazyLock;

use regex::Regex;

static SECRETS_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)(?:ghp_|gho_|ghu_|ghs_|ghr_)[A-Za-z0-9_]{36,}|(?i)sk-[A-Za-z0-9]{32,}|(?i)sk_live_[A-Za-z0-9]{24,}|(?i)pk_live_[A-Za-z0-9]{24,}|(?i)AKIA[0-9A-Z]{16}|(?i)api[_-]?key['"]?\s*[:=]\s*['"][A-Za-z0-9_\-]{16,}|(?i)secret['"]?\s*[:=]\s*['"][A-Za-z0-9_\-]{16,}|(?i)password['"]?\s*[:=]\s*['"][^\s'"]{8,}|(?i)Bearer\s+[A-Za-z0-9_\-\.]{20,}|-----BEGIN (?:RSA |EC |DSA |OPENSSH )?PRIVATE KEY-----"#
    ).unwrap()
});

pub fn redact_secrets(content: &str) -> String {
    SECRETS_REGEX.replace_all(content, "[REDACTED]").to_string()
}

pub fn detect_binary(content: &[u8]) -> bool {
    let window = content.len().min(65536);
    let nul_count = content[..window].iter().filter(|&&b| b == 0).count();
    nul_count > 3
}

pub fn suppress_oversized(content: &str, max_bytes: usize) -> Option<String> {
    if content.len() > max_bytes {
        Some(format!(
            "[Output suppressed: {} bytes > {} max]\n{}",
            content.len(),
            max_bytes,
            content.chars().take(200).collect::<String>(),
        ))
    } else {
        None
    }
}

pub fn should_skip_short(content: &str) -> bool {
    let lines = content.lines().count();
    lines < 15 && content.len() < 5000
}
