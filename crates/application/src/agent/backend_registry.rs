//! Provider backend cache and per-profile readiness tracking.

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use kxai_core::agent::AgentProfile;
use kxai_core::model::{ChatStreamDelta, Conversation, Response, SamplingBackend};
use kxai_infrastructure::model::provider;
use kxai_protocol::{ProviderReadinessState, ProviderStatus};
use kxai_shared::error::{LLMError, ProviderErrorKind};
use tokio::sync::{Mutex, RwLock, mpsc::UnboundedSender};

type CachedBackend = (Arc<dyn SamplingBackend>, String);

pub(crate) struct ResolvedBackend {
    pub(crate) backend: Arc<dyn SamplingBackend>,
    pub(crate) model: String,
}

#[derive(Debug, thiserror::Error)]
pub enum BackendResolutionError {
    #[error("profile {profile:?} backend creation failed: {message}")]
    Creation { profile: String, message: String },
}

/// Application-owned cache and health tracker for configured model backends.
pub(crate) struct BackendRegistry {
    default_backend: Arc<dyn SamplingBackend>,
    default_model: String,
    default_provider: String,
    default_api_key: Option<String>,
    cache: Mutex<HashMap<String, CachedBackend>>,
    statuses: Arc<RwLock<HashMap<String, ProviderStatus>>>,
}

impl BackendRegistry {
    pub fn new(
        default_backend: Arc<dyn SamplingBackend>,
        default_model: String,
        default_provider: String,
        default_api_key: Option<String>,
        profiles: &HashMap<String, AgentProfile>,
    ) -> Self {
        let statuses = profiles
            .iter()
            .map(|(name, profile)| (name.clone(), configured_profile_status(profile)))
            .collect();
        Self {
            default_backend,
            default_model,
            default_provider,
            default_api_key,
            cache: Mutex::new(HashMap::new()),
            statuses: Arc::new(RwLock::new(statuses)),
        }
    }

    pub async fn profile_statuses(&self) -> HashMap<String, ProviderStatus> {
        self.statuses.read().await.clone()
    }

    pub(crate) async fn resolve(
        &self,
        profile_name: Option<&str>,
        profile: Option<&AgentProfile>,
    ) -> Result<ResolvedBackend, BackendResolutionError> {
        let (Some(profile_name), Some(profile)) = (profile_name, profile) else {
            return Ok(ResolvedBackend {
                backend: self.default_backend.clone(),
                model: self.default_model.clone(),
            });
        };

        if let Some(cached) = self.cache.lock().await.get(profile_name).cloned() {
            return Ok(ResolvedBackend {
                backend: cached.0,
                model: cached.1,
            });
        }

        let api_key = self.resolve_profile_key(profile);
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
                let backend: Arc<dyn SamplingBackend> = Arc::new(HealthTrackingBackend {
                    inner: Arc::from(backend),
                    profile_name: profile_name.to_string(),
                    statuses: self.statuses.clone(),
                });
                let mut cache = self.cache.lock().await;
                if let Some(cached) = cache.get(profile_name) {
                    return Ok(ResolvedBackend {
                        backend: cached.0.clone(),
                        model: cached.1.clone(),
                    });
                }
                cache.insert(profile_name.to_string(), (backend.clone(), model.clone()));
                Ok(ResolvedBackend { backend, model })
            }
            Err(error) => {
                let message = error.to_string();
                if let Some(status) = self.statuses.write().await.get_mut(profile_name) {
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
                Err(BackendResolutionError::Creation {
                    profile: profile_name.to_string(),
                    message,
                })
            }
        }
    }

    fn resolve_profile_key(&self, profile: &AgentProfile) -> Option<String> {
        if !profile.api_key.trim().is_empty() {
            return Some(profile.api_key.clone());
        }
        for name in provider::provider_env_var_names(&profile.provider) {
            if let Ok(value) = std::env::var(name)
                && !value.trim().is_empty()
            {
                return Some(value);
            }
        }
        (profile.provider == self.default_provider)
            .then(|| self.default_api_key.clone())
            .flatten()
            .filter(|key| !key.trim().is_empty())
    }
}

