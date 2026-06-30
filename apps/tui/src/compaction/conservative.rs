pub fn estimate_tokens(text: &str) -> usize {
    let symbol_chars: usize = text
        .chars()
        .filter(|c| !c.is_alphanumeric() && !c.is_whitespace())
        .count();
    let total_chars = text.len();
    let ratio = if total_chars > 0 {
        symbol_chars as f64 / total_chars as f64
    } else {
        0.0
    };
    if ratio > 0.15 {
        (total_chars as f64 * 0.4) as usize
    } else {
        (total_chars as f64 * 0.25) as usize
    }
}

pub fn conservative_filter(original: &str, filtered: &str) -> String {
    let before = estimate_tokens(original);
    let after = estimate_tokens(filtered);
    if after > before {
        original.to_string()
    } else {
        filtered.to_string()
    }
}

pub fn conservative_filter_with_original(original: &str, filtered: &str) -> (String, bool) {
    let before = estimate_tokens(original);
    let after = estimate_tokens(filtered);
    if after > before {
        (original.to_string(), false)
    } else {
        (filtered.to_string(), true)
    }
}
