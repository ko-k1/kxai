//! Extensions as clients list them (I-097 S3, ADR-0023): `extension.list`,
//! and the lines `/plugins`, `koteli-cli extension list`, and `add` show.
//!
//! WHY the lines here: the TUI and `koteli-cli` both show them, and one
//! text keeps the two clients saying the same thing.

use serde::{Deserialize, Serialize};

use crate::McpServerSummary;

/// The state of an extension whose skills and servers reach a turn.
pub const EXTENSION_ENABLED: &str = "enabled";
/// The state of an extension the user disabled.
pub const EXTENSION_DISABLED: &str = "disabled";
/// The state of an extension that cannot be read, `reason` saying why.
pub const EXTENSION_SKIPPED: &str = "skipped";
/// The state of an extension's server a turn may start, on first use.
pub const EXTENSION_SERVER_OFFERED: &str = "offered";

/// How a user installs one, for a listing with none.
pub const EXTENSION_ADD_HINT: &str = "koteli-cli extension add <path or git URL>";

/// One skill an extension adds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionSkillSummary {
    pub name: String,
    pub description: String,
}

/// One installed extension.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionSummary {
    pub name: String,
    /// [`EXTENSION_ENABLED`], [`EXTENSION_DISABLED`], or
    /// [`EXTENSION_SKIPPED`] (nothing of it loaded, `reason` saying why).
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The path or git URL it was installed from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// The commit a git source was pinned to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<ExtensionSkillSummary>,
    /// Its servers, each with its whole command line: `offered`
    /// ([`EXTENSION_SERVER_OFFERED`], started when a turn first uses it),
    /// `skipped` (`reason` saying why: its name held by another, or koteli
    /// cannot run it), or `disabled` with the extension.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub servers: Vec<McpServerSummary>,
    /// The parts it has that koteli does not load (commands, agents,
    /// hooks, …).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_loaded: Vec<String>,
    /// Why it is skipped, when it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl ExtensionSummary {
    /// The lines that show it: its name and state, then each part,
    /// indented.
    pub fn lines(&self) -> Vec<String> {
        let mut head = printable(&self.name);
        if let Some(version) = &self.version {
            head.push_str(&format!(" {}", printable(version)));
        }
        head.push_str(&format!(" ({})", self.state));
        if let Some(description) = &self.description {
            head.push_str(&format!(" — {}", printable(description)));
        }
        let mut lines = vec![head];
        if let Some(reason) = &self.reason {
            lines.push(format!("  {}", printable(reason)));
        }
        if let Some(source) = &self.source {
            let mut line = format!("  from {}", printable(source));
            if let Some(commit) = &self.commit {
                line.push_str(&format!(" at {}", printable(commit)));
            }
            lines.push(line);
        }
        for skill in &self.skills {
            let mut line = format!("  skill {}", printable(&skill.name));
            if !skill.description.trim().is_empty() {
                line.push_str(&format!(" — {}", printable(skill.description.trim())));
            }
            lines.push(line);
        }
        for server in &self.servers {
            let mut line = format!("  server {} ({})", printable(&server.name), server.state);
            // WHY none for a server koteli cannot run: it was never read as
            // a command line.
            if !server.command.is_empty() {
                line.push_str(&format!(": {}", server.command_line()));
            }
            if let Some(reason) = &server.reason {
                line.push_str(&format!(" — {}", printable(reason)));
            }
            lines.push(line);
        }
        if !self.not_loaded.is_empty() {
            lines.push(format!(
                "  not loaded: {}",
                printable(&self.not_loaded.join(", "))
            ));
        }
        lines
    }
}

