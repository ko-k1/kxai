use std::path::{Path, PathBuf};
use std::sync::Arc;

use koteli_core::chat::{ChatBackend, ChatConfig};
use koteli_core::tool::AgentToolRuntime;

use crate::daemon::{DaemonHandle, SharedDaemonEndpoint};
use crate::model::chat::AgentType;

use super::config::{
    load_agent_backend, load_agent_tools, resolve_allow_destructive, resolve_project_root,
};

/// Assembled backend/tools/config for one agent tab.
///
/// WHY: the backend → ignore → tools → `ChatConfig` sequence was copied
/// across `switch_active_agent`, `load_chat_session_model`, and
/// `open_chat_with_agent`; a single builder keeps profile/permission/
/// auto-compact handling in one place.
pub(crate) struct ChatRuntime {
    pub(crate) backend: Arc<dyn ChatBackend>,
    pub(crate) tools: AgentToolRuntime,
    pub(crate) config: ChatConfig,
    pub(crate) model_name: String,
    pub(crate) project_root: PathBuf,
}

/// Build the runtime for `agent_type` from daemon state and `root`.
///
/// Returns the tool-loader error as `String` so callers can decide how to
/// surface it (status message vs. silent skip for background restores).
pub(crate) fn build_chat_runtime(
    agent_type: AgentType,
    root: &str,
    daemon: &DaemonHandle,
    daemon_endpoint: SharedDaemonEndpoint,
) -> Result<ChatRuntime, String> {
    let project_root = resolve_project_root(Path::new(root));
    let (backend, model_name, system_prompt, context_window) =
        load_agent_backend(agent_type, daemon, daemon_endpoint);
    let ignore_set = koteli_infrastructure::tools::load_agentignore(&project_root);
    let tools = load_agent_tools(
        agent_type,
        root,
        daemon.daemon_client(),
        daemon.get_project_root(),
        daemon
            .get_agent_profiles()
            .get(agent_type.profile_name())
            .map(|profile| profile.tool_permissions),
        ignore_set,
    )?;
    let allow_destructive =
        resolve_allow_destructive(agent_type.allows_write(), Some(&project_root));
    let config = ChatConfig {
        allow_destructive,
        system_prompt,
        context_window,
        auto_compact: daemon.get_auto_compact(),
        auto_compact_threshold: daemon.get_auto_compact_threshold(),
        ..Default::default()
    };
    Ok(ChatRuntime {
        backend,
        tools,
        config,
        model_name,
        project_root,
    })
}
