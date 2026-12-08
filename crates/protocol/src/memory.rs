//! The project memory as clients read it (I-054 S2), and what the user
//! taught (I-093 S3, ADR-0019).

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

/// One item the user taught, as `/memory` numbers it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaughtItemSummary {
    /// Its place in the list, from 1: the user's items first, then the
    /// project's, each in file order.
    pub number: u32,
    /// `user` (every project) or `project`.
    pub scope: String,
    /// The item as the file holds it, without its leading `- `.
    pub text: String,
}

/// The result of `memory.list`: items newest first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryListResult {
    pub items: Vec<MemoryItemSummary>,
    /// What the user taught (ADR-0019); absent from older daemons and when
    /// both memory files are empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub taught: Vec<TaughtItemSummary>,
}

/// Parameters of `memory.remove`: the item's number in `memory.list`'s
/// `taught`, and its text, which must still match.
///
/// WHY the text: the number is a place in a list the user saw; a file
/// edited since would put another item there, and only the text says which
/// one the user meant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryRemoveParams {
    pub number: u32,
    pub text: String,
}

/// The result of `memory.remove`: the item removed and its scope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryRemoveResult {
    pub scope: String,
    pub text: String,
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
            taught: Vec::new(),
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

    #[test]
    fn taught_items_and_their_removal_are_pinned_and_absent_from_older_daemons() {
        let older: MemoryListResult =
            serde_json::from_value(serde_json::json!({"items": []})).unwrap();
        assert!(
            older.taught.is_empty(),
            "an older daemon's answer reads as none taught"
        );
        let result = MemoryListResult {
            items: Vec::new(),
            taught: vec![TaughtItemSummary {
                number: 1,
                scope: "user".into(),
                text: "use tabs (session s-1, 2026-12-08)".into(),
            }],
        };
        assert_eq!(
            serde_json::to_value(&result).unwrap(),
            serde_json::json!({"items": [], "taught": [
                {"number": 1, "scope": "user", "text": "use tabs (session s-1, 2026-12-08)"}
            ]})
        );
        assert_eq!(
            serde_json::to_value(MemoryRemoveParams {
                number: 2,
                text: "x".into()
            })
            .unwrap(),
            serde_json::json!({"number": 2, "text": "x"})
        );
        assert_eq!(
            serde_json::to_value(MemoryRemoveResult {
                scope: "project".into(),
                text: "x".into()
            })
            .unwrap(),
            serde_json::json!({"scope": "project", "text": "x"})
        );
        assert!(
            serde_json::from_value::<MemoryRemoveParams>(serde_json::json!({"number": 1})).is_err()
        );
    }
}
