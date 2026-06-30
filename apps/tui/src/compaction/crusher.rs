use std::collections::HashMap;

pub struct SmartCrusher {
    max_items: usize,
}

impl SmartCrusher {
    pub fn new(max_items: usize) -> Self {
        Self { max_items }
    }

    pub fn crush(&self, content: &str) -> CrushResult {
        let trimmed = content.trim();
        if !trimmed.starts_with('[') {
            return CrushResult {
                crushed: false,
                output: content.to_string(),
                ccr_hash: None,
                info: String::new(),
            };
        }

        let items: Vec<serde_json::Value> = match serde_json::from_str(trimmed) {
            Ok(serde_json::Value::Array(arr)) => arr,
            _ => {
                return CrushResult {
                    crushed: false,
                    output: content.to_string(),
                    ccr_hash: None,
                    info: String::new(),
                };
            }
        };

        if items.len() <= self.max_items {
            return CrushResult {
                crushed: false,
                output: content.to_string(),
                ccr_hash: None,
                info: String::new(),
            };
        }

        // Analyze items
        let all_objects: Vec<&serde_json::Value> = items.iter().filter(|v| v.is_object()).collect();
        let all_strings: Vec<&serde_json::Value> = items.iter().filter(|v| v.is_string()).collect();
        let all_numbers: Vec<&serde_json::Value> = items.iter().filter(|v| v.is_number()).collect();

        let info;
        let mut crushed_items;

        if all_objects.len() as f64 > items.len() as f64 * 0.8 {
            // Object array — use SmartCrusher logic
            let result = self.crush_object_array(&items, &all_objects);
            info = result.info;
            crushed_items = result.items;
        } else if all_strings.len() as f64 > items.len() as f64 * 0.8 {
            // String array — sample
            info = format!("string_sample({}->{})", items.len(), self.max_items);
            let step = (items.len() / self.max_items).max(1);
            crushed_items = items
                .iter()
                .step_by(step)
                .take(self.max_items)
                .cloned()
                .collect();
        } else if all_numbers.len() as f64 > items.len() as f64 * 0.8 {
            // Number array — sample with summary
            info = format!("number_sample({}->{})", items.len(), self.max_items);
            let step = (items.len() / self.max_items).max(1);
            crushed_items = items
                .iter()
                .step_by(step)
                .take(self.max_items)
                .cloned()
                .collect();
            // Add summary
            let sum: f64 = all_numbers.iter().filter_map(|v| v.as_f64()).sum();
            let min = all_numbers
                .iter()
                .filter_map(|v| v.as_f64())
                .reduce(f64::min);
            let max = all_numbers
                .iter()
                .filter_map(|v| v.as_f64())
                .reduce(f64::max);
            let avg = sum / all_numbers.len() as f64;
            crushed_items.push(serde_json::json!({
                "__summary": format!("min={:.2}, max={:.2}, avg={:.2}, total={}", min.unwrap_or(0.0), max.unwrap_or(0.0), avg, all_numbers.len())
            }));
        } else {
            // Mixed — fall back to sampling
            info = format!("sample({}->{})", items.len(), self.max_items);
            let step = (items.len() / self.max_items).max(1);
            crushed_items = items
                .iter()
                .step_by(step)
                .take(self.max_items)
                .cloned()
                .collect();
        }

        let output = serde_json::to_string(&crushed_items).unwrap_or_default();

        // Compute CCR hash for original
        let ccr_hash = Some(crate::compaction::ccr::compute_key(trimmed.as_bytes()));

        CrushResult {
            crushed: true,
            output,
            ccr_hash,
            info,
        }
    }

    fn crush_object_array(
        &self,
        items: &[serde_json::Value],
        objects: &[&serde_json::Value],
    ) -> CrushResultInner {
        // Collect field statistics
        let mut field_freq: HashMap<&str, u32> = HashMap::new();
        let mut field_values: HashMap<&str, Vec<&serde_json::Value>> = HashMap::new();

        for obj in objects {
            if let Some(map) = obj.as_object() {
                for (key, val) in map {
                    *field_freq.entry(key.as_str()).or_insert(0) += 1;
                    field_values.entry(key.as_str()).or_default().push(val);
                }
            }
        }

        // Detect outlier items (items with rare status/error values)
        let mut keep_indices: Vec<usize> = Vec::new();
        let mut sampled_indices: Vec<usize> = Vec::new();

        // Keep error items
        for (idx, obj) in objects.iter().enumerate() {
            if let Some(map) = obj.as_object() {
                for (_key, val) in map {
                    if let Some(s) = val.as_str() {
                        let lower = s.to_lowercase();
                        if lower.contains("error")
                            || lower.contains("fail")
                            || lower.contains("exception")
                        {
                            keep_indices.push(idx);
                            break;
                        }
                    }
                }
            }
        }

        // Sample remaining items
        let remaining: Vec<usize> = (0..objects.len())
            .filter(|i| !keep_indices.contains(i))
            .collect();
        let sample_count = self.max_items.saturating_sub(keep_indices.len()).max(1);
        let step = (remaining.len() / sample_count).max(1);
        for i in remaining.iter().step_by(step).take(sample_count) {
            sampled_indices.push(*i);
        }

        let mut result_indices: Vec<usize> =
            keep_indices.into_iter().chain(sampled_indices).collect();
        result_indices.sort();
        result_indices.dedup();

        let result_items: Vec<serde_json::Value> =
            result_indices.iter().map(|i| items[*i].clone()).collect();

        let mut field_info = String::new();
        for (field, count) in &field_freq {
            let pct = *count as f64 / objects.len() as f64 * 100.0;
            if pct < 100.0 {
                if !field_info.is_empty() {
                    field_info.push(' ');
                }
                field_info.push_str(&format!("{field}({pct:.0}%)"));
            }
        }

        let info = format!(
            "object_array({}->{}, fields={})",
            items.len(),
            result_items.len(),
            if field_info.is_empty() {
                "all"
            } else {
                &field_info
            }
        );

        CrushResultInner {
            items: result_items,
            info,
        }
    }
}

struct CrushResultInner {
    items: Vec<serde_json::Value>,
    info: String,
}

pub struct CrushResult {
    pub crushed: bool,
    pub output: String,
    pub ccr_hash: Option<String>,
    pub info: String,
}

pub fn json_sample(content: &str, max_items: usize) -> String {
    let trimmed = content.trim();
    if !trimmed.starts_with('[') {
        return content.to_string();
    }

    let items: Vec<serde_json::Value> = match serde_json::from_str(trimmed) {
        Ok(serde_json::Value::Array(arr)) => arr,
        _ => return content.to_string(),
    };

    if items.len() <= max_items {
        return content.to_string();
    }

    let step = (items.len() / max_items).max(1);
    let sampled: Vec<&serde_json::Value> = items.iter().step_by(step).take(max_items).collect();

    let result = serde_json::to_string(&sampled).unwrap_or_default();
    let message = format!(
        "{}[sampled: {} -> {}, full size: {}]{}",
        "[",
        serde_json::to_string(&sampled.first()).unwrap_or_default(),
        sampled.len(),
        items.len(),
        "]"
    );
    format!("{message}\n{result}")
}
