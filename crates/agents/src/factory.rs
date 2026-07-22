use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use kxai_core::agent::{AgentBehavior, AgentProfile, BehaviorCreationError, BehaviorFactory};
use kxai_core::event::EventBus;
use kxai_core::runtime::RuntimeCommand;
use kxai_infrastructure::capability::CapabilityEnforcer;
use kxai_infrastructure::llm::SamplingBackend;
use kxai_infrastructure::llm::provider;
use kxai_infrastructure::repository::{Repository, WorkspaceRepository};
use kxai_shared::capability::{Action, Capability, ResourcePattern};
use kxai_shared::error::{LLMError, ProviderErrorKind};
use kxai_shared::id::AgentId;
use kxai_shared::protocol::{ChatStreamDelta, ProviderReadinessState, ProviderStatus};
use kxai_shared::task::{ContextKind, Scope, Task};
use tokio::sync::{Mutex as AsyncMutex, RwLock, mpsc::UnboundedSender};

type CachedBackend = (Arc<dyn SamplingBackend>, String);
type BackendCache = HashMap<String, CachedBackend>;

pub struct AppBehaviorFactory {
    default_backend: Arc<dyn SamplingBackend>,
    default_model: String,
    default_provider: String,
    default_api_key: Option<String>,
    default_context_window: Option<u64>,
    repo: Arc<dyn Repository>,
    profiles: HashMap<String, AgentProfile>,
    backend_cache: AsyncMutex<BackendCache>,
    profile_health: Arc<RwLock<HashMap<String, ProviderStatus>>>,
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
            default_context_window: None,
            repo,
            profiles: HashMap::new(),
            backend_cache: AsyncMutex::new(HashMap::new()),
            profile_health: Arc::new(RwLock::new(HashMap::new())),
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
        let profile_health = profiles
            .iter()
            .map(|(name, profile)| (name.clone(), configured_profile_status(profile)))
            .collect();
        Self {
            default_backend,
            default_model,
            default_provider,
            default_api_key,
            default_context_window: None,
            repo,
            profiles,
            backend_cache: AsyncMutex::new(HashMap::new()),
            profile_health: Arc::new(RwLock::new(profile_health)),
            cmd_tx: Mutex::new(None),
            event_bus: Mutex::new(None),
        }
    }

    pub fn with_profiles_and_context(
        default_backend: Arc<dyn SamplingBackend>,
        repo: Arc<dyn Repository>,
        default_model: String,
        default_provider: String,
        default_api_key: Option<String>,
        default_context_window: Option<u64>,
        profiles: HashMap<String, AgentProfile>,
    ) -> Self {
        let mut factory = Self::with_profiles(
            default_backend,
            repo,
            default_model,
            default_provider,
            default_api_key,
            profiles,
        );
        factory.default_context_window = default_context_window;
        factory
    }

    /// Set the runtime command sender and event bus so coordinator agents can
    /// submit sub-tasks back to the runtime.
    pub fn set_runtime_channel(
        &self,
        cmd_tx: tokio::sync::mpsc::Sender<RuntimeCommand>,
        event_bus: Arc<EventBus>,
    ) {
        *self.cmd_tx.lock().unwrap_or_else(|poisoned| {
            tracing::warn!("recovering poisoned runtime command-channel lock");
            poisoned.into_inner()
        }) = Some(cmd_tx);
        *self.event_bus.lock().unwrap_or_else(|poisoned| {
            tracing::warn!("recovering poisoned event-bus lock");
            poisoned.into_inner()
        }) = Some(event_bus);
    }

    pub fn profiles(&self) -> &HashMap<String, AgentProfile> {
        &self.profiles
    }

    pub async fn profile_statuses(&self) -> HashMap<String, ProviderStatus> {
        self.profile_health.read().await.clone()
    }

    pub fn cmd_tx(&self) -> Option<tokio::sync::mpsc::Sender<RuntimeCommand>> {
        self.cmd_tx
            .lock()
            .unwrap_or_else(|poisoned| {
                tracing::warn!("recovering poisoned runtime command-channel lock");
                poisoned.into_inner()
            })
            .clone()
    }

    pub fn event_bus(&self) -> Option<Arc<EventBus>> {
        self.event_bus
            .lock()
            .unwrap_or_else(|poisoned| {
                tracing::warn!("recovering poisoned event-bus lock");
                poisoned.into_inner()
            })
            .clone()
    }

    pub async fn resolve_chat_backend(
        &self,
        profile_name: Option<&str>,
    ) -> Result<
        (
            Arc<dyn SamplingBackend>,
            String,
            Option<String>,
            Option<u64>,
        ),
        BehaviorCreationError,
    > {
        let (backend, model) = match profile_name {
            Some(name) => self.get_or_create_backend(name).await?,
            None => (self.default_backend.clone(), self.default_model.clone()),
        };
        let prompt = profile_name
            .and_then(|name| self.profiles.get(name))
            .map(|profile| profile.prompt.clone());
        let context_window = profile_name
            .and_then(|name| self.profiles.get(name))
            .and_then(|profile| profile.context_window)
            .or(self.default_context_window);
        Ok((backend, model, prompt, context_window))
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
            let var_names =
                kxai_infrastructure::llm::provider::provider_env_var_names(&profile.provider);
            let mut key = None;
            for name in &var_names {
                if let Ok(val) = std::env::var(name)
                    && !val.is_empty()
                {
                    key = Some(val);
                    break;
                }
            }
            key.or_else(|| {
                if profile.provider == self.default_provider {
                    self.default_api_key.clone().filter(|k| !k.is_empty())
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
        let missing_api_key =
            provider::provider_needs_api_key(&profile.provider) && api_key.is_none();

        match provider::create_backend(
            &profile.provider,
            api_key,
            Some(&profile.model),
            profile.base_url.as_deref(),
            profile.temperature,
        ) {
            Ok((backend, model)) => {
                let backend: Arc<dyn SamplingBackend> = Arc::new(ProfileHealthBackend {
                    inner: Arc::from(backend),
                    profile_name: profile_name.to_string(),
                    statuses: self.profile_health.clone(),
                });
                let mut cache = self.backend_cache.lock().await;
                cache.insert(profile_name.to_string(), (backend.clone(), model.clone()));
                Ok((backend, model))
            }
            Err(e) => {
                let message = format!("profile '{profile_name}' backend creation failed: {e}");
                if let Some(status) = self.profile_health.write().await.get_mut(profile_name) {
                    status.state = if missing_api_key {
                        ProviderReadinessState::MissingApiKey
                    } else {
                        ProviderReadinessState::InvalidConfig
                    };
                    status.last_error_kind = Some(if missing_api_key {
                        ProviderErrorKind::Auth
                    } else {
                        ProviderErrorKind::InvalidRequest
                    });
                    status.last_error_message = Some(message.clone());
                    status.updated_at = now_rfc3339();
                }
                Err(message.into())
            }
        }
    }
}

struct ProfileHealthBackend {
    inner: Arc<dyn SamplingBackend>,
    profile_name: String,
    statuses: Arc<RwLock<HashMap<String, ProviderStatus>>>,
}

impl ProfileHealthBackend {
    async fn record(&self, result: &Result<kxai_infrastructure::llm::Response, LLMError>) {
        let mut statuses = self.statuses.write().await;
        let Some(status) = statuses.get_mut(&self.profile_name) else {
            return;
        };
        match result {
            Ok(_) => {
                status.state = ProviderReadinessState::Ready;
                status.last_error_kind = None;
                status.last_error_message = None;
                status.retry_after = None;
            }
            Err(error)
                if matches!(
                    error,
                    LLMError::TokenLimit { .. } | LLMError::ContextOverflow { .. }
                ) || error.provider_kind() == ProviderErrorKind::InvalidRequest =>
            {
                return;
            }
            Err(error) => {
                let kind = error.provider_kind();
                status.state = match kind {
                    ProviderErrorKind::RateLimit => ProviderReadinessState::RateLimited,
                    ProviderErrorKind::Network
                    | ProviderErrorKind::Timeout
                    | ProviderErrorKind::Server
                    | ProviderErrorKind::InvalidResponse => ProviderReadinessState::Degraded,
                    _ => ProviderReadinessState::NotReady,
                };
                status.last_error_kind = Some(kind);
                status.last_error_message = Some(error.to_string());
                status.retry_after = error.retry_after();
            }
        }
        let now = now_rfc3339();
        status.last_checked_at = Some(now.clone());
        status.updated_at = now;
    }
}

#[async_trait]
impl SamplingBackend for ProfileHealthBackend {
    async fn think(
        &self,
        conversation: kxai_infrastructure::llm::Conversation,
    ) -> Result<kxai_infrastructure::llm::Response, LLMError> {
        let result = self.inner.think(conversation).await;
        self.record(&result).await;
        result
    }

    async fn think_stream(
        &self,
        conversation: kxai_infrastructure::llm::Conversation,
        stream_tx: UnboundedSender<ChatStreamDelta>,
    ) -> Result<kxai_infrastructure::llm::Response, LLMError> {
        let result = self.inner.think_stream(conversation, stream_tx).await;
        self.record(&result).await;
        result
    }
}

fn configured_profile_status(profile: &AgentProfile) -> ProviderStatus {
    ProviderStatus {
        provider: profile.provider.clone(),
        model: (!profile.model.is_empty()).then(|| profile.model.clone()),
        base_url: profile.base_url.clone(),
        state: ProviderReadinessState::Configured,
        last_error_kind: None,
        last_error_message: None,
        retry_after: None,
        last_checked_at: None,
        updated_at: now_rfc3339(),
    }
}

fn now_rfc3339() -> String {
    chrono::Utc::now().to_rfc3339()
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
        let (backend, model_name, prompt, context_window) =
            self.resolve_chat_backend(profile_name).await?;

        let tool_perms = task.tool_permissions;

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
                    } else if ctx.id.ends_with(['/', '\\']) {
                        ResourcePattern(format!("{}*", ctx.id))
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

        // Deny by default: an empty capability set must not unwrap the repository
        // and accidentally grant unrestricted access.
        let workspace: Arc<dyn Repository> = Arc::new(WorkspaceRepository::new(self.repo.clone()));
        let agent_repo: Arc<dyn Repository> =
            Arc::new(CapabilityEnforcer::new(workspace, agent_id, capabilities));

        let agent = crate::WorkerAgent::new_with_prepared_repository(
            task.clone(),
            agent_id,
            backend.clone(),
            agent_repo,
            model_name.clone(),
            prompt,
            context_window,
        )
        .map_err(|e| -> BehaviorCreationError { e.into() })?;
        Ok(Box::new(agent))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kxai_infrastructure::llm::Conversation;
    use kxai_infrastructure::repository::MockRepository;
    use kxai_shared::task::ToolPermissions;

    fn profile(provider: &str, model: &str) -> AgentProfile {
        AgentProfile {
            name: "test".into(),
            description: String::new(),
            provider: provider.into(),
            model: model.into(),
            api_key: String::new(),
            base_url: None,
            temperature: None,
            context_window: None,
            prompt: String::new(),
            tool_permissions: ToolPermissions::default(),
        }
    }

    #[tokio::test]
    async fn profile_health_is_independent_and_updates_after_use() {
        let mut broken = profile("unknown", "model");
        broken.api_key = "key".into();
        let factory = AppBehaviorFactory::with_profiles(
            Arc::new(kxai_infrastructure::llm::MockBackend),
            Arc::new(MockRepository::new()),
            "default".into(),
            "mock".into(),
            None,
            HashMap::from([
                ("working".into(), profile("mock", "mock-backend")),
                ("broken".into(), broken),
            ]),
        );

        let (backend, _, _, _) = factory.resolve_chat_backend(Some("working")).await.unwrap();
        backend
            .think(Conversation::new(None, Vec::new(), 0))
            .await
            .unwrap();
        assert_eq!(
            factory.profile_statuses().await["working"].state,
            ProviderReadinessState::Ready
        );

        assert!(factory.resolve_chat_backend(Some("broken")).await.is_err());
        let statuses = factory.profile_statuses().await;
        assert_eq!(
            statuses["broken"].state,
            ProviderReadinessState::InvalidConfig
        );
        assert_eq!(statuses["working"].state, ProviderReadinessState::Ready);
    }
}
