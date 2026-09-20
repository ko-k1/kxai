use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use koteli_client::DaemonClient;
use koteli_core::chat::ChatBackend;
use koteli_core::repository::{Repository, content_hash, validate_workspace_path};
use koteli_shared::config_dir;
use koteli_shared::error::RepoError;
use koteli_shared::event::{ChangeProposal, ChangeType, FileChange, FileEntry, RepoSnapshot};
use koteli_shared::id::{CommitId, ProposalId, SnapshotId};
use koteli_shared::task::ToolPermissions;
use tokio::sync::Mutex;

use crate::daemon::{DaemonChatBackend, DaemonHandle, SharedDaemonEndpoint};
use crate::model::chat::AgentType;

pub(crate) const MIN_RENDER_FPS: u16 = 10;
pub(crate) const MAX_RENDER_FPS: u16 = 240;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SynchronizedOutputMode {
    Auto,
    On,
    Off,
}

impl SynchronizedOutputMode {
    pub(crate) fn next(self) -> Self {
        match self {
            Self::Auto => Self::On,
            Self::On => Self::Off,
            Self::Off => Self::Auto,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::On => "On",
            Self::Off => "Off",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RenderPreferences {
    pub fps: u16,
    pub synchronized_output: SynchronizedOutputMode,
}

impl Default for RenderPreferences {
    fn default() -> Self {
        Self {
            fps: 60,
            synchronized_output: SynchronizedOutputMode::Auto,
        }
    }
}

impl RenderPreferences {
    pub(crate) fn validate(self) -> Result<Self, String> {
        if !(MIN_RENDER_FPS..=MAX_RENDER_FPS).contains(&self.fps) {
            return Err(format!(
                "render FPS must be in {MIN_RENDER_FPS}..={MAX_RENDER_FPS}, got {}",
                self.fps
            ));
        }
        Ok(self)
    }
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct TuiConfig {
    render: RenderPreferences,
}

pub(crate) fn load_render_preferences() -> RenderPreferences {
    static INVALID_CONFIG_WARNING: std::sync::Once = std::sync::Once::new();

    let path = tui_config_path();
    match load_render_preferences_from(&path) {
        Ok(preferences) => preferences,
        Err(error) => {
            INVALID_CONFIG_WARNING.call_once(|| {
                tracing::warn!(
                    path = %path.display(),
                    %error,
                    "invalid TUI render configuration; using defaults"
                );
            });
            RenderPreferences::default()
        }
    }
}

pub(crate) fn persist_render_preferences(preferences: &RenderPreferences) -> Result<(), String> {
    persist_render_preferences_to(&tui_config_path(), preferences)
}

fn load_render_preferences_from(path: &Path) -> Result<RenderPreferences, String> {
    let contents = match std::fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(RenderPreferences::default());
        }
        Err(error) => return Err(format!("could not read configuration: {error}")),
    };
    let config = toml::from_str::<TuiConfig>(&contents)
        .map_err(|error| format!("could not parse configuration: {error}"))?;
    config.render.validate()
}

fn persist_render_preferences_to(
    path: &Path,
    preferences: &RenderPreferences,
) -> Result<(), String> {
    preferences.validate()?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("could not create config directory: {error}"))?;
    }
    let contents = toml::to_string_pretty(&TuiConfig {
        render: *preferences,
    })
    .map_err(|error| format!("could not encode configuration: {error}"))?;
    std::fs::write(path, contents)
        .map_err(|error| format!("could not save {}: {error}", path.display()))
}

/// The user's TUI settings file.
fn tui_config_path() -> PathBuf {
    user_dir().join("tui.toml")
}

/// The TUI's own directory: `~/.koteli` on every platform.
///
/// One location, whatever the operating system, so settings written on one
/// machine are found on the next and there is a single place to look when a
/// preference does not stick. A missing home directory leaves nowhere durable
/// to write, so the session falls back to a temporary copy rather than failing.
fn user_dir() -> PathBuf {
    config_dir::home().unwrap_or_else(|| std::env::temp_dir().join(config_dir::DIR_NAME))
}

