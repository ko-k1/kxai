use async_trait::async_trait;
use chrono::{DateTime, Utc};
use kxai_core::tool::{Tool, ToolDef, ToolResult};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LearningEntry {
    pub id: Uuid,
    pub tags: Vec<String>,
    pub content: String,
    pub ts: DateTime<Utc>,
    pub strength: u32,
}

pub struct LearnAdd {
    learnings_path: String,
}

impl LearnAdd {
    pub fn new(root_dir: impl Into<String>) -> Self {
        let root = root_dir.into();
        let path = Path::new(&root).join(".kxai").join("learnings.jsonl");
        Self {
            learnings_path: path.to_string_lossy().to_string(),
        }
    }

    fn now_ts() -> DateTime<Utc> {
        let d = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        DateTime::from_timestamp(d.as_secs() as i64, d.subsec_nanos()).unwrap_or_default()
    }

    fn load_learnings(path: &str) -> Vec<LearningEntry> {
        let contents = match std::fs::read_to_string(path) {
            Ok(c) => c,
            Err(_) => return Vec::new(),
        };
        contents
            .lines()
            .filter_map(|line| serde_json::from_str::<LearningEntry>(line).ok())
            .collect()
    }
}

#[async_trait]
impl Tool for LearnAdd {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "learn_add".into(),
            description: "Add a learning entry to persistent memory. Use this to remember important information about the project (architecture, conventions, patterns), user preferences, decisions, and knowledge you want to retain across sessions.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "content": {
                        "type": "string",
                        "description": "The knowledge to remember. Be specific and concise."
                    },
                    "tags": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional tags for categorization and search (e.g. [\"architecture\", \"rust\", \"db\"])"
                    }
                },
                "required": ["content"]
            }),
            is_destructive: false,
        }
    }

    async fn call(&self, args: Value) -> ToolResult {
        let content = match args.get("content").and_then(|v| v.as_str()) {
            Some(c) => c.trim(),
            None => return ToolResult::Error("missing 'content' argument".into()),
        };
        if content.is_empty() {
            return ToolResult::Error("content cannot be empty".into());
        }

        let tags: Vec<String> = args.get("tags")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter().filter_map(|v| v.as_str().map(String::from)).collect()
            })
            .unwrap_or_default();

        let entries = Self::load_learnings(&self.learnings_path);

        if entries.len() >= 100 {
            return ToolResult::Error("Learning store is at capacity (100 entries). Run learn_consolidate to make room.".into());
        }

        let total_chars: usize = entries.iter().map(|e| e.content.len()).sum();
        let new_total = total_chars + content.len();
        if new_total > 2000 {
            return ToolResult::Error(format!(
                "Learning content would exceed capacity (~2000 chars, currently at {total_chars}). Run learn_consolidate to make room."
            ));
        }

        let entry = LearningEntry {
            id: Uuid::now_v7(),
            tags,
            content: content.to_string(),
            ts: Self::now_ts(),
            strength: 1,
        };

        if let Ok(line) = serde_json::to_string(&entry) {
            if let Err(e) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.learnings_path)
                .and_then(|f| {
                    use std::io::Write;
                    writeln!(&f, "{line}")
                })
            {
                return ToolResult::Error(format!("failed to write learning: {e}"));
            }
        }

        ToolResult::Text(format!(
            "✅ Learning saved (id: {}, {} entries, {} chars).",
            entry.id,
            entries.len() + 1,
            new_total,
        ))
    }
}
