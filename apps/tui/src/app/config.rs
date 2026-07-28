use std::path::{Path, PathBuf};
use std::sync::Arc;

use kxai_client::DaemonClient;
use kxai_core::chat::ChatBackend;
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
    current_dir.to_path_buf()
}

pub(super) fn resolve_session_kxai_dir(daemon_project_root: Option<&str>) -> PathBuf {
    daemon_project_root
        .map(|root| PathBuf::from(root).join(".kxai"))
        .unwrap_or_else(user_session_kxai_dir)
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

fn user_session_kxai_dir() -> PathBuf {
    if cfg!(windows) {
        if let Some(base) = std::env::var_os("LOCALAPPDATA").or_else(|| std::env::var_os("APPDATA"))
        {
            return PathBuf::from(base).join("kxai").join("tui").join(".kxai");
        }
    } else {
        if let Some(base) = std::env::var_os("XDG_STATE_HOME") {
            return PathBuf::from(base).join("kxai").join("tui").join(".kxai");
        }
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home)
                .join(".local")
                .join("state")
                .join("kxai")
                .join("tui")
                .join(".kxai");
        }
    }

    std::env::temp_dir().join("kxai-tui").join(".kxai")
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
    });
    let chat_config = load_chat_config(Path::new(root_dir)).unwrap_or_default();
    let shell_mode = chat_config
        .agent_shell
        .map(|config| config.mode)
        .unwrap_or_default();
    let mut runtime = kxai_application::chat_tools::per_agent_runtime_with_shell(
        root_dir,
        permissions,
        shell_mode,
        chat_config.agent_sandbox.as_ref(),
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
    fn connected_sessions_use_the_daemon_config_directory() {
        let root = test_dir("session-root");

        assert_eq!(resolve_session_kxai_dir(root.to_str()), root.join(".kxai"));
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