/// Create the project's `.koteli` with the same templates the daemon writes.
///
/// WHY: `/init` used to write a three-line `koteli.toml` of its own, so a
/// project initialized from the TUI documented none of the settings a project
/// initialized any other way did. One generator, one set of contents.
pub(crate) fn initialize_project_config(current_dir: &Path) -> std::io::Result<PathBuf> {
    koteli_infrastructure::agent_profiles::generate_project_config_template(current_dir)?;
    Ok(config_dir::project(current_dir))
}

pub(super) fn resolve_project_root(current_dir: &Path) -> PathBuf {
    koteli_client::discovery::find_project_root(current_dir)
        .unwrap_or_else(|| current_dir.to_path_buf())
}

/// The directory the session store lives in, whatever project is open.
///
/// Sessions follow the user, not the checkout: the same history is there
/// whichever directory the TUI is started from, and a project never gains a
/// `.koteli` just because someone chatted in it.
pub(super) fn resolve_session_koteli_dir(_daemon_project_root: Option<&str>) -> PathBuf {
    user_dir()
}

/// Where the chat's `web_fetch` keeps cached responses.
///
/// A project's `.koteli` belongs to the daemon, and chatting in a directory
/// that has no daemon must not create one. Cached pages therefore live beside
/// the sessions they were read for, in the user's own directory.
fn web_cache_dir() -> PathBuf {
    user_dir().join("web-cache")
}

pub(super) fn provider_status_message(
    daemon: &DaemonHandle,
    active_profile: Option<&str>,
) -> Option<String> {
    let status = active_profile
        .and_then(|profile| daemon.get_profile_provider_status(profile))
        .or_else(|| daemon.get_provider_status())?;
    if let Some(message) = &status.last_error_message {
        return Some(format!("LLM {}: {message}", status.state));
    }
    Some(format!("LLM {}: {}", status.state, status.provider))
}

pub(super) fn load_agent_backend(
    agent_type: AgentType,
    daemon: &DaemonHandle,
    daemon_endpoint: SharedDaemonEndpoint,
) -> (Arc<dyn ChatBackend>, String, String, Option<u64>) {
    let profile_name = agent_type.profile_name();
    let profile = daemon.get_agent_profiles().get(profile_name);
    let model = profile
        .map(|profile| profile.model.clone())
        .or_else(|| daemon.get_llm_model().map(str::to_owned))
        .unwrap_or_else(|| "daemon".into());
    let context_window = profile
        .and_then(|profile| profile.context_window)
        .or_else(|| daemon.get_context_window());
    let system_prompt = agent_type.system_prompt().to_string();
    (
        Arc::new(DaemonChatBackend::new(daemon_endpoint, profile_name)),
        model,
        system_prompt,
        context_window,
    )
}

#[derive(Debug)]
pub(super) struct DirectRepository {
    root: PathBuf,
    snapshots: std::sync::RwLock<std::collections::HashMap<SnapshotId, DirectSnapshot>>,
    proposals: std::sync::RwLock<std::collections::HashMap<ProposalId, ChangeProposal>>,
}

#[derive(Debug, Clone, Default)]
struct DirectSnapshot {
    files: std::collections::HashMap<String, (PathBuf, Vec<u8>)>,
}

impl DirectRepository {
    pub(super) fn new(root: PathBuf) -> Self {
        Self {
            root,
            snapshots: std::sync::RwLock::new(std::collections::HashMap::new()),
            proposals: std::sync::RwLock::new(std::collections::HashMap::new()),
        }
    }

    fn in_scope(path: &Path, scope: &[PathBuf]) -> bool {
        if scope.is_empty() {
            return true;
        }
        scope
            .iter()
            .any(|target| path == target.as_path() || path.starts_with(target.as_path()))
    }