struct HealthTrackingBackend {
    inner: Arc<dyn SamplingBackend>,
    profile_name: String,
    statuses: Arc<RwLock<HashMap<String, ProviderStatus>>>,
}

impl HealthTrackingBackend {
    async fn record(&self, result: &Result<Response, LLMError>) {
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
impl SamplingBackend for HealthTrackingBackend {
    async fn think(&self, conversation: Conversation) -> Result<Response, LLMError> {
        let result = self.inner.think(conversation).await;
        self.record(&result).await;
        result
    }

    async fn think_stream(
        &self,
        conversation: Conversation,
        stream_tx: UnboundedSender<ChatStreamDelta>,
    ) -> Result<Response, LLMError> {
        let result = self.inner.think_stream(conversation, stream_tx).await;
        self.record(&result).await;
        result
    }
}

fn configured_profile_status(profile: &AgentProfile) -> ProviderStatus {
    ProviderStatus {
        provider: profile.provider.clone(),
        model: (!profile.model.is_empty()).then(|| profile.model.clone()),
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

#[cfg(test)]
mod tests {
    use async_trait::async_trait;
    use kxai_infrastructure::model::OfflineBackend;
    use kxai_shared::task::ToolPermissions;

    use super::*;

    struct FailingBackend;

    #[async_trait]
    impl SamplingBackend for FailingBackend {
        async fn think(&self, _conversation: Conversation) -> Result<Response, LLMError> {
            Err(LLMError::provider_error(
                "test",
                ProviderErrorKind::Network,
                None,
                None,
                "network unavailable",
            ))
        }
    }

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
        let profiles: HashMap<String, AgentProfile> = HashMap::from([
            ("working".into(), profile("mock", "mock-backend")),
            ("broken".into(), broken),
        ]);
        let registry = BackendRegistry::new(
            Arc::new(OfflineBackend),
            "default".into(),
            "mock".into(),
            None,
            &profiles,
        );

        let working = registry
            .resolve(Some("working"), profiles.get("working"))
            .await
            .unwrap();
        working
            .backend
            .think(Conversation::new(None, Vec::new(), 0))
            .await
            .unwrap();
        assert_eq!(
            registry.profile_statuses().await["working"].state,
            ProviderReadinessState::Ready
        );

        assert!(
            registry
                .resolve(Some("broken"), profiles.get("broken"))
                .await
                .is_err()
        );
        let statuses = registry.profile_statuses().await;
        assert_eq!(
            statuses["broken"].state,
            ProviderReadinessState::InvalidConfig
        );
        assert_eq!(statuses["working"].state, ProviderReadinessState::Ready);
    }

    #[tokio::test]
    async fn provider_failure_updates_only_the_bound_profile_health() {
        let profiles: HashMap<String, AgentProfile> = HashMap::from([
            ("failing".into(), profile("mock", "offline")),
            ("untouched".into(), profile("mock", "offline")),
        ]);
        let statuses = Arc::new(RwLock::new(
            profiles
                .iter()
                .map(|(name, profile)| (name.clone(), configured_profile_status(profile)))
                .collect(),
        ));
        let backend = HealthTrackingBackend {
            inner: Arc::new(FailingBackend),
            profile_name: "failing".into(),
            statuses: statuses.clone(),
        };

        assert!(
            backend
                .think(Conversation::new(None, Vec::new(), 0))
                .await
                .is_err()
        );

        let statuses = statuses.read().await;
        assert_eq!(statuses["failing"].state, ProviderReadinessState::Degraded);
        assert_eq!(
            statuses["failing"].last_error_kind,
            Some(ProviderErrorKind::Network)
        );
        assert!(statuses["failing"].last_checked_at.is_some());
        assert_eq!(
            statuses["untouched"].state,
            ProviderReadinessState::Configured
        );
    }
}
