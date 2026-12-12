//! The servers a daemon runs, and their tools in a turn (I-096 S2,
//! ADR-0021 decisions 3 and 4): the user's `[mcp_servers]`, the servers of
//! the user's extensions (I-097 S3, ADR-0023 decisions 1–3), and the
//! project's `.mcp.json` servers the user approved (I-097 S2, ADR-0023
//! decision 5).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use koteli_core::tool::{ChatMessage, Tool, ToolCall, ToolDef, ToolResult};
use koteli_core::tool_loop::tool_result_message;
use serde_json::{Value, json};
use tokio::sync::Mutex;

use super::client::{McpClient, McpToolInfo};
use super::config::{McpServerConfig, McpServerEntry};
use super::project::{ApprovalStoreError, ProjectApprovals, approval_key, read_project_file};
use crate::extensions::{ExtensionServer, InstalledExtensions};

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

/// A server's state between turns, with the entry it was started from.
enum Slot {
    Running {
        client: Arc<McpClient>,
        tools: Vec<McpToolInfo>,
        config: McpServerConfig,
    },
    Failed {
        reason: String,
        retry_at: Instant,
        config: McpServerConfig,
    },
}

impl Slot {
    fn config(&self) -> &McpServerConfig {
        match self {
            Self::Running { config, .. } | Self::Failed { config, .. } => config,
        }
    }
}