    fn snapshot_paths(&self, scope: &[PathBuf]) -> std::collections::HashMap<PathBuf, Vec<u8>> {
        let mut files = std::collections::HashMap::new();
        let root = self.root.clone();
        for entry in walkdir::WalkDir::new(&root).into_iter().flatten() {
            if !entry.path().is_file() {
                continue;
            }
            if let Ok(relative) = entry.path().strip_prefix(&root) {
                if relative.as_os_str().is_empty() {
                    continue;
                }
                if !Self::in_scope(relative, scope) {
                    continue;
                }
                if Self::should_skip(relative) {
                    continue;
                }
                if let Ok(data) = std::fs::read(entry.path()) {
                    files.insert(relative.to_path_buf(), data);
                }
            }
        }
        files
    }

    fn should_skip(path: &Path) -> bool {
        let components: Vec<_> = path.components().collect();
        for component in &components {
            if let Some(name) = component.as_os_str().to_str()
                && (name == "target"
                    || name == ".git"
                    || name == "node_modules"
                    || name == ".koteli")
            {
                return true;
            }
        }
        false
    }
}

#[async_trait]
impl Repository for DirectRepository {
    async fn read_file(&self, path: &Path) -> Result<Vec<u8>, RepoError> {
        let path = validate_workspace_path(path)?;
        let full = self.root.join(&path);
        // Windows reports reading a directory as "Access is denied", which misleads the model.
        if full.is_dir() {
            return Err(RepoError::InvalidPath {
                path,
                reason: "path is a directory, not a file; use search_files to list its contents"
                    .into(),
            });
        }
        std::fs::read(&full).map_err(|error| RepoError::Io {
            operation: "read_file".into(),
            path: full,
            reason: error.to_string(),
        })
    }

    async fn write_file(&self, path: &Path, content: &[u8]) -> Result<(), RepoError> {
        let path = validate_workspace_path(path)?;
        let full = self.root.join(&path);
        if let Some(parent) = full.parent() {
            std::fs::create_dir_all(parent).map_err(|error| RepoError::Io {
                operation: "write_file".into(),
                path: full.clone(),
                reason: error.to_string(),
            })?;
        }
        std::fs::write(&full, content).map_err(|error| RepoError::Io {
            operation: "write_file".into(),
            path: full,
            reason: error.to_string(),
        })
    }

    async fn snapshot(&self, scope: &[PathBuf]) -> Result<RepoSnapshot, RepoError> {
        let files = self.snapshot_paths(scope);
        let id = SnapshotId::new();
        let mut file_map = std::collections::HashMap::new();
        for (path, content) in &files {
            let key = path.to_string_lossy().to_string();
            file_map.insert(
                key.clone(),
                FileEntry {
                    hash: content_hash(content),
                    size: content.len() as u64,
                },
            );
        }
        let snapshot = DirectSnapshot {
            files: files
                .into_iter()
                .map(|(k, v)| (k.to_string_lossy().to_string(), (k, v)))
                .collect(),
        };
        self.snapshots.write().unwrap().insert(id, snapshot);
        Ok(RepoSnapshot {
            id,
            parent: None,
            files: file_map,
        })
    }

    async fn propose_change(&self, proposal: ChangeProposal) -> Result<(), RepoError> {
        let mut proposals = self.proposals.write().unwrap();
        proposals.insert(proposal.id, proposal);
        Ok(())
    }

