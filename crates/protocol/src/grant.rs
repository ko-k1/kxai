//! Checking a signed capability grant (I-058 S2).

use serde::{Deserialize, Serialize};

/// Parameters of `grant.verify`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrantVerifyParams {
    /// A `KOTELI_GRANT` token.
    pub token: String,
}

/// The result of `grant.verify`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrantVerifyResult {
    pub valid: bool,
    /// Why it is not valid (`mac does not match`, `issued by node-…`,
    /// `expired at …`, `not a grant token: …`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub node: String,
    pub agent: String,
    pub task: String,
    pub grants: Vec<String>,
    /// RFC 3339; empty when the token is no grant.
    pub expires_at: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wire_shape_is_pinned() {
        let refused = GrantVerifyResult {
            valid: false,
            reason: Some("mac does not match".into()),
            node: "node-1".into(),
            agent: "agent-1".into(),
            task: "task-1".into(),
            grants: vec!["write:src/a.rs".into()],
            expires_at: "2026-11-28T00:00:00+00:00".into(),
        };
        assert_eq!(
            serde_json::to_value(&refused).unwrap(),
            serde_json::json!({"valid": false, "reason": "mac does not match", "node": "node-1",
                "agent": "agent-1", "task": "task-1", "grants": ["write:src/a.rs"],
                "expires_at": "2026-11-28T00:00:00+00:00"})
        );
        let params: GrantVerifyParams =
            serde_json::from_value(serde_json::json!({"token": "ab"})).unwrap();
        assert_eq!(params.token, "ab");
    }
}
