//! The servers a daemon runs, and their tools in a turn (I-096 S2,
//! ADR-0021 decisions 3 and 4).

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use koteli_core::tool::{ChatMessage, Tool, ToolCall, ToolDef, ToolResult};
use koteli_core::tool_loop::tool_result_message;
use serde_json::{Value, json};
use tokio::sync::Mutex;

use super::client::{McpClient, McpToolInfo};
use super::config::McpServerEntry;

/// How long a server that failed to start is left before the next try.
///
/// WHY: a server that hangs on `initialize` would otherwise cost every turn
/// its timeout.
const RETRY_AFTER: Duration = Duration::from_secs(60);
/// The longest a server may take to start and list its tools.
const MAX_START: Duration = Duration::from_secs(30);
/// The most of a call's result a turn receives.
pub const MAX_RESULT_BYTES: usize = 32 * 1024;
/// The most of a tool's description a turn receives.
const MAX_DESCRIPTION_BYTES: usize = 2 * 1024;
/// The longest tool name providers accept.
const MAX_TOOL_NAME: usize = 64;

/// A server's state between turns.
enum Slot {
    Running {
        client: Arc<McpClient>,
        tools: Vec<McpToolInfo>,
    },
    Failed {
        reason: String,
        retry_at: Instant,
    },
}

/// The `[mcp_servers]` a daemon runs for its project.
pub struct McpServers {
    entries: Vec<McpServerEntry>,
    project_root: PathBuf,
    slots: Mutex<HashMap<String, Slot>>,
}

impl std::fmt::Debug for McpServers {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names: Vec<&str> = self
            .entries
            .iter()
            .map(|entry| entry.name.as_str())
            .collect();
        formatter
            .debug_struct("McpServers")
            .field("servers", &names)
            .finish()
    }
}

impl McpServers {
    pub fn new(entries: Vec<McpServerEntry>, project_root: PathBuf) -> Self {
        Self {
            entries,
            project_root,
            slots: Mutex::default(),
        }
    }

    /// Whether any server is configured and enabled.
    pub fn is_empty(&self) -> bool {
        !self.entries.iter().any(McpServerEntry::enabled)
    }

    /// The tools of every enabled server for one turn, each server started
    /// first if it is not running; a server that cannot start is logged and
    /// left out, and the turn goes on.
    pub async fn turn_tools(&self) -> Vec<Arc<dyn Tool>> {
        let mut tools: Vec<Arc<dyn Tool>> = Vec::new();
        let mut names = BTreeSet::new();
        for entry in self.entries.iter().filter(|entry| entry.enabled()) {
            match self.ready(entry).await {
                Ok((client, listed)) => {
                    for info in listed {
                        let tool = McpTool::new(entry.clone(), client.clone(), info);
                        if names.insert(tool.name.clone()) {
                            tools.push(Arc::new(tool));
                        } else {
                            tracing::warn!(server = %entry.name, tool = %tool.name, "mcp tool name taken by another; left out");
                        }
                    }
                }
                Err(reason) => {
                    // WHY info: `/mcp` shows it; a warning would print into the
                    // in-process chat on every turn.
                    tracing::info!(server = %entry.name, %reason, "mcp server unavailable; its tools are not offered");
                }
            }
        }
        tools
    }

    async fn ready(
        &self,
        entry: &McpServerEntry,
    ) -> Result<(Arc<McpClient>, Vec<McpToolInfo>), String> {
        let mut slots = self.slots.lock().await;
        match slots.get(&entry.name) {
            Some(Slot::Running { client, tools })
                if client.is_alive() && !client.tools_changed() =>
            {
                return Ok((client.clone(), tools.clone()));
            }
            Some(Slot::Running { client, .. }) if client.is_alive() => {
                let client = client.clone();
                let tools = client.list_tools(entry.timeout()).await?;
                slots.insert(
                    entry.name.clone(),
                    Slot::Running {
                        client: client.clone(),
                        tools: tools.clone(),
                    },
                );
                return Ok((client, tools));
            }
            Some(Slot::Running { .. }) => {
                tracing::info!(server = %entry.name, "mcp server exited; starting it again");
            }
            Some(Slot::Failed { reason, retry_at }) if Instant::now() < *retry_at => {
                return Err(format!("{reason} (tried again after a minute)"));
            }
            _ => {}
        }
        let started = self.start(entry).await;
        match started {
            Ok((client, tools)) => {
                tracing::info!(server = %entry.name, tools = tools.len(), "mcp server started");
                slots.insert(
                    entry.name.clone(),
                    Slot::Running {
                        client: client.clone(),
                        tools: tools.clone(),
                    },
                );
                Ok((client, tools))
            }
            Err(reason) => {
                tracing::info!(server = %entry.name, %reason, "mcp server failed to start");
                slots.insert(
                    entry.name.clone(),
                    Slot::Failed {
                        reason: reason.clone(),
                        retry_at: Instant::now() + RETRY_AFTER,
                    },
                );
                Err(reason)
            }
        }
    }

