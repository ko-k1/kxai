mod actions;
mod connect;
mod events;

use std::collections::HashMap;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Instant;

use kxai_client::DaemonClient;
use kxai_shared::protocol::{AgentProfileEntry, EventFrame, ProviderStatus, TaskSummary};
use tokio::sync::Mutex;
pub struct DaemonHandle {
    client: Option<Arc<Mutex<DaemonClient>>>,
    event_rx: tokio::sync::mpsc::UnboundedReceiver<EventFrame>,
    pending_tasks: Arc<StdMutex<Option<Vec<TaskSummary>>>>,
    last_refresh: Instant,
    project_root: Option<String>,
    agent_profiles: HashMap<String, AgentProfileEntry>,
    llm_provider: Option<String>,
    llm_api_key: Option<String>,
    llm_model: Option<String>,
    llm_base_url: Option<String>,
    llm_temperature: Option<f64>,
    provider_status: Option<ProviderStatus>,
}

impl DaemonHandle {
    pub fn get_project_root(&self) -> Option<&str> {
        self.project_root.as_deref()
    }

    pub fn get_agent_profiles(&self) -> &HashMap<String, AgentProfileEntry> {
        &self.agent_profiles
    }

    pub fn get_llm_provider(&self) -> Option<&str> {
        self.llm_provider.as_deref()
    }

    pub fn get_llm_api_key(&self) -> Option<&str> {
        self.llm_api_key.as_deref()
    }

    pub fn get_llm_model(&self) -> Option<&str> {
        self.llm_model.as_deref()
    }

    pub fn get_llm_base_url(&self) -> Option<&str> {
        self.llm_base_url.as_deref()
    }

    pub fn get_llm_temperature(&self) -> Option<f64> {
        self.llm_temperature
    }

    pub fn get_provider_status(&self) -> Option<&ProviderStatus> {
        self.provider_status.as_ref()
    }

    pub fn daemon_client(&self) -> Option<Arc<tokio::sync::Mutex<DaemonClient>>> {
        self.client.clone()
    }
}
