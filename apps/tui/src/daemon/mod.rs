mod actions;
mod chat;
mod connect;
mod conversation;
mod endpoint;
mod events;
mod ledger;
mod service;

pub use chat::DaemonChatBackend;
pub(crate) use chat::{
    DaemonTurnLauncher, LiveChatObservation, LiveLink, cancel_live_conversation,
    observe_live_conversation,
};
pub(crate) use conversation::{
    ConversationEdit, Forked, MemoryAnswer, MemoryAsk, approve_mcp, edit_daemon_conversation,
    fork_session, list_daemon_conversations, list_daemon_models, list_extensions, list_mcp,
    list_skills, read_stored_conversation, session_permissions, side_question, taught_memory,
};
pub use endpoint::SharedDaemonEndpoint;
pub use ledger::ChatSessionLedger;
pub use service::DaemonCommandError;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use koteli_client::DaemonClient;
use koteli_protocol::{AgentProfileEntry, DaemonEndpoint, ProviderStatus};
use tokio::sync::Mutex;

pub struct DaemonHandle {
    client: Option<Arc<Mutex<DaemonClient>>>,
    service: service::DaemonService,
    last_refresh: Instant,
    pending_error: Option<String>,
    project_root: Option<String>,
    agent_profiles: HashMap<String, AgentProfileEntry>,
    /// The daemon's provider; `None` when it has no model set up (I-088).
    llm_provider: Option<String>,
    llm_model: Option<String>,
    /// The agent profile a new conversation starts with, as the daemon
    /// reports it (`default_agent`); `None` from an older daemon.
    default_agent: Option<String>,
    provider_status: Option<ProviderStatus>,
    provider_statuses: HashMap<String, ProviderStatus>,
    context_window: Option<u64>,
    auto_compact: bool,
    auto_compact_threshold: u8,
    endpoint: Option<DaemonEndpoint>,
    /// The daemon's graph at connect, until the app takes it.
    graph_snapshot: Option<koteli_protocol::GraphSnapshotResult>,
    /// Reached as a remote daemon (`--daemon`): this machine's paths mean
    /// nothing to it, so turns name the daemon's project root as `.`.
    remote: bool,
}

impl DaemonHandle {
    pub fn get_project_root(&self) -> Option<&str> {
        self.project_root.as_deref()
    }

    pub fn get_agent_profiles(&self) -> &HashMap<String, AgentProfileEntry> {
        &self.agent_profiles
    }

    pub fn default_agent(&self) -> Option<&str> {
        self.default_agent.as_deref()
    }

    pub fn get_llm_model(&self) -> Option<&str> {
        self.llm_model.as_deref()
    }

    /// What to tell the user while the daemon has no model set up: its
    /// setup line, which says how to log in and pick, or names the logins
    /// and how to pick (I-088 S2); `None` once it has a model.
    pub fn model_setup_hint(&self) -> Option<&str> {
        if self.llm_provider.is_some() {
            return None;
        }
        self.provider_status
            .as_ref()?
            .last_error_message
            .as_deref()
            .filter(|message| !message.is_empty())
    }

    pub fn get_provider_status(&self) -> Option<&ProviderStatus> {
        self.provider_status.as_ref()
    }

    pub fn get_profile_provider_status(&self, profile: &str) -> Option<&ProviderStatus> {
        self.provider_statuses.get(profile)
    }

    pub fn get_context_window(&self) -> Option<u64> {
        self.context_window
    }

    pub fn get_auto_compact(&self) -> bool {
        self.auto_compact
    }

    pub fn get_auto_compact_threshold(&self) -> u8 {
        self.auto_compact_threshold
    }

    pub fn endpoint(&self) -> Option<&DaemonEndpoint> {
        self.endpoint.as_ref()
    }
}
