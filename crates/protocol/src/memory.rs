//! The project memory as clients read it (I-054 S2).

use serde::{Deserialize, Serialize};

/// Parameters of `memory.list`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryListParams {
    /// Only items resting on this project-relative file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
}

/// One remembered item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryItemSummary {
    pub id: String,
    /// `failure`, `decision`, or `unknown`.
    pub kind: String,
    /// `verified`, `unverified`, or `superseded`.
    pub status: String,
    /// Whether a file the item rests on changed since it was recorded.
    pub stale: bool,
    pub statement: String,
    /// `system`, or `model:<role>` when the statement carries a model's words.
    pub provenance: String,
    pub files: Vec<String>,
    pub task_id: String,
    /// RFC 3339.
    pub recorded_at: String,
    /// The definitions it is about (`rust:…` ids, I-055 S5); absent from
    /// older daemons and for items about none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entities: Vec<String>,
}

/// The result of `memory.list`: items newest first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryListResult {
    pub items: Vec<MemoryItemSummary>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wire_shape_is_pinned() {
        let result = MemoryListResult {
            items: vec![MemoryItemSummary {
                id: "task-1-1".into(),
                kind: "failure".into(),
                status: "unverified".into(),
                stale: true,
                statement: "Tests failed".into(),
                provenance: "system".into(),
                files: vec!["src/lib.rs".into()],
                task_id: "task-1".into(),
                recorded_at: "2026-11-26T10:00:00+00:00".into(),
                entities: Vec::new(),
            }],
        };
        assert_eq!(
            serde_json::to_value(&result).unwrap(),
            serde_json::json!({"items": [{
                "id": "task-1-1", "kind": "failure", "status": "unverified", "stale": true,
                "statement": "Tests failed", "provenance": "system", "files": ["src/lib.rs"],
                "task_id": "task-1", "recorded_at": "2026-11-26T10:00:00+00:00"
            }]})
        );
        assert_eq!(
            serde_json::to_value(MemoryListParams::default()).unwrap(),
            serde_json::json!({})
        );
        let params: MemoryListParams =
            serde_json::from_value(serde_json::json!({"file": "src/a.rs"})).unwrap();
        assert_eq!(params.file.as_deref(), Some("src/a.rs"));
    }
}
