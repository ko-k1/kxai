mod actions;
mod chat;
mod connect;
mod endpoint;
mod events;

pub use chat::DaemonChatBackend;
pub use endpoint::SharedDaemonEndpoint;

use std::collections::HashMap;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Instant;

use kxai_client::DaemonClient;
use kxai_protocol::{AgentProfileEntry, DaemonEndpoint, EventFrame, ProviderStatus, TaskSummary};
use tokio::sync::Mutex;
pub struct DaemonHandle {
    client: Option<Arc<Mutex<DaemonClient>>>,
    event_rx: tokio::sync::mpsc::UnboundedReceiver<EventFrame>,
    pending_tasks: Arc<StdMutex<Option<Vec<TaskSummary>>>>,
    last_refresh: Instant,
    project_root: Option<String>,
    agent_profiles: HashMap<String, AgentProfileEntry>,
    llm_model: Option<String>,
    provider_status: Option<ProviderStatus>,
    provider_statuses: HashMap<String, ProviderStatus>,
    context_window: Option<u64>,
    auto_compact: bool,
    auto_compact_threshold: u8,
    endpoint: Option<DaemonEndpoint>,
}

impl DaemonHandle {
    pub fn get_project_root(&self) -> Option<&str> {
        self.project_root.as_deref()
    }

    pub fn get_agent_profiles(&self) -> &HashMap<String, AgentProfileEntry> {
        &self.agent_profiles
    }

    pub fn get_llm_model(&self) -> Option<&str> {
        self.llm_model.as_deref()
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

    pub fn daemon_client(&self) -> Option<Arc<tokio::sync::Mutex<DaemonClient>>> {
        self.client.clone()
    }

    pub fn endpoint(&self) -> Option<&DaemonEndpoint> {
        self.endpoint.as_ref()
    }
}
