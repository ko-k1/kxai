use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use kxai_client::DaemonClient;
use kxai_core::chat::ChatBackend;
use kxai_core::repository::{Repository, content_hash, validate_workspace_path};
use kxai_shared::error::RepoError;
use kxai_shared::event::{ChangeProposal, ChangeType, FileChange, FileEntry, RepoSnapshot};
use kxai_shared::id::{CommitId, ProposalId, SnapshotId};
use kxai_shared::task::ToolPermissions;
use tokio::sync::Mutex;

use crate::daemon::{DaemonChatBackend, DaemonHandle, SharedDaemonEndpoint};
use crate::model::chat::AgentType;

const PROJECT_CONFIG: &str = r#"# Project init config — overrides .kxai/ defaults
# Set true to skip confirmation for edit_file, write_file, run_command, and run_agent_task.
allow_destructive = false
"#;
const PROJECT_IGNORE: &str = kxai_infrastructure::tools::DEFAULT_AGENTIGNORE;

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

fn tui_config_path() -> PathBuf {
    platform_config_root().join("kxai").join("tui.toml")
}

fn platform_config_root() -> PathBuf {
    if cfg!(windows) {
        if let Some(base) = std::env::var_os("APPDATA").or_else(|| std::env::var_os("LOCALAPPDATA"))
        {
            return PathBuf::from(base);
        }
    } else {
        if let Some(base) = std::env::var_os("XDG_CONFIG_HOME") {
            return PathBuf::from(base);
        }
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(".config");
        }
    }
    std::env::temp_dir().join("kxai-tui-config")
}

pub(crate) fn initialize_project_config(current_dir: &Path) -> std::io::Result<PathBuf> {
    let koteli_dir = current_dir.join(".koteli");
    std::fs::create_dir_all(&koteli_dir)?;
    write_new_config_file(&koteli_dir.join("koteli.toml"), PROJECT_CONFIG)?;
    write_new_config_file(&koteli_dir.join(".agentignore"), PROJECT_IGNORE)?;
    write_new_config_file(&current_dir.join(".agentignore"), PROJECT_IGNORE)?;
    Ok(koteli_dir)
}

fn write_new_config_file(path: &Path, contents: &str) -> std::io::Result<()> {
    use std::io::Write;

    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
    {
        Ok(mut file) => {
            file.write_all(contents.as_bytes())?;
            file.sync_all()
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error),
    }
}

pub(super) fn resolve_project_root(current_dir: &Path) -> PathBuf {
    kxai_client::discovery::find_project_root(current_dir)
        .unwrap_or_else(|| current_dir.to_path_buf())
}

pub(super) fn resolve_session_kxai_dir(_daemon_project_root: Option<&str>) -> PathBuf {
    user_session_store_dir()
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

fn user_session_store_dir() -> PathBuf {
    if cfg!(windows) {
        if let Some(base) = std::env::var_os("LOCALAPPDATA").or_else(|| std::env::var_os("APPDATA"))
        {
            return PathBuf::from(base)
                .join("kxai")
                .join("tui")
                .join("sessions");
        }
    } else {
        if let Some(base) = std::env::var_os("XDG_STATE_HOME") {
            return PathBuf::from(base)
                .join("kxai")
                .join("tui")
                .join("sessions");
        }
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home)
                .join(".local")
                .join("state")
                .join("kxai")
                .join("tui")
                .join("sessions");
        }
    }

    std::env::temp_dir().join("kxai-tui").join("sessions")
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
                && (name == "target" || name == ".git" || name == "node_modules" || name == ".kxai")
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
) -> Result<kxai_core::tool::AgentToolRuntime, String> {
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
    let mut runtime = kxai_application::chat_tools::per_agent_runtime_with_shell(
        root_dir,
        permissions,
        shell_mode,
        chat_config.agent_sandbox.as_ref(),
        Some(repository),
    )
    .map_err(|error| error.to_string())?;
    if let Some(client) = daemon_client.filter(|_| {
        daemon_project_root
            .is_some_and(|daemon_root| same_directory(Path::new(root_dir), Path::new(daemon_root)))
    }) && permissions.write
    {
        runtime.push_tool(Arc::new(
            kxai_application::chat_tools::DaemonRunAgentTask::new(client),
        ));
    }
    Ok(runtime)
}

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
struct ChatCfg {
    allow_destructive: Option<bool>,
    agent_sandbox: Option<kxai_infrastructure::process::AgentSandboxConfig>,
    agent_shell: Option<kxai_infrastructure::process::AgentShellConfig>,
}

fn load_chat_config(project_root: &Path) -> Option<ChatCfg> {
    let contents = std::fs::read_to_string(project_root.join(".kxai/kxai.toml")).ok()?;
    toml::from_str(&contents).ok()
}

fn same_directory(left: &Path, right: &Path) -> bool {
    let left = std::fs::canonicalize(left).unwrap_or_else(|_| left.to_path_buf());
    let right = std::fs::canonicalize(right).unwrap_or_else(|_| right.to_path_buf());
    left == right
}

fn read_project_cfg(project_root: &Path) -> Option<ProjectCfg> {
    let path = project_root.join(".koteli/koteli.toml");
    let contents = std::fs::read_to_string(path).ok()?;
    toml::from_str(&contents).ok()
}

pub(super) fn resolve_allow_destructive(
    _agent_default: bool,
    project_root: Option<&PathBuf>,
) -> bool {
    let kxai_val = project_root
        .and_then(|pr| load_chat_config(pr))
        .and_then(|c| c.allow_destructive);
    let project_val = project_root
        .and_then(|pr| read_project_cfg(pr))
        .and_then(|c| c.allow_destructive);
    project_val.or(kxai_val).unwrap_or(false)
}

pub(crate) fn persist_allow_destructive(koteli_path: &Path) {
    if let Err(e) = std::fs::create_dir_all(koteli_path) {
        tracing::error!("failed to create koteli dir: {e}");
        return;
    }
    let toml_path = koteli_path.join("koteli.toml");
    let mut cfg = if toml_path.exists() {
        std::fs::read_to_string(&toml_path)
            .ok()
            .and_then(|s| toml::from_str::<ProjectCfg>(&s).ok())
            .unwrap_or_default()
    } else {
        ProjectCfg::default()
    };
    cfg.allow_destructive = Some(true);
    let contents = toml::to_string_pretty(&cfg).unwrap_or_default();
    let _ = std::fs::write(&toml_path, contents);
}

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
struct ProjectCfg {
    allow_destructive: Option<bool>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use kxai_protocol::frame as transport;
    use kxai_protocol::{DaemonEndpoint, RequestEnvelope, ResponseEnvelope, RpcMethod};
    use tokio::net::TcpListener;

    fn test_dir(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "kxai-tui-tools-{name}-{}-{}",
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
            .call(serde_json::json!({ "command": "echo kxai-bash-ok" }))
            .await;

        match result {
            kxai_core::tool::ToolResult::Text(text) => {
                assert!(text.contains("kxai-bash-ok"), "unexpected output: {text}");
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

        assert_eq!(
            resolve_session_kxai_dir(root.to_str()),
            user_session_store_dir()
        );
        assert_eq!(resolve_session_kxai_dir(None), user_session_store_dir());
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