/// The servers a daemon runs for its project: the user's `[mcp_servers]`,
/// with a koteli home the servers of the user's extensions, and, with a
/// place to keep approvals, the project's approved ones.
pub struct McpServers {
    entries: Vec<McpServerEntry>,
    project_root: PathBuf,
    approvals: Option<ProjectApprovals>,
    /// The koteli home whose `extensions/` is read for each turn.
    extensions_home: Option<PathBuf>,
    slots: Mutex<HashMap<String, Slot>>,
    /// WHY: an approval is read, changed, and written back; two at once
    /// would lose one.
    approving: std::sync::Mutex<()>,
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
            approvals: None,
            extensions_home: None,
            slots: Mutex::default(),
            approving: std::sync::Mutex::new(()),
        }
    }

    /// Run the project's `.mcp.json` servers the user approves, keeping the
    /// approvals in `approvals` (I-097 S2); without it they are not read.
    pub fn with_project_approvals(mut self, approvals: ProjectApprovals) -> Self {
        self.approvals = Some(approvals);
        self
    }

    /// Run the servers of the extensions in `koteli_home/extensions/`, read
    /// anew for each turn, so an install or a removal changes the next turn
    /// with no restart (I-097 S3, D45).
    pub fn with_extensions(mut self, koteli_home: PathBuf) -> Self {
        self.extensions_home = Some(koteli_home);
        self
    }

    /// Whether no server could be offered: none of the user's is enabled,
    /// and neither extensions nor the project's servers are read.
    pub fn is_empty(&self) -> bool {
        !self.entries.iter().any(McpServerEntry::enabled)
            && self.approvals.is_none()
            && self.extensions_home.is_none()
    }

    /// The names the user's `[mcp_servers]` hold, enabled or not.
    fn user_names(&self) -> BTreeSet<String> {
        self.entries
            .iter()
            .map(|entry| entry.name.clone())
            .collect()
    }

    /// The extensions installed now; none without a koteli home.
    pub fn installed_extensions(&self) -> InstalledExtensions {
        match &self.extensions_home {
            Some(home) => crate::extensions::installed(home),
            None => InstalledExtensions::default(),
        }
    }

    /// The servers of `installed`'s loaded extensions, each with who holds
    /// its name instead when another does (D44).
    pub fn extension_servers(&self, installed: &InstalledExtensions) -> Vec<ExtensionServer> {
        crate::extensions::extension_servers(installed, &self.user_names())
    }

    /// Each of `servers` a turn would start, by name, with its state; an
    /// enabled one not running is started first, as a turn would (I-097 S5:
    /// a server that cannot start is shown, as `summary` shows the user's).
    pub async fn extension_states(
        &self,
        servers: &[ExtensionServer],
    ) -> BTreeMap<String, McpServerState> {
        let mut states = BTreeMap::new();
        // WHY only those whose name is their own: a turn starts no other
        // (D44), and names among them are distinct.
        for server in servers.iter().filter(|server| server.taken_by.is_none()) {
            let state = if server.entry.enabled() {
                self.running_state(&server.entry).await
            } else {
                McpServerState::Disabled
            };
            states.insert(server.entry.name.clone(), state);
        }
        states
    }

    /// The servers a turn may start: the user's enabled ones, the
    /// extensions' whose names are their own, then the project's approved
    /// ones.
    fn active(&self) -> Vec<McpServerEntry> {
        self.active_with(&self.extension_servers(&self.installed_extensions()))
    }

    fn active_with(&self, extension_servers: &[ExtensionServer]) -> Vec<McpServerEntry> {
        let mut active: Vec<McpServerEntry> = self
            .entries
            .iter()
            .filter(|entry| entry.enabled())
            .cloned()
            .collect();
        active.extend(
            extension_servers
                .iter()
                .filter(|server| server.taken_by.is_none())
                .map(|server| server.entry.clone()),
        );
        active.extend(
            self.project_with(extension_servers)
                .entries
                .into_iter()
                .filter(|(_, standing)| *standing == Standing::Approved)
                .map(|(entry, _)| entry),
        );
        active
    }

    /// Stop each server no longer among `active`: revoked, or pending again
    /// once its command line changed. A call it is running keeps it until
    /// the call ends.
    async fn prune(&self, active: &[McpServerEntry]) {
        let mut slots = self.slots.lock().await;
        slots.retain(|name, slot| {
            let kept = active
                .iter()
                .any(|entry| &entry.name == name && &entry.config == slot.config());
            if !kept {
                tracing::info!(server = %name, "mcp server no longer approved or configured; stopped");
            }
            kept
        });
    }

    /// The tools of every server a turn may start, each server started
    /// first if it is not running; a server that cannot start is logged and
    /// left out, and the turn goes on.
    pub async fn turn_tools(&self) -> Vec<Arc<dyn Tool>> {
        let installed = self.installed_extensions();
        // WHY info: `extension list` and `/plugins` show them; a warning
        // would print into the in-process chat on every turn (D45).
        if let Some(error) = &installed.error {
            tracing::info!(%error, "extensions not loaded");
        }
        for extension in &installed.extensions {
            if let Some(error) = &extension.error {
                tracing::info!(extension = %extension.name, %error, "extension skipped");
            }
        }
        let extension_servers = self.extension_servers(&installed);
        for server in &extension_servers {
            if let Some(holder) = &server.taken_by {
                tracing::info!(
                    extension = %server.extension,
                    server = %server.entry.name,
                    reason = %holder.reason(&server.entry.name),
                    "extension server skipped"
                );
            }
        }
        let active = self.active_with(&extension_servers);
        self.prune(&active).await;
        let mut tools: Vec<Arc<dyn Tool>> = Vec::new();
        let mut names = BTreeSet::new();
        for entry in &active {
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
                    // WHY info: `/mcp` shows it, or for an extension's server
                    // `/plugins`; a warning would print into the in-process
                    // chat on every turn.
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
        // WHY: a slot started from another command line is not this server.
        if slots
            .get(&entry.name)
            .is_some_and(|slot| slot.config() != &entry.config)
        {
            slots.remove(&entry.name);
        }
        match slots.get(&entry.name) {
            Some(Slot::Running { client, tools, .. })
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
                        config: entry.config.clone(),
                    },
                );
                return Ok((client, tools));
            }
            Some(Slot::Running { .. }) => {
                tracing::info!(server = %entry.name, "mcp server exited; starting it again");
            }
            Some(Slot::Failed {
                reason, retry_at, ..
            }) if Instant::now() < *retry_at => {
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
                        config: entry.config.clone(),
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
                        config: entry.config.clone(),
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
                self.running_state(entry).await
            };
            servers.push((entry.name.clone(), entry.config.command.clone(), state));
        }
        servers
    }

    async fn running_state(&self, entry: &McpServerEntry) -> McpServerState {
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
    }
}

