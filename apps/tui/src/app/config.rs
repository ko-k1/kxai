use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use kxai_client::DaemonClient;
use kxai_core::chat::ChatBackend;
use tokio::sync::Mutex;

use crate::daemon::DaemonHandle;
use crate::model::chat::AgentType;
pub(super) fn resolve_project_root(current_dir: &Path, daemon: &DaemonHandle) -> PathBuf {
    daemon
        .get_project_root()
        .map(PathBuf::from)
        .or_else(|| kxai_client::discovery::find_project_root(current_dir))
        .unwrap_or_else(|| current_dir.to_path_buf())
}

pub(super) fn resolve_session_kxai_dir(_current_dir: &Path, daemon: &DaemonHandle) -> PathBuf {
    if let Some(project_root) = daemon.get_project_root() {
        return PathBuf::from(project_root).join(".kxai");
    }

    disconnected_session_kxai_dir()
}

pub(super) fn provider_status_message(daemon: &DaemonHandle) -> Option<String> {
    let status = daemon.get_provider_status()?;
    if let Some(message) = &status.last_error_message {
        return Some(format!("LLM {}: {message}", status.state));
    }
    Some(format!("LLM {}: {}", status.state, status.provider))
}

fn disconnected_session_kxai_dir() -> PathBuf {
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
    project_root: &Path,
    daemon: &DaemonHandle,
) -> Option<(Arc<dyn ChatBackend>, String, String)> {
    let profile_name = agent_type.profile_name();
    let daemon_profiles = daemon.get_agent_profiles();

    // Helper: try to create a backend from a provider config, skip "mock"
    let try_backend = |provider: &str,
                       api_key: Option<&str>,
                       model: Option<&str>,
                       base_url: Option<&str>,
                       temperature: f64|
     -> Option<(Arc<dyn ChatBackend>, String, String)> {
        if provider == "mock" {
            return None;
        }
        let resolved_key = api_key
            .map(|s| s.to_string())
            .or_else(|| kxai_infrastructure::llm::provider::resolve_api_key(provider, None))
            .or_else(|| {
                std::env::var("KXAI_LLM_API_KEY")
                    .ok()
                    .filter(|k| !k.is_empty())
            });
        let result = kxai_infrastructure::llm::provider::create_backend(
            provider,
            resolved_key,
            model,
            base_url,
            temperature,
        );
        match result {
            Ok((backend, model)) => Some((
                Arc::new(kxai_infrastructure::chat::SamplingChatBackend(backend)),
                model,
                agent_type.system_prompt().to_string(),
            )),
            Err(_) => None,
        }
    };

    // 1. Try filesystem agent profiles (only when daemon has no cached profiles —
    //    otherwise skip: the daemon already resolved env vars server-side)
    let profiles = if daemon_profiles.is_empty() {
        kxai_infrastructure::agent_profiles::load_agent_profiles(project_root)
    } else {
        HashMap::new()
    };
    if let Some(profile) = profiles.get(profile_name)
        && let Some(result) = try_backend(
            &profile.provider,
            Some(&profile.api_key),
            Some(&profile.model),
            profile.base_url.as_deref(),
            profile.temperature,
        )
    {
        return Some(result);
    }

    // 2. Try daemon cached profiles (loaded from daemon's project_root agents.toml)
    if let Some(profile) = daemon_profiles.get(profile_name)
        && let Some(result) = try_backend(
            &profile.provider,
            Some(&profile.api_key),
            Some(&profile.model),
            profile.base_url.as_deref(),
            profile.temperature,
        )
    {
        return Some(result);
    }

    // 3. Fall back to kxai.toml config
    if let Some(cfg) = load_chat_config(project_root)
        && let Some(provider) = cfg.llm_provider.as_deref()
        && let Some(result) = try_backend(
            provider,
            cfg.llm_api_key.as_deref(),
            cfg.llm_model.as_deref(),
            cfg.llm_base_url.as_deref(),
            cfg.llm_temperature.unwrap_or(0.7),
        )
    {
        return Some(result);
    }

    // 4. Fall back to daemon's own provider config (CLI arg or file_config)
    if let Some(provider) = daemon.get_llm_provider()
        && let Some(result) = try_backend(
            provider,
            daemon.get_llm_api_key(),
            daemon.get_llm_model(),
            daemon.get_llm_base_url(),
            daemon.get_llm_temperature().unwrap_or(0.7),
        )
    {
        return Some(result);
    }

    tracing::info!(
        "all 4 fallback attempts failed — no LLM backend available for '{profile_name}'"
    );
    None
}

fn load_chat_config(project_root: &Path) -> Option<ChatCfg> {
    let contents = std::fs::read_to_string(project_root.join(".kxai/kxai.toml")).ok()?;
    toml::from_str(&contents).ok()
}

pub(super) fn load_agent_tools(
    agent_type: AgentType,
    root_dir: &str,
    daemon_client: Option<Arc<Mutex<DaemonClient>>>,
    ignore_set: Option<globset::GlobSet>,
) -> Vec<Arc<dyn kxai_core::tool::Tool>> {
    if let Some(client) = daemon_client {
        kxai_infrastructure::chat_tools::tools_with_daemon_agent(
            root_dir,
            agent_type.allows_write(),
            client,
            ignore_set,
        )
    } else {
        kxai_infrastructure::chat_tools::per_agent_tools(
            root_dir,
            agent_type.allows_write(),
            agent_type.allows_command(),
            ignore_set,
        )
    }
}

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
struct ChatCfg {
    llm_provider: Option<String>,
    llm_api_key: Option<String>,
    llm_model: Option<String>,
    llm_base_url: Option<String>,
    llm_temperature: Option<f64>,
    allow_destructive: Option<bool>,
}

fn read_project_cfg(project_root: &Path) -> Option<ProjectCfg> {
    let path = project_root.join("koteli/koteli.toml");
    let contents = std::fs::read_to_string(path).ok()?;
    toml::from_str(&contents).ok()
}

pub(super) fn resolve_allow_destructive(
    agent_default: bool,
    project_root: Option<&PathBuf>,
) -> bool {
    let kxai_val = project_root
        .and_then(|pr| load_chat_config(pr))
        .and_then(|c| c.allow_destructive);
    let project_val = project_root
        .and_then(|pr| read_project_cfg(pr))
        .and_then(|c| c.allow_destructive);
    project_val.or(kxai_val).unwrap_or(agent_default)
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
