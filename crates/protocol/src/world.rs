//! The Semantic World as clients read it (I-055 S2).

use serde::{Deserialize, Serialize};

/// One step of the world.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldVersionSummary {
    pub world_version: u64,
    /// RFC 3339.
    pub at: String,
    pub commit: String,
    /// The chat session whose turn committed, when one did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    pub files: Vec<String>,
    /// The entities that appeared, changed, or vanished.
    pub entities: Vec<String>,
}

/// The result of `world.status`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldStatusResult {
    /// 0 before the first commit.
    pub world_version: u64,
    pub entities_tracked: usize,
    /// The newest versions, newest first.
    pub latest: Vec<WorldVersionSummary>,
}

/// Parameters of `world.entity`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldEntityParams {
    /// An entity id (`file:…`, `rust:…`) or a project-relative path.
    pub target: String,
}

/// One entity as found in its file now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldEntitySummary {
    pub id: String,
    /// `file` or `rust_symbol`.
    pub kind: String,
    /// 1-based first and last line; absent for a file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<[usize; 2]>,
    /// The world version at which its block last changed; 0 when no commit
    /// since the world began changed it.
    pub version: u64,
    /// Its block differs from the one the world recorded: an edit not yet
    /// committed through koteli.
    pub changed: bool,
    /// Who last changed its block: `task-…`, `chat <session>`, or `outside
    /// koteli` (I-061 S3); absent when unknown or never changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_by: Option<String>,
    /// The id it continues after a rename or move (I-080 S2); absent when
    /// none, and from older daemons.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renamed_from: Option<String>,
}

/// One piece of evidence about entities (I-055 S3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldEvidenceSummary {
    pub id: String,
    /// `check`, `review`, or `commit`.
    pub kind: String,
    /// `passed`, `failed`, or `skipped`.
    pub outcome: String,
    pub statement: String,
    /// `system`, or `model:<role>`.
    pub provenance: String,
    /// Empty for a change no task made, which names its `source`.
    pub task_id: String,
    /// `chat:<session>` or `outside` for a change no task made (I-081 S2);
    /// absent for a task's, and from older daemons.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// 1-based; 0 for a commit.
    pub attempt: usize,
    pub world_version: u64,
    pub about: Vec<String>,
    /// RFC 3339.
    pub at: String,
}

/// `from` `kind` `to` between world nodes (I-055 S3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldCausalSummary {
    pub from: String,
    /// `caused_by`, `verified_by`, `triggered_by`, `supersedes`, or
    /// `invalidated_by`; in a `world.why` answer also the links it joins
    /// from elsewhere (`changed_in`, `made_by`, `retried_in`, `split_from`).
    pub kind: String,
    pub to: String,
}

/// The result of `world.entity`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldEntityResult {
    pub path: String,
    pub entities: Vec<WorldEntitySummary>,
    /// Evidence about these entities, newest first (absent from older
    /// daemons).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<WorldEvidenceSummary>,
    /// Edges touching that evidence or the versions that changed these
    /// entities (absent from older daemons).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub causal: Vec<WorldCausalSummary>,
}

/// Parameters of `world.why` (I-079).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldWhyParams {
    /// An entity id, `<path>::<name>`, a project-relative path, or a task
    /// id.
    pub target: String,
    /// How many steps back to walk; 3 when absent, at most 5.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub depth: Option<usize>,
}

/// One node of a `world.why` answer, in walk order (I-079).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldWhyNode {
    /// `entity:…`, `world:<v>`, `task:<id>`, `chat:<session>`, `outside`,
    /// `evidence:<id>`, `attempt:<task>/<n>`, or `assumption:<id>`.
    pub id: String,
    /// `entity`, `version`, `task`, `chat`, `outside`, `evidence`,
    /// `attempt`, or `assumption`.
    pub kind: String,
    pub label: String,
    /// 0 for the target.
    pub depth: usize,
    /// The link that reached it from the node before it one level up: an
    /// edge kind of `causal.jsonl`, or `changed_in`, `made_by`,
    /// `retried_in`, `split_from`; absent for the target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
}

/// The result of `world.why` (I-079).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldWhyResult {
    /// The target as resolved.
    pub target: String,
    pub nodes: Vec<WorldWhyNode>,
    /// `from kind to` as walked.
    pub edges: Vec<WorldCausalSummary>,
    /// What a bound left out, one line each.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cut: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wire_shape_is_pinned() {
        let status = WorldStatusResult {
            world_version: 2,
            entities_tracked: 3,
            latest: vec![WorldVersionSummary {
                world_version: 2,
                at: "2026-11-26T10:00:00+00:00".into(),
                commit: "c2".into(),
                session: None,
                files: vec!["src/lib.rs".into()],
                entities: vec!["file:src/lib.rs".into()],
            }],
        };
        assert_eq!(
            serde_json::to_value(&status).unwrap(),
            serde_json::json!({"world_version": 2, "entities_tracked": 3, "latest": [{
                "world_version": 2, "at": "2026-11-26T10:00:00+00:00", "commit": "c2",
                "files": ["src/lib.rs"], "entities": ["file:src/lib.rs"]}]})
        );
        let entity = WorldEntityResult {
            path: "src/lib.rs".into(),
            entities: vec![WorldEntitySummary {
                changed_by: None,
                renamed_from: None,
                id: "rust:src/lib.rs::add#function".into(),
                kind: "rust_symbol".into(),
                span: Some([1, 3]),
                version: 1,
                changed: false,
            }],
            ..WorldEntityResult::default()
        };
        assert_eq!(
            serde_json::to_value(&entity).unwrap(),
            serde_json::json!({"path": "src/lib.rs", "entities": [{
                "id": "rust:src/lib.rs::add#function", "kind": "rust_symbol",
                "span": [1, 3], "version": 1, "changed": false}]})
        );
        let older: WorldEntityResult =
            serde_json::from_value(serde_json::json!({"path": "src/lib.rs", "entities": []}))
                .unwrap();
        assert!(
            older.evidence.is_empty() && older.causal.is_empty(),
            "an older daemon's reply reads"
        );
        let with = WorldEntityResult {
            causal: vec![WorldCausalSummary {
                from: "world:2".into(),
                kind: "caused_by".into(),
                to: "task:t".into(),
            }],
            ..WorldEntityResult::default()
        };
        assert_eq!(
            serde_json::to_value(&with).unwrap()["causal"],
            serde_json::json!([{"from": "world:2", "kind": "caused_by", "to": "task:t"}])
        );
        let params: WorldEntityParams =
            serde_json::from_value(serde_json::json!({"target": "src/lib.rs"})).unwrap();
        assert_eq!(params.target, "src/lib.rs");
    }
}