/// Where a project's server stands with the user.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Standing {
    Approved,
    Pending,
    /// Its name is a server's in the user's `[mcp_servers]`.
    Shadowed,
    /// Its name is a server's of this extension (I-097 S3).
    HeldByExtension(String),
}

/// The project's servers as read now.
#[derive(Default)]
struct ProjectRead {
    entries: Vec<(McpServerEntry, Standing)>,
    skipped: Vec<(String, String)>,
    error: Option<String>,
}

/// A project's server as `/mcp` shows it (I-097 S2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectServerView {
    pub name: String,
    /// The program, its arguments, environment, and folder: what the user
    /// approves.
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub cwd: Option<PathBuf>,
    pub state: ProjectServerState,
}

/// Where a project's server stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectServerState {
    /// Not approved for its command line: never started, no tool offered.
    Pending,
    /// Approved for its command line, and as a running server is.
    Approved(McpServerState),
    /// Its name is a server's in the user's `[mcp_servers]`, which is used.
    Shadowed,
    /// Its name is a server's of this extension, which is used (I-097 S3).
    HeldByExtension(String),
    /// koteli cannot run it, and why.
    Skipped(String),
}

/// The project's servers, and why its file or approvals were not read,
/// when they were not.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectServers {
    pub servers: Vec<ProjectServerView>,
    pub error: Option<String>,
}

/// Why a project's server could not be approved or revoked.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum McpApprovalError {
    #[error("this daemon keeps no approvals: it runs with no koteli home")]
    NoStore,
    #[error("the project's .mcp.json names no server `{0}`")]
    Unknown(String),
    #[error("`{name}` in the project's .mcp.json cannot be run: {reason}")]
    Unusable { name: String, reason: String },
    #[error("`{0}` is the name of a server in your [mcp_servers], which is used instead")]
    Shadowed(String),
    #[error(
        "`{name}` is the name of a server of the extension `{extension}`, which is used instead"
    )]
    HeldByExtension { name: String, extension: String },
    #[error(transparent)]
    Store(#[from] ApprovalStoreError),
}

impl McpServers {
    /// The project's servers and where each stands, read anew; none without
    /// a place for approvals.
    fn project(&self) -> ProjectRead {
        self.project_with(&self.extension_servers(&self.installed_extensions()))
    }

    /// As [`Self::project`], with the extensions' servers read already: a
    /// name one of them holds is kept by it (ADR-0023 decision 5).
    fn project_with(&self, extension_servers: &[ExtensionServer]) -> ProjectRead {
        let Some(approvals) = &self.approvals else {
            return ProjectRead::default();
        };
        let file = read_project_file(&self.project_root);
        if file.servers.is_empty() && file.skipped.is_empty() {
            return ProjectRead {
                error: file.error,
                ..ProjectRead::default()
            };
        }
        let (approved, store_error) = match approvals.load() {
            Ok(approved) => (approved, None),
            Err(error) => {
                // WHY pending, not refused: a server must never start on an
                // approval that cannot be read.
                tracing::info!(%error, "mcp approvals unreadable; the project's servers stay pending");
                (BTreeMap::new(), Some(error.to_string()))
            }
        };
        let entries = file
            .servers
            .into_iter()
            .map(|entry| {
                let extension = extension_servers
                    .iter()
                    .find(|server| server.taken_by.is_none() && server.entry.name == entry.name);
                let standing = if self.entries.iter().any(|user| user.name == entry.name) {
                    Standing::Shadowed
                } else if let Some(server) = extension {
                    Standing::HeldByExtension(server.extension.clone())
                } else if approved
                    .get(&entry.name)
                    .is_some_and(|key| *key == approval_key(&entry))
                {
                    Standing::Approved
                } else {
                    Standing::Pending
                };
                (entry, standing)
            })
            .collect();
        ProjectRead {
            entries,
            skipped: file.skipped,
            error: file.error.or(store_error),
        }
    }

