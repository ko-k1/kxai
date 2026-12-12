//! The MCP servers as clients list them (I-096 S3, ADR-0021): `mcp.list`;
//! and a project's servers approved and revoked (I-097 S2, ADR-0023):
//! `mcp.approve` and `mcp.revoke`.

use std::collections::BTreeMap;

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

/// One server in `[mcp_servers]`, or in the project's `.mcp.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerSummary {
    pub name: String,
    /// The program the daemon starts.
    pub command: String,
    /// `running`, `failed`, or `disabled`; for a project's server also
    /// `pending` (not approved for its command line, never started),
    /// `shadowed` (the user's server of that name is used), or `skipped`
    /// (koteli cannot run it, `reason` saying why).
    pub state: String,
    /// [`MCP_SOURCE_PROJECT`] for a server of the project's `.mcp.json`;
    /// absent for one of the user's `[mcp_servers]` (I-097 S2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// The program's arguments, for a project's server, so the whole
    /// command line is seen before it is approved (I-097 S2).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    /// The environment the project's server is started with, beside the
    /// daemon's (I-097 S2).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// The folder the project's server is started in, when its file names
    /// one (I-097 S2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// Its tools, while it runs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<McpToolSummary>,
    /// Why it is not running, when it failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl McpServerSummary {
    /// The command line as a user approves it: each `env` entry, the
    /// program, its arguments, and the folder it starts in.
    ///
    /// WHY quoted: the text is the project's, and a part with a space, a
    /// quote, or a character a terminal would act on or hide (a control
    /// character, a direction override) is shown escaped, so what is seen
    /// is what is approved.
    pub fn command_line(&self) -> String {
        let mut parts: Vec<String> = self
            .env
            .iter()
            .map(|(key, value)| format!("{}={}", shown(key), shown(value)))
            .collect();
        parts.push(shown(&self.command));
        parts.extend(self.args.iter().map(|arg| shown(arg)));
        let mut line = parts.join(" ");
        if let Some(cwd) = &self.cwd {
            line.push_str(&format!(" (in {})", shown(cwd)));
        }
        line
    }
}

fn shown(part: &str) -> String {
    let plain = !part.is_empty()
        && !part
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '"' | '\'') || c.is_control())
        && part.escape_debug().to_string() == part;
    if plain {
        part.to_owned()
    } else {
        format!("{part:?}")
    }
}

/// The `source` of a server the project's `.mcp.json` names.
pub const MCP_SOURCE_PROJECT: &str = "project";

/// The result of `mcp.list`: every configured server, in name order, then
/// the project's.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpListResult {
    pub servers: Vec<McpServerSummary>,
    /// Why the project's `.mcp.json`, or its approvals, could not be read,
    /// when they could not (I-097 S2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_error: Option<String>,
}

/// The params of `mcp.approve` and `mcp.revoke`: a server of the daemon's
/// project, by its name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerNameParams {
    pub name: String,
}

/// The result of `mcp.approve` and `mcp.revoke`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpApprovalResult {
    pub name: String,
    /// Whether the server is approved now.
    pub approved: bool,
    /// False when nothing changed: it was approved already, or had no
    /// approval to take back.
    pub changed: bool,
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
                    source: None,
                    args: Vec::new(),
                    env: BTreeMap::new(),
                    cwd: None,
                    tools: Vec::new(),
                    reason: Some("`python3` exited".into()),
                },
                McpServerSummary {
                    name: "release-info".into(),
                    command: "python3".into(),
                    state: "running".into(),
                    source: None,
                    args: Vec::new(),
                    env: BTreeMap::new(),
                    cwd: None,
                    tools: vec![McpToolSummary {
                        name: "release_codename".into(),
                        turn_name: "mcp__release_info__release_codename".into(),
                        description: "A release's codename.".into(),
                        allowed: true,
                    }],
                    reason: None,
                },
            ],
            project_error: None,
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

    #[test]
    fn a_command_line_is_shown_whole_and_what_a_terminal_would_hide_is_escaped() {
        let server = |args: &[&str], env: &[(&str, &str)], cwd: Option<&str>| McpServerSummary {
            name: "release-info".into(),
            command: "python3".into(),
            state: "pending".into(),
            source: Some(MCP_SOURCE_PROJECT.into()),
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
            env: env
                .iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                .collect(),
            cwd: cwd.map(str::to_owned),
            tools: Vec::new(),
            reason: None,
        };

        assert_eq!(
            server(&["tools/info.py", "--log", "calls.log"], &[], None).command_line(),
            "python3 tools/info.py --log calls.log"
        );
        assert_eq!(
            server(&["a b", ""], &[("LD_PRELOAD", "./x.so")], Some("tools")).command_line(),
            r#"LD_PRELOAD=./x.so python3 "a b" "" (in tools)"#
        );
        let hidden = server(&["ok\u{1b}[2K\rrm -rf ~", "a\u{202e}b"], &[], None).command_line();
        assert_eq!(hidden, r#"python3 "ok\u{1b}[2K\rrm -rf ~" "a\u{202e}b""#);
        assert!(!hidden.chars().any(|c| c.is_control()));
    }
}
