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

pub struct LearnConsolidate {
    learnings_path: String,
}

impl LearnConsolidate {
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
impl Tool for LearnConsolidate {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "learn_consolidate".into(),
            description: "Consolidate learnings by reducing retention strength of all entries. Entries that reach zero strength are forgotten. Run this when learn_add tells you the store is at capacity.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {}
            }),
            is_destructive: false,
        }
    }

    async fn call(&self, _args: Value) -> ToolResult {
        let entries = Self::load_learnings(&self.learnings_path);
        if entries.is_empty() {
            return ToolResult::Text("No learnings to consolidate.".into());
        }

        let before = entries.len();

        let survived: Vec<LearningEntry> = entries
            .into_iter()
            .filter_map(|e| {
                let new_strength = e.strength.saturating_sub(1);
                if new_strength == 0 {
                    None
                } else {
                    Some(LearningEntry { strength: new_strength, ..e })
                }
            })
            .collect();

        let after = survived.len();
        let removed = before.saturating_sub(after);

        let lines: Vec<String> = survived
            .iter()
            .filter_map(|e| serde_json::to_string(e).ok())
            .collect();
        if let Err(e) = std::fs::write(&self.learnings_path, lines.join("\n")) {
            return ToolResult::Error(format!("failed to write learnings: {e}"));
        }

        if removed == 0 {
            ToolResult::Text(format!(
                "✅ Consolidation complete — all {before} entries retained (strength decremented by 1)."
            ))
        } else {
            ToolResult::Text(format!(
                "✅ Consolidated: {after} entries survived, {removed} forgotten (strength reached 0)."
            ))
        }
    }
}