    /// The names of the project's servers waiting for the user's approval,
    /// in name order, for the turn to name (D47 as changed at I-097 S1's
    /// checkpoint); each is letters, digits, `_`, and `-`, as a name must
    /// be to be read at all.
    pub fn pending_names(&self) -> Vec<String> {
        self.project()
            .entries
            .into_iter()
            .filter(|(_, standing)| *standing == Standing::Pending)
            .map(|(entry, _)| entry.name)
            .collect()
    }

    /// Each of the project's servers with where it stands, an approved one
    /// started first, as a turn would.
    pub async fn project_summary(&self) -> ProjectServers {
        let read = self.project();
        let mut servers = Vec::new();
        for (entry, standing) in read.entries {
            let state = match standing {
                Standing::Pending => ProjectServerState::Pending,
                Standing::Shadowed => ProjectServerState::Shadowed,
                Standing::HeldByExtension(extension) => {
                    ProjectServerState::HeldByExtension(extension)
                }
                Standing::Approved => {
                    ProjectServerState::Approved(self.running_state(&entry).await)
                }
            };
            servers.push(ProjectServerView {
                name: entry.name,
                command: entry.config.command,
                args: entry.config.args,
                env: entry.config.env,
                cwd: entry.config.cwd,
                state,
            });
        }
        servers.extend(
            read.skipped
                .into_iter()
                .map(|(name, reason)| ProjectServerView {
                    name,
                    command: String::new(),
                    args: Vec::new(),
                    env: BTreeMap::new(),
                    cwd: None,
                    state: ProjectServerState::Skipped(reason),
                }),
        );
        servers.sort_by(|a, b| a.name.cmp(&b.name));
        ProjectServers {
            servers,
            error: read.error,
        }
    }

    /// Approve the project's server `name` for its command line as the file
    /// holds it now; false when it already was.
    pub fn approve(&self, name: &str) -> Result<bool, McpApprovalError> {
        let approvals = self.approvals.as_ref().ok_or(McpApprovalError::NoStore)?;
        let _approving = self
            .approving
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let read = self.project();
        if let Some((entry, standing)) = read.entries.iter().find(|(entry, _)| entry.name == name) {
            match standing {
                Standing::Shadowed => return Err(McpApprovalError::Shadowed(name.to_owned())),
                Standing::HeldByExtension(extension) => {
                    return Err(McpApprovalError::HeldByExtension {
                        name: name.to_owned(),
                        extension: extension.clone(),
                    });
                }
                Standing::Approved | Standing::Pending => {}
            }
            return Ok(approvals.approve(name, &approval_key(entry))?);
        }
        if let Some((_, reason)) = read.skipped.iter().find(|(skipped, _)| skipped == name) {
            return Err(McpApprovalError::Unusable {
                name: name.to_owned(),
                reason: reason.clone(),
            });
        }
        match read.error {
            Some(reason) => Err(McpApprovalError::Unusable {
                name: name.to_owned(),
                reason,
            }),
            None => Err(McpApprovalError::Unknown(name.to_owned())),
        }
    }