    async fn commit(&self, proposal_id: ProposalId) -> Result<CommitId, RepoError> {
        let proposal = {
            let proposals = self.proposals.read().unwrap();
            proposals
                .get(&proposal_id)
                .cloned()
                .ok_or_else(|| RepoError::Io {
                    operation: "commit".into(),
                    path: PathBuf::new(),
                    reason: format!("proposal {proposal_id} not found"),
                })?
        };
        let _snapshots = self.snapshots.read().unwrap();
        let _snapshot =
            _snapshots
                .get(&proposal.based_on_snapshot)
                .ok_or_else(|| RepoError::Io {
                    operation: "commit".into(),
                    path: PathBuf::new(),
                    reason: format!("snapshot {} not found", proposal.based_on_snapshot),
                })?;
        let mut seen = std::collections::HashSet::new();
        for change in &proposal.changes {
            let path = PathBuf::from(&change.path);
            let full = self.root.join(&path);
            if !seen.insert(path.clone()) {
                return Err(RepoError::InvalidPath {
                    path,
                    reason: "duplicate path in proposal".into(),
                });
            }
            match change.change_type {
                ChangeType::Create => {
                    if full.exists() {
                        return Err(RepoError::MergeConflict {
                            path,
                            details: "create target already exists".into(),
                        });
                    }
                    if let Some(parent) = full.parent() {
                        std::fs::create_dir_all(parent).map_err(|error| RepoError::Io {
                            operation: "commit".into(),
                            path: full.clone(),
                            reason: error.to_string(),
                        })?;
                    }
                    std::fs::write(&full, &change.new_content).map_err(|error| RepoError::Io {
                        operation: "commit".into(),
                        path: full,
                        reason: error.to_string(),
                    })?;
                }
                ChangeType::Modify => {
                    if !full.is_file() {
                        return Err(RepoError::MergeConflict {
                            path,
                            details: "modify target missing".into(),
                        });
                    }
                    let current = std::fs::read(&full).map_err(|error| RepoError::Io {
                        operation: "commit".into(),
                        path: full.clone(),
                        reason: error.to_string(),
                    })?;
                    let actual_hash = content_hash(&current);
                    if let Some(expected) = &change.old_hash
                        && actual_hash != *expected
                    {
                        return Err(RepoError::MergeConflict {
                            path,
                            details: format!(
                                "content changed since snapshot (expected {expected}, found {actual_hash})"
                            ),
                        });
                    }
                    std::fs::write(&full, &change.new_content).map_err(|error| RepoError::Io {
                        operation: "commit".into(),
                        path: full,
                        reason: error.to_string(),
                    })?;
                }
                ChangeType::Delete => {
                    if !full.is_file() {
                        return Err(RepoError::MergeConflict {
                            path,
                            details: "delete target missing".into(),
                        });
                    }
                    let current = std::fs::read(&full).map_err(|error| RepoError::Io {
                        operation: "commit".into(),
                        path: full.clone(),
                        reason: error.to_string(),
                    })?;
                    let actual_hash = content_hash(&current);
                    if let Some(expected) = &change.old_hash
                        && actual_hash != *expected
                    {
                        return Err(RepoError::MergeConflict {
                            path,
                            details: format!(
                                "content changed since snapshot (expected {expected}, found {actual_hash})"
                            ),
                        });
                    }
                    std::fs::remove_file(&full).map_err(|error| RepoError::Io {
                        operation: "commit".into(),
                        path: full,
                        reason: error.to_string(),
                    })?;
                }
                ChangeType::Rename => {
                    return Err(RepoError::Io {
                        operation: "commit".into(),
                        path: PathBuf::new(),
                        reason: "rename not supported in direct repository".into(),
                    });
                }
            }
        }
        Ok(CommitId::new())
    }

