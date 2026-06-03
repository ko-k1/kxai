use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use kxai_core::agent::{AgentBehavior, AgentProfile, BehaviorCreationError, BehaviorFactory};
use kxai_core::event::EventBus;
use kxai_core::runtime::RuntimeCommand;
use kxai_infrastructure::capability::CapabilityEnforcer;
use kxai_infrastructure::llm::provider;
use kxai_infrastructure::llm::SamplingBackend;
use kxai_infrastructure::repository::Repository;
use kxai_shared::capability::{Action, Capability, ResourcePattern};
use kxai_shared::id::AgentId;
use kxai_shared::task::{ContextKind, Scope, Task};
use tokio::sync::Mutex as AsyncMutex;

pub struct AppBehaviorFactory {
    default_backend: Arc<dyn SamplingBackend>,
    default_model: String,
    default_provider: String,
    default_api_key: Option<String>,
    repo: Arc<dyn Repository>,
    profiles: HashMap<String, AgentProfile>,
    backend_cache: AsyncMutex<HashMap<String, (Arc<dyn SamplingBackend>, String)>>,
    cmd_tx: Mutex<Option<tokio::sync::mpsc::Sender<RuntimeCommand>>>,
    event_bus: Mutex<Option<Arc<EventBus>>>,
}

impl AppBehaviorFactory {
    pub fn new(
        default_backend: Arc<dyn SamplingBackend>,
        repo: Arc<dyn Repository>,
        default_model: String,
        default_provider: String,
        default_api_key: Option<String>,
    ) -> Self {
        Self {
            default_backend,
            default_model,
            default_provider,
            default_api_key,
            repo,
            profiles: HashMap::new(),
            backend_cache: AsyncMutex::new(HashMap::new()),
            cmd_tx: Mutex::new(None),
            event_bus: Mutex::new(None),
        }
    }

    pub fn with_profiles(
        default_backend: Arc<dyn SamplingBackend>,
        repo: Arc<dyn Repository>,
        default_model: String,
        default_provider: String,
        default_api_key: Option<String>,
        profiles: HashMap<String, AgentProfile>,
    ) -> Self {
        Self {
            default_backend,
            default_model,
            default_provider,
            default_api_key,
            repo,
            profiles,
            backend_cache: AsyncMutex::new(HashMap::new()),
            cmd_tx: Mutex::new(None),
            event_bus: Mutex::new(None),
        }
    }

    /// Set the runtime command sender and event bus so coordinator agents can
    /// submit sub-tasks back to the runtime.
    pub fn set_runtime_channel(
        &self,
        cmd_tx: tokio::sync::mpsc::Sender<RuntimeCommand>,
        event_bus: Arc<EventBus>,
    ) {
        *self.cmd_tx.lock().unwrap() = Some(cmd_tx);
        *self.event_bus.lock().unwrap() = Some(event_bus);
    }

    pub fn profiles(&self) -> &HashMap<String, AgentProfile> {
        &self.profiles
    }

    pub fn cmd_tx(&self) -> Option<tokio::sync::mpsc::Sender<RuntimeCommand>> {
        self.cmd_tx.lock().unwrap().clone()
    }

    pub fn event_bus(&self) -> Option<Arc<EventBus>> {
        self.event_bus.lock().unwrap().clone()
    }