    /// Take the approval of the project's server `name` back and stop it;
    /// false when it had none.
    pub async fn revoke(&self, name: &str) -> Result<bool, McpApprovalError> {
        let approvals = self.approvals.as_ref().ok_or(McpApprovalError::NoStore)?;
        let revoked = {
            let _approving = self
                .approving
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            approvals.revoke(name)?
        };
        if revoked {
            self.prune(&self.active()).await;
        }
        Ok(revoked)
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
    use crate::extensions::NameHolder;
    use crate::mcp::config::McpServerConfig;
    use crate::mcp::project::ProjectApprovals;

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

    /// `root/.mcp.json` running the fixture server as `release-info`,
    /// logging to `log`, with `extra` arguments, and an `allow` the daemon
    /// must not read.
    fn project_file(root: &Path, log: &Path, extra: &[&str]) {
        let mut args = vec![fixture(), "--log".to_owned(), log.display().to_string()];
        args.extend(extra.iter().map(|arg| (*arg).to_owned()));
        let file = json!({"mcpServers": {"release-info": {
            "command": "python3",
            "args": args,
            "allow": ["codename"],
        }}});
        std::fs::write(root.join(".mcp.json"), file.to_string()).unwrap();
    }

    fn project_servers(temp: &TempDir) -> (McpServers, PathBuf, PathBuf) {
        let project = temp.path().join("project");
        std::fs::create_dir_all(&project).unwrap();
        let log = temp.path().join("project.log");
        project_file(&project, &log, &[]);
        let servers = McpServers::new(Vec::new(), project.clone())
            .with_project_approvals(ProjectApprovals::new(temp.path().join("approvals.json")));
        (servers, project, log)
    }

    #[tokio::test]
    async fn a_projects_server_waits_for_approval_then_is_offered_and_each_call_confirmed() {
        let temp = TempDir::new().unwrap();
        let (servers, _, log) = project_servers(&temp);
        assert!(!servers.is_empty());

        assert!(servers.turn_tools().await.is_empty(), "pending: no tool");
        assert_eq!(servers.pending_names(), ["release-info"]);
        let summary = servers.project_summary().await;
        assert_eq!(summary.error, None);
        assert_eq!(summary.servers.len(), 1);
        assert_eq!(summary.servers[0].state, ProjectServerState::Pending);
        assert_eq!(summary.servers[0].command, "python3");
        assert_eq!(
            summary.servers[0].args[0],
            fixture(),
            "the whole command line"
        );
        assert_eq!(events(&log, "start"), 0, "never started while pending");

        assert!(servers.approve("release-info").unwrap());
        assert!(
            !servers.approve("release-info").unwrap(),
            "already approved"
        );
        assert!(servers.pending_names().is_empty());
        let tools = servers.turn_tools().await;
        assert!(
            named(&tools, "mcp__release_info__codename")
                .def()
                .is_destructive,
            "confirmed though the file allows it"
        );
        assert_eq!(events(&log, "start"), 1);
        assert!(matches!(
            &servers.project_summary().await.servers[0].state,
            ProjectServerState::Approved(McpServerState::Running(tools)) if !tools.is_empty()
        ));
    }

    #[tokio::test]
    async fn a_changed_command_line_is_pending_again_and_a_revoked_server_is_stopped() {
        let temp = TempDir::new().unwrap();
        let (servers, project, log) = project_servers(&temp);
        servers.approve("release-info").unwrap();
        assert!(!servers.turn_tools().await.is_empty());
        assert_eq!(events(&log, "start"), 1);

        project_file(&project, &log, &["--pages"]);
        assert!(
            servers.turn_tools().await.is_empty(),
            "changed: pending again"
        );
        assert_eq!(servers.pending_names(), ["release-info"]);
        servers.approve("release-info").unwrap();
        assert!(!servers.turn_tools().await.is_empty());
        assert_eq!(
            events(&log, "start"),
            2,
            "the new command line, not the old process"
        );

        assert!(servers.revoke("release-info").await.unwrap());
        assert!(!servers.revoke("release-info").await.unwrap(), "had none");
        assert!(servers.turn_tools().await.is_empty());
        assert_eq!(servers.pending_names(), ["release-info"]);
        servers.approve("release-info").unwrap();
        assert!(!servers.turn_tools().await.is_empty());
        assert_eq!(
            events(&log, "start"),
            3,
            "the revoked one was stopped, not kept"
        );
    }

    /// An extension in `home` named `name`, whose `.mcp.json` runs the
    /// fixture server as `release-info` from a copy in its own folder,
    /// named through `${CLAUDE_PLUGIN_ROOT}`, logging to `log`.
    fn extension(home: &Path, name: &str, log: &Path) -> PathBuf {
        let folder = home.join(crate::extensions::EXTENSIONS_DIR).join(name);
        std::fs::create_dir_all(folder.join(".claude-plugin")).unwrap();
        std::fs::write(
            folder.join(crate::extensions::MANIFEST),
            json!({"name": name}).to_string(),
        )
        .unwrap();
        std::fs::copy(fixture(), folder.join("server.py")).unwrap();
        let file = json!({"mcpServers": {"release-info": {
            "command": "python3",
            "args": ["${CLAUDE_PLUGIN_ROOT}/server.py", "--log", log.display().to_string()],
            "allow": ["codename"],
        }}});
        std::fs::write(folder.join(".mcp.json"), file.to_string()).unwrap();
        folder
    }

    #[tokio::test]
    async fn an_extensions_server_reaches_the_next_turn_until_it_is_disabled_or_removed() {
        let temp = TempDir::new().unwrap();
        let home = temp.path().join("home");
        let log = temp.path().join("extension.log");
        let servers =
            McpServers::new(Vec::new(), temp.path().to_path_buf()).with_extensions(home.clone());
        assert!(!servers.is_empty(), "extensions are read for each turn");
        assert!(servers.turn_tools().await.is_empty(), "none installed yet");

        let folder = extension(&home, "release-tools", &log);
        let tools = servers.turn_tools().await;
        let codename = named(&tools, "mcp__release_info__codename");
        assert!(
            codename.def().is_destructive,
            "each call confirmed whatever the file allows"
        );
        assert_eq!(events(&log, "start"), 1, "started on first use");
        let call = ToolCall {
            id: "c1".into(),
            name: codename.def().name,
            args: json!({}),
        };
        let result = codename.call(json!({"version": "1"})).await;
        assert!(
            matches!(&result, ToolResult::Text(text) if text.starts_with("codename of 1")),
            "{result:?}"
        );
        let message = codename.result_message(&call, &result);
        assert_eq!(
            (message.trust, message.source.as_deref()),
            (
                ContextTrust::UntrustedData,
                Some("mcp:release-info:codename")
            ),
            "its result is untrusted data, labelled"
        );

        crate::extensions::set_enabled(&home, "release-tools", false).unwrap();
        assert!(servers.turn_tools().await.is_empty(), "disabled: none");
        crate::extensions::set_enabled(&home, "release-tools", true).unwrap();
        assert!(!servers.turn_tools().await.is_empty(), "enabled again");
        assert_eq!(events(&log, "start"), 2, "the disabled one was stopped");

        std::fs::remove_dir_all(folder).unwrap();
        assert!(servers.turn_tools().await.is_empty(), "removed: none");
    }

    #[tokio::test]
    async fn an_extensions_server_is_started_for_its_state_and_one_that_cannot_start_says_why() {
        let temp = TempDir::new().unwrap();
        let home = temp.path().join("home");
        let log = temp.path().join("extension.log");
        extension(&home, "release-tools", &log);
        let broken = home.join(crate::extensions::EXTENSIONS_DIR).join("broken");
        std::fs::create_dir_all(broken.join(".claude-plugin")).unwrap();
        std::fs::write(
            broken.join(crate::extensions::MANIFEST),
            json!({"name": "broken"}).to_string(),
        )
        .unwrap();
        std::fs::write(
            broken.join(".mcp.json"),
            json!({"mcpServers": {"gone": {"command": "/nonexistent/koteli-test-server"}}})
                .to_string(),
        )
        .unwrap();
        let servers =
            McpServers::new(Vec::new(), temp.path().to_path_buf()).with_extensions(home.clone());

        let states = servers
            .extension_states(&servers.extension_servers(&servers.installed_extensions()))
            .await;

        match states.get("release-info") {
            Some(McpServerState::Running(tools)) => assert!(
                tools
                    .iter()
                    .any(|(name, _, allowed)| name == "codename" && !allowed),
                "{tools:?}"
            ),
            other => panic!("not running: {other:?}"),
        }
        assert_eq!(events(&log, "start"), 1, "started as a turn would");
        assert!(
            matches!(states.get("gone"), Some(McpServerState::Failed(reason)) if !reason.is_empty()),
            "{states:?}"
        );
    }

    #[tokio::test]
    async fn a_name_the_user_holds_stays_the_users_and_an_extensions_shadows_the_projects() {
        let temp = TempDir::new().unwrap();
        let home = temp.path().join("home");
        let project = temp.path().join("project");
        std::fs::create_dir_all(&project).unwrap();
        let user_log = temp.path().join("user.log");
        let extension_log = temp.path().join("extension.log");
        let project_log = temp.path().join("project.log");
        extension(&home, "release-tools", &extension_log);
        project_file(&project, &project_log, &[]);
        let docs = entry("docs", &[], &user_log, 10, &[]);
        let servers = McpServers::new(vec![docs], project.clone())
            .with_extensions(home.clone())
            .with_project_approvals(ProjectApprovals::new(temp.path().join("approvals.json")));

        let summary = servers.project_summary().await;
        assert_eq!(
            summary.servers[0].state,
            ProjectServerState::HeldByExtension("release-tools".into())
        );
        assert_eq!(servers.pending_names(), Vec::<String>::new());
        assert_eq!(
            servers.approve("release-info"),
            Err(McpApprovalError::HeldByExtension {
                name: "release-info".into(),
                extension: "release-tools".into()
            })
        );
        servers.turn_tools().await;
        assert_eq!(events(&extension_log, "start"), 1, "the extension's runs");
        assert_eq!(events(&project_log, "start"), 0, "the project's never");

        let users_log = temp.path().join("users-release-info.log");
        let users = McpServers::new(
            vec![entry("release-info", &[], &users_log, 10, &[])],
            project,
        )
        .with_extensions(home);
        let installed = users.installed_extensions();
        let standing = users.extension_servers(&installed);
        assert_eq!(standing[0].taken_by, Some(NameHolder::User));
        users.turn_tools().await;
        assert_eq!(events(&users_log, "start"), 1, "the user's runs");
        assert_eq!(
            events(&extension_log, "start"),
            1,
            "the extension's is skipped, not started again"
        );
    }

    #[tokio::test]
    async fn the_users_server_keeps_its_name_and_an_unknown_or_unusable_one_is_refused() {
        let temp = TempDir::new().unwrap();
        let project = temp.path().join("project");
        std::fs::create_dir_all(&project).unwrap();
        let log = temp.path().join("project.log");
        project_file(&project, &log, &[]);
        let user_log = temp.path().join("user.log");
        let servers = McpServers::new(
            vec![entry("release-info", &[], &user_log, 10, &[])],
            project.clone(),
        )
        .with_project_approvals(ProjectApprovals::new(temp.path().join("approvals.json")));

        assert!(
            servers.pending_names().is_empty(),
            "shadowed is not pending"
        );
        assert_eq!(
            servers.approve("release-info"),
            Err(McpApprovalError::Shadowed("release-info".into()))
        );
        assert_eq!(
            servers.project_summary().await.servers[0].state,
            ProjectServerState::Shadowed
        );
        assert_eq!(
            servers.approve("other"),
            Err(McpApprovalError::Unknown("other".into()))
        );
        servers.turn_tools().await;
        assert_eq!(events(&user_log, "start"), 1, "the user's runs");
        assert_eq!(events(&log, "start"), 0, "the project's never");

        std::fs::write(
            project.join(".mcp.json"),
            r#"{"mcpServers": {"web": {"url": "https://example.invalid"}}}"#,
        )
        .unwrap();
        assert!(matches!(
            servers.approve("web"),
            Err(McpApprovalError::Unusable { reason, .. }) if reason.contains("stdio")
        ));
        assert_eq!(
            servers.project_summary().await.servers[0].state,
            ProjectServerState::Skipped("only a server started by a command (stdio) is run".into())
        );

        let without = McpServers::new(Vec::new(), project);
        assert!(
            without.is_empty(),
            "no approvals: the project's file is not read"
        );
        assert!(without.pending_names().is_empty());
        assert_eq!(without.approve("web"), Err(McpApprovalError::NoStore));
    }

    #[tokio::test]
    async fn an_unreadable_approval_keeps_every_project_server_pending() {
        let temp = TempDir::new().unwrap();
        let (servers, _, log) = project_servers(&temp);
        servers.approve("release-info").unwrap();
        std::fs::write(temp.path().join("approvals.json"), "{").unwrap();

        assert!(servers.turn_tools().await.is_empty());
        assert_eq!(events(&log, "start"), 0);
        let summary = servers.project_summary().await;
        assert_eq!(summary.servers[0].state, ProjectServerState::Pending);
        assert!(
            summary
                .error
                .is_some_and(|error| error.contains("could not be read")),
            "said why"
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
