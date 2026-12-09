//! The MCP servers as clients list them (I-096 S3, ADR-0021): `mcp.list`.

use serde::{Deserialize, Serialize};

/// One tool a server offers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpToolSummary {
    /// The server's name for it.
    pub name: String,
    /// The name a turn calls it by, `mcp__<server>__<tool>`.
    pub turn_name: String,
    pub description: String,
    /// True when the server's `allow` lets it run without a confirmation.
    pub allowed: bool,
}

/// One server in `[mcp_servers]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerSummary {
    pub name: String,
    /// The program the daemon starts.
    pub command: String,
    /// `running`, `failed`, or `disabled`.
    pub state: String,
    /// Its tools, while it runs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<McpToolSummary>,
    /// Why it is not running, when it failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// The result of `mcp.list`: every configured server, in name order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpListResult {
    pub servers: Vec<McpServerSummary>,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_listing_is_pinned_and_absent_parts_are_omitted() {
        let result = McpListResult {
            servers: vec![
                McpServerSummary {
                    name: "broken".into(),
                    command: "python3".into(),
                    state: "failed".into(),
                    tools: Vec::new(),
                    reason: Some("`python3` exited".into()),
                },
                McpServerSummary {
                    name: "release-info".into(),
                    command: "python3".into(),
                    state: "running".into(),
                    tools: vec![McpToolSummary {
                        name: "release_codename".into(),
                        turn_name: "mcp__release_info__release_codename".into(),
                        description: "A release's codename.".into(),
                        allowed: true,
                    }],
                    reason: None,
                },
            ],
        };
        assert_eq!(
            serde_json::to_value(&result).unwrap(),
            json!({"servers": [
                {"name": "broken", "command": "python3", "state": "failed", "reason": "`python3` exited"},
                {"name": "release-info", "command": "python3", "state": "running", "tools": [
                    {"name": "release_codename", "turn_name": "mcp__release_info__release_codename",
                     "description": "A release's codename.", "allowed": true}
                ]}
            ]})
        );
        let read: McpListResult = serde_json::from_value(json!({"servers": [
            {"name": "off", "command": "x", "state": "disabled"}
        ]}))
        .unwrap();
        assert!(read.servers[0].tools.is_empty() && read.servers[0].reason.is_none());
    }
}