    async fn get_or_create_backend(
        &self,
        profile_name: &str,
    ) -> Result<(Arc<dyn SamplingBackend>, String), BehaviorCreationError> {
        let profile = match self.profiles.get(profile_name) {
            Some(p) => p,
            None => {
                return Ok((self.default_backend.clone(), self.default_model.clone()));
            }
        };

        {
            let cache = self.backend_cache.lock().await;
            if let Some(cached) = cache.get(profile_name) {
                return Ok((cached.0.clone(), cached.1.clone()));
            }
        }

        // Resolve API key with provider-aware fallback chain:
        //   1. profile's explicit api_key
        //   2. profile-specific env var (e.g. OPENCODE_ZEN_API_KEY or OPENCODEZEN_API_KEY)
        //   3. KXAI_LLM_API_KEY — only if the profile's provider
        //      matches the daemon's main provider (avoids sending an
        //      Anthropic key to the opencode-zen endpoint, etc.)
        let resolved_key = if !profile.api_key.is_empty() {
            profile.api_key.clone()
        } else {
            let var_names = kxai_infrastructure::llm::provider::provider_env_var_names(&profile.provider);
            let mut key = None;
            for name in &var_names {
                if let Ok(val) = std::env::var(name) {
                    if !val.is_empty() {
                        key = Some(val);
                        break;
                    }
                }
            }
            key.or_else(|| {
                if profile.provider == self.default_provider {
                    self.default_api_key.clone()
                        .filter(|k| !k.is_empty())
                } else {
                    None
                }
            })
            .unwrap_or_default()
        };
        let api_key = if resolved_key.is_empty() {
            None
        } else {
            Some(resolved_key)
        };

        match provider::create_backend(
            &profile.provider,
            api_key,
            Some(&profile.model),
            profile.base_url.as_deref(),
            profile.temperature,
        ) {
            Ok((backend, model)) => {
                let backend: Arc<dyn SamplingBackend> = Arc::from(backend);
                let mut cache = self.backend_cache.lock().await;
                cache.insert(profile_name.to_string(), (backend.clone(), model.clone()));
                Ok((backend, model))
            }
            Err(e) => {
                tracing::debug!(
                    "profile '{profile_name}' backend creation failed: {e}, \
                     falling back to daemon's default backend"
                );
                Ok((self.default_backend.clone(), self.default_model.clone()))
            }
        }
    }
}

#[async_trait]
impl BehaviorFactory for AppBehaviorFactory {
    async fn create_behavior(
        &self,
        task: &Task,
        agent_id: AgentId,
    ) -> Result<Box<dyn AgentBehavior>, BehaviorCreationError> {
        // Multi-file tasks get a coordinator agent that decomposes into sub-tasks
        if task.writable_paths().len() > 1 {
            let cmd_tx = self.cmd_tx().ok_or_else(|| -> BehaviorCreationError {
                "runtime command sender not set on factory".into()
            })?;
            let event_bus = self.event_bus().ok_or_else(|| -> BehaviorCreationError {
                "event bus not set on factory".into()
            })?;
            let agent = crate::coordinator::CoordinatorAgent::new(
                task.clone(),
                agent_id,
                cmd_tx,
                event_bus,
            );
            return Ok(Box::new(agent));
        }

        let profile_name = task.agent_profile.as_deref();
        let (backend, model_name) = match profile_name {
            Some(name) => self.get_or_create_backend(name).await?,
            None => (self.default_backend.clone(), self.default_model.clone()),
        };

        let tool_perms = task.tool_permissions;
        let prompt = profile_name
            .and_then(|name| self.profiles.get(name))
            .map(|p| p.prompt.clone());

        let mut capabilities: Vec<Capability> = task
            .context_refs
            .iter()
            .filter(|ctx| matches!(ctx.kind, ContextKind::File))
            .filter_map(|ctx| {
                let mut actions = Vec::new();
                if tool_perms.read {
                    actions.push(Action::Read);
                }
                if tool_perms.write && ctx.scope == Scope::ReadWrite {
                    actions.push(Action::Write);
                }
                if actions.is_empty() {
                    None
                } else {
                    let resource = if ctx.id == "." {
                        ResourcePattern("**".into())
                    } else {
                        ResourcePattern(ctx.id.clone())
                    };
                    Some(Capability { resource, actions })
                }
            })
            .collect();

        // Always allow reading any project file for context-gathering
        // (e.g. Cargo.toml for crate structure). Write stays restricted.
        if tool_perms.read {
            capabilities.push(Capability {
                resource: ResourcePattern("**".into()),
                actions: vec![Action::Read],
            });
        }

        let agent_repo: Arc<dyn Repository> = if capabilities.is_empty() && !tool_perms.read {
            self.repo.clone()
        } else if capabilities.is_empty() {
            self.repo.clone()
        } else {
            Arc::new(CapabilityEnforcer::new(
                self.repo.clone(),
                agent_id,
                capabilities,
            ))
        };

        let agent = crate::MockWorkerAgent::new_with_prompt(
            task.clone(),
            agent_id,
            backend.clone(),
            agent_repo,
            model_name.clone(),
            prompt,
        )
        .map_err(|e| -> BehaviorCreationError { e.into() })?;
        Ok(Box::new(agent))
    }
}
