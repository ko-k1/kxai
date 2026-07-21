use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use kxai_agents::factory::AppBehaviorFactory;
use kxai_core::runtime::RuntimeCommand;
use kxai_core::scheduler::Scheduler;
use kxai_shared::id::{AgentId, TaskId};
use kxai_shared::task::Task;
use tokio::sync::{RwLock, mpsc};

use crate::provider_health::ProviderHealth;
use crate::subscriber::SubscriberRegistry;

pub struct DaemonState {
    pub cmd_tx: mpsc::Sender<RuntimeCommand>,
    pub running_agents: Arc<RwLock<HashMap<AgentId, TaskId>>>,
    pub tasks: Arc<RwLock<HashMap<TaskId, Task>>>,
    pub scheduler: Arc<RwLock<Scheduler>>,
    pub event_bus: Arc<kxai_core::event::EventBus>,
    pub subs: Arc<SubscriberRegistry>,
    pub start_time: Instant,
    pub project_root: PathBuf,
    pub llm_provider: String,
    pub llm_model: Option<String>,
    pub context_window: Option<u64>,
    pub auto_compact: bool,
    pub auto_compact_threshold: u8,
    pub provider_health: Arc<ProviderHealth>,
    pub behavior_factory: Arc<AppBehaviorFactory>,
}
