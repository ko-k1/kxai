use std::path::{Path, PathBuf};
use std::sync::Arc;

use koteli_core::tool::ToolDef;
use koteli_shared::config_dir;
use koteli_shared::task::ToolPermissions;

use crate::daemon::{DaemonHandle, DaemonTurnLauncher, SharedDaemonEndpoint};
use crate::model::chat::{AgentType, TurnLauncher};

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
    koteli_application::daemon::initialize_project_config(current_dir)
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

/// Where `agent_type`'s turns run, plus the model, prompt, and context window
/// they report.
///
/// Turns run in the daemon against `root`; the daemon confines them to its
/// project and runs every tool itself.
pub(super) fn load_agent_launcher(
    agent_type: AgentType,
    daemon: &DaemonHandle,
    daemon_endpoint: SharedDaemonEndpoint,
    root: &str,
) -> (Arc<dyn TurnLauncher>, String, String, Option<u64>) {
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
        Arc::new(DaemonTurnLauncher::new(daemon_endpoint, profile_name, root)),
        model,
        system_prompt,
        context_window,
    )
}

/// Definitions of the tools `agent_type` is offered, for context estimates.
///
/// The daemon builds and runs the real tools; this tab only counts them. A
/// profile's grant decides them, and without a profile the agent type does.
pub(super) fn load_agent_tool_defs(
    agent_type: AgentType,
    root_dir: &str,
    profile_permissions: Option<ToolPermissions>,
) -> Result<Vec<ToolDef>, String> {
    let permissions = profile_permissions.unwrap_or(ToolPermissions {
        read: true,
        write: agent_type.allows_write(),
        bash: agent_type.allows_write(),
        web: true,
    });
    koteli_application::chat_tools::tool_definitions(root_dir, permissions)
        .map_err(|error| error.to_string())
}

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
struct ChatCfg {
    allow_destructive: Option<bool>,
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

    fn names(defs: &[ToolDef]) -> Vec<&str> {
        defs.iter().map(|def| def.name.as_str()).collect()
    }

    #[test]
    fn the_profile_grant_decides_which_tools_are_counted() {
        let root = test_dir("grant");
        std::fs::create_dir_all(&root).unwrap();
        let root_text = root.to_string_lossy();
        let grant = |bash, write| {
            Some(ToolPermissions {
                read: true,
                write,
                bash,
                web: true,
            })
        };

        let with_shell = load_agent_tool_defs(AgentType::Build, &root_text, grant(true, true))
            .expect("definitions never need a configured shell");
        let without_shell =
            load_agent_tool_defs(AgentType::Build, &root_text, grant(false, true)).unwrap();
        let read_only =
            load_agent_tool_defs(AgentType::Build, &root_text, grant(false, false)).unwrap();

        assert!(names(&with_shell).contains(&"bash"));
        assert!(!names(&without_shell).contains(&"bash"));
        for write_tool in ["edit_file", "write_file"] {
            assert!(names(&without_shell).contains(&write_tool));
            assert!(!names(&read_only).contains(&write_tool));
        }
        assert!(names(&read_only).contains(&"read_file"));
        // The daemon offers delegation to turns that may write and execute
        // (validation builds and tests), so the estimate counts it exactly
        // there; the client-side tool stays gone.
        assert!(names(&with_shell).contains(&"run_coding_task"));
        assert!(!names(&without_shell).contains(&"run_coding_task"));
        assert!(!names(&read_only).contains(&"run_coding_task"));
        assert!(!names(&with_shell).contains(&"run_agent_task"));
        // Reading the code graph is reading, so even a read-only turn has it.
        for graph_tool in ["find_symbol", "find_references", "call_graph"] {
            assert!(names(&read_only).contains(&graph_tool), "{graph_tool}");
        }

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn without_a_profile_the_agent_type_decides_write_access() {
        let root = test_dir("no-profile");
        std::fs::create_dir_all(&root).unwrap();
        let root_text = root.to_string_lossy();

        let build = load_agent_tool_defs(AgentType::Build, &root_text, None).unwrap();
        let ask = load_agent_tool_defs(AgentType::Ask, &root_text, None).unwrap();

        assert!(names(&build).contains(&"write_file"));
        assert!(!names(&ask).contains(&"write_file"));

        std::fs::remove_dir_all(root).unwrap();
    }
}