    async fn start(
        &self,
        entry: &McpServerEntry,
    ) -> Result<(Arc<McpClient>, Vec<McpToolInfo>), String> {
        let timeout = entry.timeout().min(MAX_START);
        let config = &entry.config;
        let client = McpClient::start(
            &entry.name,
            &config.command,
            &config.args,
            &config.env,
            &entry.cwd(&self.project_root),
            timeout,
        )
        .await?;
        let tools = client.list_tools(timeout).await?;
        Ok((Arc::new(client), tools))
    }
}

/// A server's state, as `/mcp` shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpServerState {
    /// Running, with its tools: each `(server's name, description, allowed)`.
    Running(Vec<(String, String, bool)>),
    /// Not running, and why.
    Failed(String),
    /// `enabled = false`.
    Disabled,
}

impl McpServers {
    /// Each configured server's name, command, and state, in name order; an
    /// enabled server that is not running is started first, as a turn would.
    pub async fn summary(&self) -> Vec<(String, String, McpServerState)> {
        let mut servers = Vec::new();
        for entry in &self.entries {
            let state = if !entry.enabled() {
                McpServerState::Disabled
            } else {
                match self.ready(entry).await {
                    Ok((_, tools)) => McpServerState::Running(
                        tools
                            .into_iter()
                            .map(|tool| {
                                let allowed = entry.allows(&tool.name);
                                (tool.name, tool.description, allowed)
                            })
                            .collect(),
                    ),
                    Err(reason) => McpServerState::Failed(reason),
                }
            };
            servers.push((entry.name.clone(), entry.config.command.clone(), state));
        }
        servers
    }
}

/// `mcp__<server>__<tool>`, any character other than letters, digits, and
/// `_` replaced by `_`, at most 64 characters, as Claude Code and pi name
/// them.
pub fn tool_name(server: &str, tool: &str) -> String {
    format!("mcp__{server}__{tool}")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(MAX_TOOL_NAME)
        .collect()
}

/// One server tool in a turn.
pub struct McpTool {
    entry: McpServerEntry,
    client: Arc<McpClient>,
    info: McpToolInfo,
    name: String,
}

impl McpTool {
    fn new(entry: McpServerEntry, client: Arc<McpClient>, info: McpToolInfo) -> Self {
        let name = tool_name(&entry.name, &info.name);
        Self {
            entry,
            client,
            info,
            name,
        }
    }
}

#[async_trait]
impl Tool for McpTool {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: self.name.clone(),
            description: format!(
                "{} (a tool of the MCP server `{}`)",
                bounded(self.info.description.trim(), MAX_DESCRIPTION_BYTES),
                self.entry.name
            ),
            input_schema: self.info.input_schema.clone(),
            // WHY confirmed: a server is a program with the user's
            // permissions; only the user's `allow` lets a call run unasked.
            is_destructive: !self.entry.allows(&self.info.name),
        }
    }

    async fn call(&self, args: Value) -> ToolResult {
        if !self.client.is_alive() {
            return ToolResult::Error(format!(
                "the MCP server `{}` exited; it starts again on the next turn",
                self.entry.name
            ));
        }
        let arguments = if args.is_object() { args } else { json!({}) };
        match self
            .client
            .call_tool(&self.info.name, arguments, self.entry.timeout())
            .await
        {
            Ok(outcome) if outcome.is_error => {
                ToolResult::Error(bounded(&outcome.text, MAX_RESULT_BYTES))
            }
            Ok(outcome) => ToolResult::Text(bounded(&outcome.text, MAX_RESULT_BYTES)),
            Err(reason) => {
                ToolResult::Error(format!("the MCP server `{}`: {reason}", self.entry.name))
            }
        }
    }

    /// Untrusted data, labelled with the server and the tool (D31).
    fn result_message(&self, call: &ToolCall, result: &ToolResult) -> ChatMessage {
        let mut message = ChatMessage::tool(&call.id, tool_result_message(result));
        message.source = Some(format!("mcp:{}:{}", self.entry.name, self.info.name));
        message
    }
}

