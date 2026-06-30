use std::hash::{Hash, Hasher};
use std::sync::Mutex;

pub struct DedupStore {
    inner: Mutex<DedupInner>,
}

struct DedupInner {
    entries: Vec<DedupEntry>,
    max_entries: usize,
}

struct DedupEntry {
    content_hash: u64,
    content: String,
    tool: String,
    call_index: usize,
}

impl DedupStore {
    pub fn new(max_entries: usize) -> Self {
        Self {
            inner: Mutex::new(DedupInner {
                entries: Vec::new(),
                max_entries,
            }),
        }
    }

    pub fn check_and_store(&self, content: &str, tool: &str, call_index: usize) -> DedupResult {
        let content_hash = simple_hash(content);
        let mut inner = self.inner.lock().unwrap();

        for entry in &inner.entries {
            if entry.tool == tool && entry.content_hash == content_hash {
                let similarity = jaccard_similarity(&entry.content, content);
                if similarity >= 0.85 {
                    return DedupResult {
                        is_duplicate: true,
                        matched_index: Some(entry.call_index),
                        matched_tool: entry.tool.clone(),
                        similarity,
                    };
                }
            }
        }

        inner.entries.push(DedupEntry {
            content_hash,
            content: content.to_string(),
            tool: tool.to_string(),
            call_index,
        });

        if inner.entries.len() > inner.max_entries {
            inner.entries.remove(0);
        }

        DedupResult {
            is_duplicate: false,
            matched_index: None,
            matched_tool: String::new(),
            similarity: 0.0,
        }
    }
}

#[derive(Debug)]
pub struct DedupResult {
    pub is_duplicate: bool,
    pub matched_index: Option<usize>,
    pub matched_tool: String,
    pub similarity: f64,
}

fn jaccard_similarity(a: &str, b: &str) -> f64 {
    let shingles_a: std::collections::HashSet<u64> = shingle(a, 5).into_iter().collect();
    let shingles_b: std::collections::HashSet<u64> = shingle(b, 5).into_iter().collect();

    if shingles_a.is_empty() || shingles_b.is_empty() {
        return 0.0;
    }

    let intersection = shingles_a.intersection(&shingles_b).count();
    let union = shingles_a.union(&shingles_b).count();
    intersection as f64 / union as f64
}

fn simple_hash(s: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut hasher);
    hasher.finish()
}

fn shingle(text: &str, k: usize) -> Vec<u64> {
    let bytes = text.as_bytes();
    if bytes.len() < k {
        return Vec::new();
    }
    bytes
        .windows(k)
        .map(|w| simple_hash(std::str::from_utf8(w).unwrap_or("")))
        .collect()
}
