use std::path::{Path, PathBuf};
use std::sync::Arc;

use koteli_core::chat::ChatConfig;
use koteli_core::tool::ToolDef;

use crate::daemon::{DaemonHandle, SharedDaemonEndpoint};
use crate::model::chat::{AgentType, TurnLauncher};

use super::config::{
    load_agent_launcher, load_agent_tool_defs, resolve_allow_destructive, resolve_project_root,
};

/// Assembled backend/tools/config for one agent tab.
///
/// WHY: the backend → ignore → tools → `ChatConfig` sequence was copied
/// across `switch_active_agent`, `load_chat_session_model`, and
/// `open_chat_with_agent`; a single builder keeps profile/permission/
/// auto-compact handling in one place.
pub(crate) struct ChatRuntime {
    pub(crate) launcher: Arc<dyn TurnLauncher>,
    pub(crate) tool_defs: Vec<ToolDef>,
    pub(crate) config: ChatConfig,
    pub(crate) model_name: String,
    pub(crate) project_root: PathBuf,
    /// A setting the project's files asked for and the TUI refused, to show
    /// the user.
    pub(crate) notice: Option<String>,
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
    let (launcher, model_name, system_prompt, context_window) =
        load_agent_launcher(agent_type, daemon, daemon_endpoint, root);
    let tool_defs = load_agent_tool_defs(
        agent_type,
        root,
        daemon
            .get_agent_profiles()
            .get(agent_type.profile_name())
            .map(|profile| profile.tool_permissions),
    )?;
    let (allow_destructive, notice) = resolve_allow_destructive(Some(&project_root));
    let config = ChatConfig {
        allow_destructive,
        system_prompt,
        context_window,
        auto_compact: daemon.get_auto_compact(),
        auto_compact_threshold: daemon.get_auto_compact_threshold(),
        ..Default::default()
    };
    Ok(ChatRuntime {
        launcher,
        tool_defs,
        config,
        model_name,
        project_root,
        notice,
    })
}
