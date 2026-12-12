//! `[mcp_servers.<name>]` in `koteli.toml` (I-096 S2, ADR-0021 decision 2).

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// A call's timeout when the entry names none.
pub const DEFAULT_TIMEOUT_SECS: u64 = 60;
/// The longest timeout an entry may name.
pub const MAX_TIMEOUT_SECS: u64 = 600;
const MAX_NAME_CHARS: usize = 48;

/// One `[mcp_servers.<name>]` table, as the file holds it.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct McpServerConfig {
    /// A program found on `PATH`, or an absolute path.
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    /// Variables the server gets beside `PATH`, `HOME`, and the locale.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// The server's working directory: absolute, or under the project root;
    /// the project root when absent.
    pub cwd: Option<PathBuf>,
    /// Seconds a call may take; default 60, at most 600.
    pub timeout: Option<u64>,
    /// `false` keeps the entry without starting the server.
    pub enabled: Option<bool>,
    /// Tools, by the server's names, that run without a confirmation.
    #[serde(default)]
    pub allow: Vec<String>,
}

/// One validated server: its name and its entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServerEntry {
    pub name: String,
    pub config: McpServerConfig,
}

impl McpServerEntry {
    pub fn timeout(&self) -> Duration {
        Duration::from_secs(self.config.timeout.unwrap_or(DEFAULT_TIMEOUT_SECS))
    }

    pub fn enabled(&self) -> bool {
        self.config.enabled.unwrap_or(true)
    }

    /// The working directory for work in `project_root`.
    pub fn cwd(&self, project_root: &Path) -> PathBuf {
        match &self.config.cwd {
            Some(cwd) if cwd.is_absolute() => cwd.clone(),
            Some(cwd) => project_root.join(cwd),
            None => project_root.to_path_buf(),
        }
    }

    /// Whether `tool`, by the server's name for it, runs unconfirmed.
    pub fn allows(&self, tool: &str) -> bool {
        self.config.allow.iter().any(|allowed| allowed == tool)
    }
}

/// The servers of a `[mcp_servers]` table, in name order, each checked.
///
/// WHY at startup: a broken entry would otherwise surface only when a turn
/// first starts the server, in the middle of someone's work, as a
/// `[[command_tool]]` is checked.
pub fn mcp_server_entries(
    table: BTreeMap<String, McpServerConfig>,
) -> Result<Vec<McpServerEntry>, String> {
    table
        .into_iter()
        .map(|(name, config)| {
            checked_entry(name.clone(), config)
                .map_err(|reason| format!("[mcp_servers.{name}]: {reason}"))
        })
        .collect()
}

/// One server, checked as a `[mcp_servers]` entry is; the reason, naming no
/// file, when it is refused.
///
/// WHY shared: a project's `.mcp.json` names servers in the same shape, and
/// its entries must meet the same checks before a user can approve one
/// (I-097 S2, D47).
pub(crate) fn checked_entry(
    name: String,
    config: McpServerConfig,
) -> Result<McpServerEntry, String> {
    if !valid_name(&name) {
        return Err(format!(
            "a name is letters, digits, '_', and '-', at most {MAX_NAME_CHARS} characters"
        ));
    }
    let command = config.command.as_str();
    if command.trim().is_empty() || command.trim() != command {
        return Err("command is empty or has surrounding spaces".into());
    }
    if command.contains(['/', '\\']) && !Path::new(command).is_absolute() {
        return Err("command must be a program found on PATH, or an absolute path".into());
    }
    match config.timeout {
        Some(0) => return Err("timeout must be greater than zero".into()),
        Some(secs) if secs > MAX_TIMEOUT_SECS => {
            return Err(format!("timeout must be at most {MAX_TIMEOUT_SECS}"));
        }
        _ => {}
    }
    if let Some(cwd) = &config.cwd
        && !cwd.is_absolute()
        && cwd
            .components()
            .any(|part| matches!(part, Component::ParentDir))
    {
        return Err("a relative cwd must stay under the project root".into());
    }
    if let Some(key) = config
        .env
        .keys()
        .find(|key| key.is_empty() || key.contains(['=', '\0']))
    {
        return Err(format!("env name `{key}` is empty or holds '=' or NUL"));
    }
    if config
        .args
        .iter()
        .chain(config.env.values())
        .any(|value| value.contains('\0'))
    {
        return Err("an argument or env value holds NUL".into());
    }
    if config.allow.iter().any(|tool| tool.trim().is_empty()) {
        return Err("allow names an empty tool".into());
    }
    Ok(McpServerEntry { name, config })
}

/// Whether `name` may name a server: letters, digits, `_`, and `-`, at most
/// 48 characters.
pub(crate) fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= MAX_NAME_CHARS
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(toml: &str) -> BTreeMap<String, McpServerConfig> {
        toml::from_str(toml).unwrap()
    }

    #[test]
    fn an_entry_reads_with_its_defaults() {
        let entries = mcp_server_entries(table(
            "[release-info]\ncommand = \"python3\"\nargs = [\"server.py\"]\nallow = [\"codename\"]\n\n[docs]\ncommand = \"/usr/bin/docs-mcp\"\ntimeout = 5\nenabled = false\ncwd = \"tools\"\nenv = { DOCS_TOKEN = \"x\" }\n",
        ))
        .unwrap();

        assert_eq!(
            entries
                .iter()
                .map(|entry| entry.name.as_str())
                .collect::<Vec<_>>(),
            ["docs", "release-info"]
        );
        let docs = &entries[0];
        assert_eq!(docs.timeout(), Duration::from_secs(5));
        assert!(!docs.enabled());
        assert_eq!(docs.cwd(Path::new("/p")), PathBuf::from("/p/tools"));
        let release = &entries[1];
        assert_eq!(release.timeout(), Duration::from_secs(DEFAULT_TIMEOUT_SECS));
        assert!(release.enabled());
        assert_eq!(release.cwd(Path::new("/p")), PathBuf::from("/p"));
        assert!(release.allows("codename") && !release.allows("crash"));
    }

    #[test]
    fn a_broken_entry_is_refused_naming_it() {
        for (toml, reason) in [
            ("[\"bad name\"]\ncommand = \"x\"", "a name is letters"),
            ("[s]\ncommand = \"\"", "command is empty"),
            (
                "[s]\ncommand = \"bin/server\"",
                "found on PATH, or an absolute path",
            ),
            ("[s]\ncommand = \"x\"\ntimeout = 0", "greater than zero"),
            ("[s]\ncommand = \"x\"\ntimeout = 601", "at most 600"),
            (
                "[s]\ncommand = \"x\"\ncwd = \"../elsewhere\"",
                "stay under the project root",
            ),
            (
                "[s]\ncommand = \"x\"\nenv = { \"A=B\" = \"1\" }",
                "env name",
            ),
            (
                "[s]\ncommand = \"x\"\nallow = [\"\"]",
                "allow names an empty tool",
            ),
        ] {
            let refused = mcp_server_entries(table(toml)).unwrap_err();
            assert!(refused.contains(reason), "{toml}: {refused}");
            assert!(refused.starts_with("[mcp_servers."), "{refused}");
        }
        assert!(
            toml::from_str::<BTreeMap<String, McpServerConfig>>("[s]\ncommand = \"x\"\nport = 1")
                .is_err(),
            "an unknown key is refused"
        );
    }
}
