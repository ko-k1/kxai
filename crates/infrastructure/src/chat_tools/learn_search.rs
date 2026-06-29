use async_trait::async_trait;
use chrono::{DateTime, Utc};
use kxai_core::tool::{Tool, ToolDef, ToolResult};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LearningEntry {
    pub id: Uuid,
    pub tags: Vec<String>,
    pub content: String,
    pub ts: DateTime<Utc>,
    pub strength: u32,
}

pub struct LearnSearch {
    learnings_path: String,
}

impl LearnSearch {
    pub fn new(root_dir: impl Into<String>) -> Self {
        let root = root_dir.into();
        let path = Path::new(&root).join(".kxai").join("learnings.jsonl");
        Self {
            learnings_path: path.to_string_lossy().to_string(),
        }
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
impl Tool for LearnSearch {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "learn_search".into(),
            description: "Search past learnings by keywords. Use this when a topic arises that might have been learned before — check your memory rather than asking the user again.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Keywords to search for (e.g. 'architecture rust db')"
                    }
                },
                "required": ["query"]
            }),
            is_destructive: false,
        }
    }

    async fn call(&self, args: Value) -> ToolResult {
        let query = match args.get("query").and_then(|v| v.as_str()) {
            Some(q) => q.trim(),
            None => return ToolResult::Error("missing 'query' argument".into()),
        };
        if query.is_empty() {
            return ToolResult::Error("query cannot be empty".into());
        }

        let entries = Self::load_learnings(&self.learnings_path);
        if entries.is_empty() {
            return ToolResult::Text("No learnings stored yet. Use learn_add to add some first.".into());
        }

        let query_lower = query.to_lowercase();
        let keywords: Vec<&str> = query_lower.split_whitespace().collect();

        let mut scored: Vec<(i64, &LearningEntry)> = entries
            .iter()
            .map(|e| {
                let content_lower = e.content.to_lowercase();
                let tags_lower: Vec<String> = e.tags.iter().map(|t| t.to_lowercase()).collect();

                let match_count = keywords.iter().filter(|kw| {
                    content_lower.contains(*kw) || tags_lower.iter().any(|t| t.contains(*kw))
                }).count();

                let score = match_count as i64 + std::cmp::min(e.strength as i64, 5);
                (score, e)
            })
            .collect();

        scored.sort_by(|a, b| b.0.cmp(&a.0));
        let results: Vec<&LearningEntry> = scored.into_iter()
            .filter(|(s, _)| *s > 0)
            .take(5)
            .map(|(_, e)| e)
            .collect();

        if results.is_empty() {
            return ToolResult::Text(format!("No relevant learnings found for: {query}"));
        }

        let mut output = String::new();
        for (i, e) in results.iter().enumerate() {
            let ts = e.ts.format("%Y-%m-%d").to_string();
            let tags = if e.tags.is_empty() {
                String::new()
            } else {
                format!(" [{}]", e.tags.join(", "))
            };
            let preview = if e.content.len() > 200 {
                format!("{}...", &e.content[..200])
            } else {
                e.content.clone()
            };
            output.push_str(&format!(
                "{}. (strength {}){}{}\n   {}\n",
                i + 1,
                e.strength,
                tags,
                ts,
                preview,
            ));
        }
        ToolResult::Text(output.trim_end().to_string())
    }
}