    async fn rollback(&self, snapshot_id: RepoSnapshot) -> Result<(), RepoError> {
        let snapshot = {
            let snapshots = self.snapshots.read().unwrap();
            snapshots
                .get(&snapshot_id.id)
                .cloned()
                .ok_or_else(|| RepoError::InvalidPath {
                    path: PathBuf::new(),
                    reason: format!("snapshot {} not found", snapshot_id.id),
                })?
        };
        let root = self.root.clone();
        for entry in std::fs::read_dir(&root).map_err(|error| RepoError::Io {
            operation: "rollback".into(),
            path: root.clone(),
            reason: error.to_string(),
        })? {
            let entry = entry.map_err(|error| RepoError::Io {
                operation: "rollback".into(),
                path: root.clone(),
                reason: error.to_string(),
            })?;
            let path = entry.path();
            let relative = path
                .strip_prefix(&root)
                .map_err(|_| RepoError::InvalidPath {
                    path: path.clone(),
                    reason: "failed to compute relative path".into(),
                })?;
            let rel_str = relative.to_string_lossy();
            if !snapshot.files.contains_key(rel_str.as_ref()) {
                std::fs::remove_file(&path).map_err(|error| RepoError::Io {
                    operation: "rollback".into(),
                    path: path.clone(),
                    reason: error.to_string(),
                })?;
            }
        }
        for (_key, (path, content)) in snapshot.files {
            let full = self.root.join(&path);
            if let Some(parent) = full.parent() {
                std::fs::create_dir_all(parent).map_err(|error| RepoError::Io {
                    operation: "rollback".into(),
                    path: full.clone(),
                    reason: error.to_string(),
                })?;
            }
            std::fs::write(&full, content).map_err(|error| RepoError::Io {
                operation: "rollback".into(),
                path: full,
                reason: error.to_string(),
            })?;
        }
        Ok(())
    }

    async fn exists(&self, path: &Path) -> Result<bool, RepoError> {
        let path = validate_workspace_path(path)?;
        let full = self.root.join(&path);
        Ok(full.exists())
    }

    async fn glob(&self, pattern: &str) -> Result<Vec<PathBuf>, RepoError> {
        let globber = globset::Glob::new(pattern)
            .map_err(|e| RepoError::InvalidGlobPattern(e.to_string()))?;
        let matcher = globber.compile_matcher();
        let mut paths = Vec::new();
        let root = self.root.clone();
        let entries = walkdir::WalkDir::new(&root)
            .into_iter()
            .filter_entry(|entry| {
                entry
                    .path()
                    .strip_prefix(&root)
                    .is_ok_and(|relative| !Self::should_skip(relative))
            })
            .flatten();
        // Callers such as the workspace shell read every match, so the contract
        // matches `FilesystemRepository::glob`: regular files with valid paths only.
        for entry in entries {
            if !entry.file_type().is_file() {
                continue;
            }
            let Ok(relative) = entry.path().strip_prefix(&root) else {
                continue;
            };
            if validate_workspace_path(relative).is_err() {
                continue;
            }
            if matcher.is_match(relative) {
                paths.push(relative.to_path_buf());
            }
        }
        paths.sort();
        Ok(paths)
    }

    async fn diff(&self, from: &SnapshotId, to: &SnapshotId) -> Result<Vec<FileChange>, RepoError> {
        let snapshots = self.snapshots.read().unwrap();
        let from_snap = snapshots.get(from).ok_or_else(|| RepoError::InvalidPath {
            path: PathBuf::new(),
            reason: format!("snapshot {from} not found"),
        })?;
        let to_snap = snapshots.get(to).ok_or_else(|| RepoError::InvalidPath {
            path: PathBuf::new(),
            reason: format!("snapshot {to} not found"),
        })?;
        let mut changes = Vec::new();
        let all_keys: std::collections::HashSet<_> =
            from_snap.files.keys().chain(to_snap.files.keys()).collect();
        for key in all_keys {
            let from_entry = from_snap.files.get(key).map(|(_, c)| c);
            let to_entry = to_snap.files.get(key).map(|(_, c)| c);
            match (from_entry, to_entry) {
                (None, Some(content)) => {
                    changes.push(FileChange {
                        path: key.clone(),
                        old_hash: None,
                        new_content: content.clone(),
                        change_type: ChangeType::Create,
                    });
                }
                (Some(_), None) => {
                    changes.push(FileChange {
                        path: key.clone(),
                        old_hash: from_entry.map(|c| content_hash(c)),
                        new_content: Vec::new(),
                        change_type: ChangeType::Delete,
                    });
                }
                (Some(old_content), Some(new_content))
                    if content_hash(old_content.as_slice())
                        != content_hash(new_content.as_slice()) =>
                {
                    changes.push(FileChange {
                        path: key.clone(),
                        old_hash: Some(content_hash(old_content.as_slice())),
                        new_content: new_content.clone(),
                        change_type: ChangeType::Modify,
                    });
                }
                _ => {}
            }
        }
        Ok(changes)
    }
}

