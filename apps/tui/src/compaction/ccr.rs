use std::collections::HashMap;
use std::sync::Mutex;

const DEFAULT_CAPACITY: usize = 1000;
const HEX_CHARS: &[u8] = b"0123456789abcdef";

pub fn compute_key(payload: &[u8]) -> String {
    let hash = blake3::hash(payload);
    let bytes = &hash.as_bytes()[..12];
    let mut out = vec![0u8; 24];
    for (i, &b) in bytes.iter().enumerate() {
        out[i * 2] = HEX_CHARS[(b >> 4) as usize];
        out[i * 2 + 1] = HEX_CHARS[(b & 0x0f) as usize];
    }
    String::from_utf8(out).unwrap()
}

pub fn marker_for(hash: &str) -> String {
    format!("<<ccr:{hash}>>")
}

pub trait CcrStore: Send + Sync {
    fn put(&self, hash: &str, payload: &str);
    fn get(&self, hash: &str) -> Option<String>;
    fn len(&self) -> usize;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

pub struct InMemoryCcrStore {
    inner: Mutex<CcrInner>,
}

struct CcrInner {
    map: HashMap<String, String>,
    order: Vec<String>,
    capacity: usize,
}

impl InMemoryCcrStore {
    pub fn new(capacity: usize) -> Self {
        Self {
            inner: Mutex::new(CcrInner {
                map: HashMap::new(),
                order: Vec::new(),
                capacity,
            }),
        }
    }
}

impl Default for InMemoryCcrStore {
    fn default() -> Self {
        Self::new(DEFAULT_CAPACITY)
    }
}

impl CcrStore for InMemoryCcrStore {
    fn put(&self, hash: &str, payload: &str) {
        let mut inner = self.inner.lock().unwrap();
        if inner.map.contains_key(hash) {
            return;
        }
        while inner.order.len() >= inner.capacity {
            let oldest = inner.order.remove(0);
            inner.map.remove(&oldest);
        }
        inner.map.insert(hash.to_string(), payload.to_string());
        inner.order.push(hash.to_string());
    }

    fn get(&self, hash: &str) -> Option<String> {
        self.inner.lock().unwrap().map.get(hash).cloned()
    }

    fn len(&self) -> usize {
        self.inner.lock().unwrap().map.len()
    }
}

pub struct NoopCcrStore;

impl CcrStore for NoopCcrStore {
    fn put(&self, _hash: &str, _payload: &str) {}
    fn get(&self, _hash: &str) -> Option<String> {
        None
    }
    fn len(&self) -> usize {
        0
    }
}

pub struct FileCcrStore {
    base_path: std::path::PathBuf,
}

impl FileCcrStore {
    pub fn new(base_path: std::path::PathBuf) -> Self {
        Self { base_path }
    }

    fn entry_path(&self, hash: &str) -> std::path::PathBuf {
        self.base_path.join(format!("{}.json", hash))
    }
}

impl CcrStore for FileCcrStore {
    fn put(&self, hash: &str, payload: &str) {
        let path = self.entry_path(hash);
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let json = serde_json::json!({
            "hash": hash,
            "payload": payload,
            "stored_at": chrono::Utc::now().to_rfc3339()
        })
        .to_string();
        let _ = std::fs::write(&path, json);
    }

    fn get(&self, hash: &str) -> Option<String> {
        let path = self.entry_path(hash);
        std::fs::read_to_string(&path)
            .ok()
            .and_then(|content| serde_json::from_str::<serde_json::Value>(&content).ok())
            .and_then(|v| v.get("payload")?.as_str()?.to_string().into())
    }

    fn len(&self) -> usize {
        self.base_path
            .read_dir()
            .map(|entries| entries.filter_map(|e| e.ok()).count())
            .unwrap_or(0)
    }
}

impl CcrInner {
    pub fn store_all_originals(
        &mut self,
        messages: &[kxai_core::tool::ChatMessage],
    ) -> Vec<String> {
        messages
            .iter()
            .map(|m| {
                let hash = compute_key(m.content.as_bytes());
                if !self.map.contains_key(&hash) {
                    self.map.insert(hash.clone(), m.content.clone());
                }
                hash
            })
            .collect()
    }
}