fn bounded(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_owned();
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n\n[cut at {} KiB]", &text[..end], max / 1024)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::Path;

    use koteli_shared::context::ContextTrust;
    use tempfile::TempDir;

    use super::*;
    use crate::mcp::config::McpServerConfig;

    fn fixture() -> String {
        format!(
            "{}/tests/fixtures/mcp_server.py",
            env!("CARGO_MANIFEST_DIR")
        )
    }

    fn entry(
        name: &str,
        extra: &[&str],
        log: &Path,
        timeout: u64,
        allow: &[&str],
    ) -> McpServerEntry {
        let mut args = vec![fixture(), "--log".to_owned(), log.display().to_string()];
        args.extend(extra.iter().map(|arg| (*arg).to_owned()));
        McpServerEntry {
            name: name.into(),
            config: McpServerConfig {
                command: "python3".into(),
                args,
                env: BTreeMap::new(),
                cwd: None,
                timeout: Some(timeout),
                enabled: None,
                allow: allow.iter().map(|tool| (*tool).to_owned()).collect(),
            },
        }
    }

    fn events(log: &Path, kind: &str) -> usize {
        std::fs::read_to_string(log)
            .unwrap_or_default()
            .lines()
            .filter(|line| line.contains(&format!("\"event\": \"{kind}\"")))
            .count()
    }

    fn named<'a>(tools: &'a [Arc<dyn Tool>], name: &str) -> &'a Arc<dyn Tool> {
        tools
            .iter()
            .find(|tool| tool.def().name == name)
            .unwrap_or_else(|| {
                panic!(
                    "no {name}: {:?}",
                    tools.iter().map(|tool| tool.def().name).collect::<Vec<_>>()
                )
            })
    }

    #[test]
    fn a_tool_is_named_for_its_server_within_the_providers_limit() {
        assert_eq!(
            tool_name("release-info", "codename"),
            "mcp__release_info__codename"
        );
        assert_eq!(tool_name("s", "a.b/c"), "mcp__s__a_b_c");
        assert_eq!(tool_name("s", &"x".repeat(100)).len(), MAX_TOOL_NAME);
    }

    #[tokio::test]
    async fn a_servers_tools_are_offered_called_and_labelled_and_confirmed_unless_allowed() {
        let temp = TempDir::new().unwrap();
        let log = temp.path().join("calls.log");
        let servers = McpServers::new(
            vec![entry("release-info", &["--pages"], &log, 10, &["codename"])],
            temp.path().to_path_buf(),
        );

        let tools = servers.turn_tools().await;

        let mut names: Vec<String> = tools.iter().map(|tool| tool.def().name).collect();
        names.sort();
        assert_eq!(
            names,
            [
                "mcp__release_info__codename",
                "mcp__release_info__crash",
                "mcp__release_info__env",
                "mcp__release_info__fail",
                "mcp__release_info__slow"
            ],
            "both pages"
        );
        let codename = named(&tools, "mcp__release_info__codename");
        assert!(!codename.def().is_destructive, "allowed");
        assert!(
            named(&tools, "mcp__release_info__fail")
                .def()
                .is_destructive,
            "confirmed"
        );
        assert!(
            codename
                .def()
                .description
                .ends_with("(a tool of the MCP server `release-info`)")
        );
        let result = codename.call(json!({"version": "0.2.0"})).await;
        assert!(
            matches!(&result, ToolResult::Text(text) if text == "codename of 0.2.0: Quiet Falcon"),
            "{result:?}"
        );
        let call = ToolCall {
            id: "c1".into(),
            name: codename.def().name,
            args: json!({}),
        };
        let message = codename.result_message(&call, &result);
        assert_eq!(
            (message.trust, message.source.as_deref()),
            (
                ContextTrust::UntrustedData,
                Some("mcp:release-info:codename")
            )
        );
        let failed = named(&tools, "mcp__release_info__fail")
            .call(json!({}))
            .await;
        assert!(
            matches!(&failed, ToolResult::Error(text) if text == "it failed"),
            "{failed:?}"
        );
        assert_eq!(events(&log, "start"), 1);
        assert_eq!(events(&log, "call"), 2);

        servers.turn_tools().await;
        assert_eq!(events(&log, "start"), 1, "a running server is kept");
    }

    #[tokio::test]
    async fn a_server_that_exits_is_started_again_on_the_next_turn() {
        let temp = TempDir::new().unwrap();
        let log = temp.path().join("calls.log");
        let servers = McpServers::new(
            vec![entry("s", &[], &log, 10, &[])],
            temp.path().to_path_buf(),
        );
        let tools = servers.turn_tools().await;

        let crashed = named(&tools, "mcp__s__crash").call(json!({})).await;
        assert!(
            matches!(crashed, ToolResult::Text(_)),
            "it answers, then exits: {crashed:?}"
        );
        tokio::time::sleep(Duration::from_millis(300)).await;
        let after = named(&tools, "mcp__s__codename")
            .call(json!({"version": "1"}))
            .await;
        assert!(
            matches!(&after, ToolResult::Error(text) if text.contains("exited")),
            "{after:?}"
        );

        let again = servers.turn_tools().await;
        let result = named(&again, "mcp__s__codename")
            .call(json!({"version": "1"}))
            .await;
        assert!(matches!(result, ToolResult::Text(_)), "{result:?}");
        assert_eq!(events(&log, "start"), 2);
    }

    #[tokio::test]
    async fn a_server_that_fails_to_start_is_left_out_and_not_retried_at_once() {
        let temp = TempDir::new().unwrap();
        let log = temp.path().join("calls.log");
        let good = temp.path().join("good.log");
        let servers = McpServers::new(
            vec![
                entry("broken", &["--fail-start"], &log, 5, &[]),
                entry("good", &[], &good, 5, &[]),
            ],
            temp.path().to_path_buf(),
        );

        let tools = servers.turn_tools().await;
        assert!(
            tools
                .iter()
                .all(|tool| tool.def().name.starts_with("mcp__good__")),
            "the good server's tools only"
        );
        assert!(!tools.is_empty());
        servers.turn_tools().await;
        assert_eq!(
            events(&log, "start"),
            1,
            "not tried again within the minute"
        );

        let missing = McpServers::new(
            vec![McpServerEntry {
                name: "gone".into(),
                config: McpServerConfig {
                    command: "koteli-no-such-program".into(),
                    ..entry("x", &[], &log, 5, &[]).config
                },
            }],
            temp.path().to_path_buf(),
        );
        assert!(missing.turn_tools().await.is_empty());
    }

    #[tokio::test]
    async fn a_call_past_its_timeout_fails_and_is_cancelled() {
        let temp = TempDir::new().unwrap();
        let log = temp.path().join("calls.log");
        let servers = McpServers::new(
            vec![entry("s", &[], &log, 1, &[])],
            temp.path().to_path_buf(),
        );
        let tools = servers.turn_tools().await;

        let result = named(&tools, "mcp__s__slow").call(json!({})).await;

        assert!(
            matches!(&result, ToolResult::Error(text) if text.contains("no answer within 1 s")),
            "{result:?}"
        );
        // WHY wait: the fixture reads its next line only once `slow` ends.
        let deadline = Instant::now() + Duration::from_secs(5);
        while events(&log, "cancelled") == 0 && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(
            events(&log, "cancelled"),
            1,
            "the server heard the cancellation"
        );
    }

    #[tokio::test]
    async fn a_server_gets_its_entrys_env_and_not_the_daemons() {
        let temp = TempDir::new().unwrap();
        let log = temp.path().join("calls.log");
        let mut server = entry("s", &[], &log, 10, &[]);
        server.config.env.insert("GIVEN".into(), "1".into());
        let servers = McpServers::new(vec![server], temp.path().to_path_buf());
        let tools = servers.turn_tools().await;
        let env = named(&tools, "mcp__s__env");

        for (name, expected) in [
            ("GIVEN", "set"),
            ("PATH", "set"),
            ("CARGO_MANIFEST_DIR", "unset"),
        ] {
            assert!(
                std::env::var_os("CARGO_MANIFEST_DIR").is_some(),
                "cargo sets it for the test process"
            );
            let result = env.call(json!({"name": name})).await;
            assert!(
                matches!(&result, ToolResult::Text(text) if text == expected),
                "{name}: {result:?}"
            );
        }
    }

    #[tokio::test]
    async fn the_summary_names_each_servers_state_and_tools() {
        let temp = TempDir::new().unwrap();
        let good = temp.path().join("good.log");
        let broken = temp.path().join("broken.log");
        let mut off = entry("off", &[], &temp.path().join("off.log"), 5, &[]);
        off.config.enabled = Some(false);
        let servers = McpServers::new(
            vec![
                entry("broken", &["--fail-start"], &broken, 5, &[]),
                entry("good", &[], &good, 5, &["codename"]),
                off,
            ],
            temp.path().to_path_buf(),
        );

        let summary = servers.summary().await;

        assert_eq!(summary.len(), 3);
        assert!(
            matches!(&summary[0].2, McpServerState::Failed(reason) if !reason.is_empty()),
            "{:?}",
            summary[0]
        );
        let McpServerState::Running(tools) = &summary[1].2 else {
            panic!("{:?}", summary[1])
        };
        assert_eq!(summary[1].1, "python3");
        assert!(
            tools.contains(&("codename".into(), "A release's codename.".into(), true)),
            "{tools:?}"
        );
        assert!(
            tools
                .iter()
                .any(|(name, _, allowed)| name == "crash" && !allowed)
        );
        assert_eq!(summary[2].2, McpServerState::Disabled);
        assert_eq!(
            events(&temp.path().join("off.log"), "start"),
            0,
            "a disabled server is not started"
        );
    }

    #[test]
    fn a_long_result_is_cut_at_the_bound() {
        let text = "é".repeat(MAX_RESULT_BYTES);
        let cut = bounded(&text, MAX_RESULT_BYTES);
        assert!(cut.ends_with("[cut at 32 KiB]"));
        assert!(cut.len() <= MAX_RESULT_BYTES + 32);
    }
}
