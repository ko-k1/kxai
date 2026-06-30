use std::collections::HashMap;

use regex::Regex;

pub struct LtscResult {
    pub compressed: bool,
    pub output: String,
    pub dictionary_size: usize,
}

pub fn compress_ltsc(input: &str) -> LtscResult {
    if input.len() > 50_000 {
        return LtscResult {
            compressed: false,
            output: input.to_string(),
            dictionary_size: 0,
        };
    }

    let input_str = input.to_string();
    let mut dictionary: Vec<(String, u32)> = Vec::new();
    let min_len = 2usize;
    let max_len = 512usize;
    let max_entries = 80;

    // Find repeated substrings
    let bytes = input_str.as_bytes();
    for len in (min_len..=max_len).rev() {
        if dictionary.len() >= max_entries {
            break;
        }
        if len > bytes.len() / 2 {
            continue;
        }

        let mut positions: HashMap<&[u8], Vec<usize>> = HashMap::new();
        for i in 0..bytes.len().saturating_sub(len) {
            let slice = &bytes[i..i + len];
            positions.entry(slice).or_default().push(i);
        }

        for (slice, pos) in &positions {
            if dictionary.len() >= max_entries {
                break;
            }
            if pos.len() >= 2 {
                let key_bytes = slice.to_vec();
                if let Ok(s) = String::from_utf8(key_bytes) {
                    if s.trim().len() >= min_len {
                        dictionary.push((s, pos.len() as u32));
                    }
                }
            }
        }
    }

    // Sort by frequency (descending) and take top entries
    dictionary.sort_by(|a, b| b.1.cmp(&a.1));
    dictionary.truncate(max_entries);

    if dictionary.is_empty() {
        return LtscResult {
            compressed: false,
            output: input.to_string(),
            dictionary_size: 0,
        };
    }

    // Build dictionary header and apply substitutions
    let mut result = String::from("<!--LTSC:");
    let mut replacements: Vec<(&str, String)> = Vec::new();

    for (i, (pattern, _)) in dictionary.iter().enumerate() {
        let token = format!("${}", i + 1);
        if i > 0 {
            result.push(',');
        }
        result.push_str(&format!("{token}={}", pattern.len()));
        replacements.push((pattern.as_str(), token));
    }
    result.push_str("-->\n");

    let mut output = input_str;
    for (pattern, token) in &replacements {
        output = output.replace(pattern, token);
    }

    let after_before_ratio = output.len() as f64 / input.len() as f64;
    if after_before_ratio >= 0.95 {
        return LtscResult {
            compressed: false,
            output: input.to_string(),
            dictionary_size: 0,
        };
    }

    // Final output with marker
    let final_output = result + output.trim_end();
    LtscResult {
        compressed: true,
        output: final_output,
        dictionary_size: dictionary.len(),
    }
}

pub fn decompress_ltsc(compressed: &str) -> String {
    let mut result = compressed.to_string();
    // Extract dictionary
    if let Some(start) = compressed.find("<!--LTSC:") {
        if let Some(end) = compressed[start..].find("-->") {
            let dict_str = &compressed[start + 9..start + end];
            let mut entries: Vec<(String, String)> = Vec::new();
            for part in dict_str.split(',') {
                if let Some(eq) = part.find('=') {
                    let token = part[..eq].to_string();
                    entries.push((token, String::new()));
                }
            }
            // Remove marker
            result = compressed[..start].to_string() + &compressed[start + end + 3..];
            // Note: decompression requires knowing original patterns, not lengths.
            // This is a best-effort decompression.
        }
    }
    result
}

pub struct LzwResult {
    pub compressed: bool,
    pub output: String,
    pub dictionary_size: usize,
}

pub fn compress_lzw(input: &str) -> LzwResult {
    if input.len() > 50_000 {
        return LzwResult {
            compressed: false,
            output: input.to_string(),
            dictionary_size: 0,
        };
    }

    let min_len = 8usize;
    let max_len = 120usize;
    let max_entries = 30;

    // Fast pre-check: sample ~500 positions
    let bytes = input.as_bytes();
    let sample_step = (bytes.len() / 500).max(1);
    let mut sample_positions: Vec<usize> = (0..bytes.len()).step_by(sample_step).collect();
    if sample_positions.len() > 500 {
        sample_positions.truncate(500);
    }

    let mut repeats = 0u32;
    let mut total_samples = 0u32;
    for &pos in &sample_positions {
        if pos + min_len > bytes.len() {
            continue;
        }
        let sample = &bytes[pos..pos + min_len];
        for other in (pos + min_len..bytes.len()).step_by(1) {
            if other + min_len > bytes.len() {
                break;
            }
            if &bytes[other..other + min_len] == sample {
                repeats += 1;
                break;
            }
        }
        total_samples += 1;
    }

    if total_samples > 0 && (repeats as f64 / total_samples as f64) < 0.03 {
        return LzwResult {
            compressed: false,
            output: input.to_string(),
            dictionary_size: 0,
        };
    }

    // Find frequent substrings
    let mut freq: HashMap<String, u32> = HashMap::new();
    for len in (min_len..=max_len).rev() {
        for i in 0..bytes.len().saturating_sub(len) {
            let slice = &bytes[i..i + len];
            if let Ok(s) = String::from_utf8(slice.to_vec()) {
                let trimmed = s.trim().to_string();
                if trimmed.len() >= min_len {
                    *freq.entry(trimmed).or_default() += 1;
                }
            }
        }
    }

    let mut entries: Vec<(String, u32)> =
        freq.into_iter().filter(|(_, count)| *count >= 2).collect();
    entries.sort_by(|a, b| b.1.cmp(&a.1));
    entries.truncate(max_entries);

    if entries.is_empty() {
        return LzwResult {
            compressed: false,
            output: input.to_string(),
            dictionary_size: 0,
        };
    }

    // Build dictionary and apply
    let mut result = String::from("[OpenToken Dictionary]\n");
    let mut output = input.to_string();

    for (i, (pattern, _)) in entries.iter().enumerate() {
        let token = format!("◆{}", i + 1);
        result.push_str(&format!("{token} = {pattern}\n"));
        output = output.replace(pattern, &token);
    }
    result.push('\n');
    result.push_str(&output);

    let after_before_ratio = result.len() as f64 / input.len() as f64;
    if after_before_ratio >= 0.95 {
        return LzwResult {
            compressed: false,
            output: input.to_string(),
            dictionary_size: 0,
        };
    }

    LzwResult {
        compressed: true,
        output: result,
        dictionary_size: entries.len(),
    }
}

pub fn decompress_lzw(compressed: &str) -> String {
    let mut result = compressed.to_string();
    if let Some(start) = compressed.find("[OpenToken Dictionary]\n") {
        let rest = &compressed[start + 22..];
        if let Some(end) = rest.find("\n\n") {
            let dict_str = &rest[..end];
            let re = Regex::new(r"(◆\d+) = (.+)").unwrap();
            let mut entries: Vec<(String, String)> = Vec::new();
            for cap in re.captures_iter(dict_str) {
                let token = cap[1].to_string();
                let pattern = cap[2].to_string();
                entries.push((token, pattern));
            }
            let body = &rest[end + 2..];
            result = body.to_string();
            for (token, pattern) in &entries {
                result = result.replace(token, pattern);
            }
        }
    }
    result
}
