use std::collections::HashMap;
use std::sync::Mutex;

#[derive(Debug, Clone)]
pub struct MetricEntry {
    pub family: String,
    pub before_tokens: u32,
    pub after_tokens: u32,
    pub saved_pct: f32,
}

pub struct AutoTune {
    inner: Mutex<HashMap<String, Vec<MetricEntry>>>,
}

impl AutoTune {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(HashMap::new()),
        }
    }

    pub fn record(&self, family: &str, before: u32, after: u32) {
        let saved_pct = if before > 0 {
            (before.saturating_sub(after)) as f32 / before as f32
        } else {
            0.0
        };
        let mut inner = self.inner.lock().unwrap();
        inner
            .entry(family.to_string())
            .or_default()
            .push(MetricEntry {
                family: family.to_string(),
                before_tokens: before,
                after_tokens: after,
                saved_pct,
            });

        // Keep only last 100 entries per family
        if let Some(entries) = inner.get_mut(family) {
            if entries.len() > 100 {
                entries.remove(0);
            }
        }
    }

    pub fn is_stage_worthwhile(&self, family: &str, min_savings_pct: f32) -> bool {
        let inner = self.inner.lock().unwrap();
        let entries = match inner.get(family) {
            Some(e) => e,
            None => return true, // insufficient data → assume yes
        };

        if entries.len() < 3 {
            return true; // not enough data yet
        }

        let avg_savings: f32 =
            entries.iter().map(|e| e.saved_pct).sum::<f32>() / entries.len() as f32;
        avg_savings >= min_savings_pct
    }

    pub fn get_family_stats(&self, family: &str) -> Option<FamilyStats> {
        let inner = self.inner.lock().unwrap();
        let entries = inner.get(family)?;
        if entries.is_empty() {
            return None;
        }
        let avg_savings: f32 =
            entries.iter().map(|e| e.saved_pct).sum::<f32>() / entries.len() as f32;
        let total_before: u32 = entries.iter().map(|e| e.before_tokens).sum();
        let total_after: u32 = entries.iter().map(|e| e.after_tokens).sum();

        Some(FamilyStats {
            family: family.to_string(),
            total_calls: entries.len(),
            avg_savings_pct: avg_savings,
            total_before,
            total_after,
        })
    }

    pub fn get_all_families(&self) -> Vec<String> {
        self.inner.lock().unwrap().keys().cloned().collect()
    }
}

#[derive(Debug, Clone)]
pub struct FamilyStats {
    pub family: String,
    pub total_calls: usize,
    pub avg_savings_pct: f32,
    pub total_before: u32,
    pub total_after: u32,
}