/// The result of `extension.list`: every installed extension, in name
/// order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionListResult {
    pub extensions: Vec<ExtensionSummary>,
    /// Why `~/.koteli/extensions.toml` or the extensions folder could not
    /// be read, when it could not: then none is loaded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl ExtensionListResult {
    /// The lines `/plugins` and `koteli-cli extension list` show.
    pub fn lines(&self) -> Vec<String> {
        if self.extensions.is_empty() && self.error.is_none() {
            return vec![format!(
                "No extensions. Install a Claude Code plugin folder with {EXTENSION_ADD_HINT}."
            )];
        }
        let mut lines = vec!["Extensions:".to_owned()];
        for extension in &self.extensions {
            lines.extend(
                extension
                    .lines()
                    .into_iter()
                    .map(|line| format!("  {line}")),
            );
        }
        if let Some(error) = &self.error {
            lines.push(format!("  not read: {}", printable(error)));
        }
        lines
    }
}

/// `text` with each character a terminal would act on or hide escaped.
///
/// WHY: an extension's text arrives from elsewhere and is printed on the
/// user's terminal.
fn printable(text: &str) -> String {
    text.chars()
        .map(|c| {
            let escaped: String = c.escape_debug().collect();
            if c.is_control() || escaped.starts_with("\\u{") {
                escaped
            } else {
                c.to_string()
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    fn server(name: &str, state: &str, reason: Option<&str>) -> McpServerSummary {
        McpServerSummary {
            name: name.into(),
            command: "python3".into(),
            state: state.into(),
            source: None,
            args: vec!["/home/u/.koteli/extensions/release-tools/mcp/server.py".into()],
            env: BTreeMap::new(),
            cwd: None,
            tools: Vec::new(),
            reason: reason.map(str::to_owned),
        }
    }

    fn release_tools() -> ExtensionSummary {
        ExtensionSummary {
            name: "release-tools".into(),
            state: EXTENSION_ENABLED.into(),
            version: Some("0.1.0".into()),
            description: Some("Release tools.\u{1b}[2J".into()),
            source: Some("file:///srv/release-tools.git".into()),
            commit: Some("0123abcd".into()),
            skills: vec![ExtensionSkillSummary {
                name: "release-notes".into(),
                description: "How a release entry is written.".into(),
            }],
            servers: vec![
                server("release-info", EXTENSION_SERVER_OFFERED, None),
                server(
                    "docs",
                    "skipped",
                    Some("your [mcp_servers.docs] is used instead"),
                ),
            ],
            not_loaded: vec!["commands".into(), "hooks".into()],
            reason: None,
        }
    }

    #[test]
    fn an_extension_shows_each_part_its_text_escaped() {
        assert_eq!(
            release_tools().lines(),
            [
                "release-tools 0.1.0 (enabled) — Release tools.\\u{1b}[2J",
                "  from file:///srv/release-tools.git at 0123abcd",
                "  skill release-notes — How a release entry is written.",
                "  server release-info (offered): python3 /home/u/.koteli/extensions/release-tools/mcp/server.py",
                "  server docs (skipped): python3 /home/u/.koteli/extensions/release-tools/mcp/server.py — your [mcp_servers.docs] is used instead",
                "  not loaded: commands, hooks",
            ]
        );
    }

    #[test]
    fn a_listing_shows_each_extension_or_how_to_add_one() {
        assert_eq!(
            ExtensionListResult::default().lines(),
            [
                "No extensions. Install a Claude Code plugin folder with koteli-cli extension add <path or git URL>."
            ]
        );
        let broken = ExtensionSummary {
            name: "broken".into(),
            state: EXTENSION_SKIPPED.into(),
            version: None,
            description: None,
            source: None,
            commit: None,
            skills: Vec::new(),
            servers: Vec::new(),
            not_loaded: Vec::new(),
            reason: Some(".claude-plugin/plugin.json is not valid JSON".into()),
        };
        let listing = ExtensionListResult {
            extensions: vec![broken],
            error: None,
        };
        assert_eq!(
            listing.lines(),
            [
                "Extensions:",
                "  broken (skipped)",
                "    .claude-plugin/plugin.json is not valid JSON",
            ]
        );
    }
}