pub(super) fn load_agent_tools(
    agent_type: AgentType,
    root_dir: &str,
    daemon_client: Option<Arc<Mutex<DaemonClient>>>,
    daemon_project_root: Option<&str>,
    profile_permissions: Option<ToolPermissions>,
    _ignore_set: Option<globset::GlobSet>,
) -> Result<koteli_core::tool::AgentToolRuntime, String> {
    let permissions = profile_permissions.unwrap_or(ToolPermissions {
        read: true,
        write: agent_type.allows_write(),
        bash: agent_type.allows_write(),
        web: true,
    });
    let chat_config = load_chat_config(Path::new(root_dir)).unwrap_or_default();
    let shell_mode = chat_config
        .agent_shell
        .map(|config| config.mode)
        .unwrap_or_default();
    let repository: Arc<dyn Repository> =
        Arc::new(DirectRepository::new(Path::new(root_dir).to_path_buf()));
    let web_cache_dir = web_cache_dir();
    let mut runtime = koteli_application::chat_tools::per_agent_runtime_with_shell(
        root_dir,
        permissions,
        shell_mode,
        chat_config.agent_sandbox.as_ref(),
        Some(repository),
        Some(&web_cache_dir),
    )
    .map_err(|error| error.to_string())?;
    if let Some(client) = daemon_client.filter(|_| {
        daemon_project_root
            .is_some_and(|daemon_root| same_directory(Path::new(root_dir), Path::new(daemon_root)))
    }) && permissions.write
    {
        runtime.push_tool(Arc::new(
            koteli_application::chat_tools::DaemonRunAgentTask::new(client),
        ));
    }
    Ok(runtime)
}

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
struct ChatCfg {
    allow_destructive: Option<bool>,
    agent_sandbox: Option<koteli_infrastructure::process::AgentSandboxConfig>,
    agent_shell: Option<koteli_infrastructure::process::AgentShellConfig>,
}

/// Chat settings from `koteli.toml`: the user's defaults, then the project's.
///
/// Merged by top-level key exactly as the daemon merges the same file, so one
/// file and one rule explain the settings a client and the daemon each read.
fn load_chat_config(project_root: &Path) -> Option<ChatCfg> {
    let mut merged = toml::value::Table::new();
    for path in config_dir::config_files(project_root) {
        if let Ok(contents) = std::fs::read_to_string(&path)
            && let Ok(table) = toml::from_str::<toml::value::Table>(&contents)
        {
            merged.extend(table);
        }
    }
    toml::Value::Table(merged).try_into().ok()
}

fn same_directory(left: &Path, right: &Path) -> bool {
    let left = std::fs::canonicalize(left).unwrap_or_else(|_| left.to_path_buf());
    let right = std::fs::canonicalize(right).unwrap_or_else(|_| right.to_path_buf());
    left == right
}

pub(super) fn resolve_allow_destructive(
    _agent_default: bool,
    project_root: Option<&PathBuf>,
) -> bool {
    project_root
        .and_then(|root| load_chat_config(root))
        .and_then(|cfg| cfg.allow_destructive)
        .unwrap_or(false)
}

pub(crate) fn persist_allow_destructive(koteli_path: &Path) {
    if let Err(e) = std::fs::create_dir_all(koteli_path) {
        tracing::error!("failed to create koteli dir: {e}");
        return;
    }
    let toml_path = koteli_path.join(config_dir::CONFIG_FILE);
    // Edit the table in place: `koteli.toml` also holds the provider, model,
    // and sandbox settings, and answering one prompt must not erase them.
    let mut cfg = std::fs::read_to_string(&toml_path)
        .ok()
        .and_then(|contents| toml::from_str::<toml::value::Table>(&contents).ok())
        .unwrap_or_default();
    cfg.insert("allow_destructive".into(), toml::Value::Boolean(true));
    match toml::to_string_pretty(&toml::Value::Table(cfg)) {
        Ok(contents) => {
            if let Err(e) = std::fs::write(&toml_path, contents) {
                tracing::error!("failed to write {}: {e}", toml_path.display());
            }
        }
        Err(e) => tracing::error!("failed to serialize {}: {e}", toml_path.display()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use koteli_protocol::frame as transport;
    use koteli_protocol::{DaemonEndpoint, RequestEnvelope, ResponseEnvelope, RpcMethod};
    use tokio::net::TcpListener;

    fn test_dir(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "koteli-tools-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ))
    }

    #[tokio::test]
    async fn direct_repository_read_file_rejects_directory_with_clear_reason() {
        let root = test_dir("read-directory");
        std::fs::create_dir_all(root.join("temp")).unwrap();
        let repo = DirectRepository::new(root.clone());

        let error = repo.read_file(Path::new("temp")).await.unwrap_err();

        assert!(
            error.to_string().contains("is a directory"),
            "unexpected error: {error}"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn direct_repository_glob_returns_only_readable_files() {
        let root = test_dir("glob-files");
        std::fs::create_dir_all(root.join("src/nested")).unwrap();
        std::fs::write(root.join("src/lib.rs"), b"lib").unwrap();
        std::fs::write(root.join("src/nested/mod.rs"), b"mod").unwrap();
        let repo = DirectRepository::new(root.clone());

        let paths = repo.glob("**/*").await.unwrap();

        assert_eq!(
            paths,
            vec![
                PathBuf::from("src/lib.rs"),
                PathBuf::from("src/nested/mod.rs")
            ]
        );
        for path in &paths {
            repo.read_file(path).await.unwrap();
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn bash_tool_runs_in_project_with_subdirectories() {
        let root = test_dir("bash-subdirectories");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/lib.rs"), b"lib").unwrap();
        let tools = load_agent_tools(
            AgentType::Build,
            &root.to_string_lossy(),
            None,
            None,
            Some(ToolPermissions {
                read: true,
                write: true,
                bash: true,
                web: true,
            }),
            None,
        )
        .unwrap();
        let bash = tools.iter().find(|tool| tool.def().name == "bash").unwrap();

        let result = bash
            .call(serde_json::json!({ "command": "echo koteli-bash-ok" }))
            .await;

        match result {
            koteli_core::tool::ToolResult::Text(text) => {
                assert!(text.contains("koteli-bash-ok"), "unexpected output: {text}");
            }
            other => panic!("bash failed: {other:?}"),
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn render_preferences_default_when_configuration_is_missing() {
        let root = test_dir("render-default");
        assert_eq!(
            load_render_preferences_from(&root.join("missing.toml")).unwrap(),
            RenderPreferences::default()
        );
    }

    #[test]
    fn render_preferences_round_trip_custom_fps() {
        let root = test_dir("render-round-trip");
        let path = root.join("tui.toml");
        let preferences = RenderPreferences {
            fps: 73,
            synchronized_output: SynchronizedOutputMode::On,
        };

        persist_render_preferences_to(&path, &preferences).unwrap();
        assert_eq!(load_render_preferences_from(&path).unwrap(), preferences);
        let contents = std::fs::read_to_string(&path).unwrap();
        assert!(contents.contains("[render]"));
        assert!(contents.contains("fps = 73"));
        assert!(contents.contains("synchronized_output = \"on\""));

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn malformed_and_out_of_range_render_preferences_are_rejected() {
        let root = test_dir("render-errors");
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("tui.toml");

        std::fs::write(&path, "[render]\nfps = \"fast\"\n").unwrap();
        assert!(load_render_preferences_from(&path).is_err());

        std::fs::write(
            &path,
            "[render]\nfps = 241\nsynchronized_output = \"auto\"\n",
        )
        .unwrap();
        assert!(load_render_preferences_from(&path).is_err());
        assert!(
            persist_render_preferences_to(
                &path,
                &RenderPreferences {
                    fps: 9,
                    synchronized_output: SynchronizedOutputMode::Off,
                }
            )
            .is_err()
        );

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn connected_sessions_use_the_global_session_directory() {
        let root = test_dir("session-root");

        assert_eq!(resolve_session_koteli_dir(root.to_str()), user_dir());
        assert_eq!(resolve_session_koteli_dir(None), user_dir());
    }

    #[test]
    fn the_web_cache_stays_in_the_tui_store_and_out_of_the_project() {
        let cache = web_cache_dir();

        // The project's `.koteli` is the daemon's to create; a client reading a
        // page in a directory without a daemon must not bring one into being,
        // so its cache sits in the user's own store instead.
        assert!(cache.starts_with(user_dir()));
        let project = std::env::current_dir().unwrap();
        assert!(
            !cache.starts_with(&project),
            "cache belongs outside the project: {}",
            cache.display()
        );
    }

    #[test]
    fn profile_without_execute_permission_omits_run_command() {
        let root = test_dir("no-execute");
        std::fs::create_dir_all(&root).unwrap();
        let tools = load_agent_tools(
            AgentType::Build,
            &root.to_string_lossy(),
            None,
            None,
            Some(ToolPermissions {
                read: true,
                write: true,
                bash: false,
                web: true,
            }),
            None,
        )
        .unwrap();

        assert!(tools.iter().all(|tool| tool.def().name != "bash"));
        assert!(tools.iter().any(|tool| tool.def().name == "read_file"));
        assert!(tools.iter().any(|tool| tool.def().name == "edit_file"));
        assert!(tools.iter().any(|tool| tool.def().name == "write_file"));

        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn daemon_task_tool_is_only_added_for_the_same_root() {
        let local_root = test_dir("local");
        let other_root = test_dir("other");
        std::fs::create_dir_all(&local_root).unwrap();
        std::fs::create_dir_all(&other_root).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let request: RequestEnvelope =
                serde_json::from_value(transport::recv_frame(&mut stream).await.unwrap().unwrap())
                    .unwrap();
            assert_eq!(request.method, RpcMethod::DaemonStatus.as_str());
            transport::send_frame(
                &mut stream,
                &ResponseEnvelope::ok(
                    request.id,
                    serde_json::json!({
                        "running_tasks": 0,
                        "queued_tasks": 0,
                        "total_events": 0,
                        "uptime_secs": 0,
                    }),
                ),
            )
            .await
            .unwrap();
        });
        let client = DaemonClient::connect_endpoint(DaemonEndpoint::loopback(port))
            .await
            .unwrap();
        let client = Arc::new(Mutex::new(client));
        let local = local_root.to_string_lossy();

        let different = load_agent_tools(
            AgentType::Build,
            &local,
            Some(client.clone()),
            Some(&other_root.to_string_lossy()),
            None,
            None,
        )
        .unwrap();
        assert!(
            different
                .iter()
                .all(|tool| tool.def().name != "run_agent_task")
        );

        let same = load_agent_tools(
            AgentType::Build,
            &local,
            Some(client.clone()),
            Some(&local),
            None,
            None,
        )
        .unwrap();
        assert!(same.iter().any(|tool| tool.def().name == "run_agent_task"));

        let read_only = load_agent_tools(
            AgentType::Build,
            &local,
            Some(client),
            Some(&local),
            Some(ToolPermissions {
                read: true,
                write: false,
                bash: false,
                web: true,
            }),
            None,
        )
        .unwrap();
        assert!(
            read_only
                .iter()
                .all(|tool| tool.def().name != "run_agent_task")
        );

        server.await.unwrap();
        let _ = std::fs::remove_dir_all(local_root);
        let _ = std::fs::remove_dir_all(other_root);
    }
}
