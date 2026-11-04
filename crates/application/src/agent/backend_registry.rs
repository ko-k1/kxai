//! Provider backend cache and per-profile readiness tracking.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use koteli_core::agent::AgentProfile;
use koteli_core::model::{ChatStreamDelta, Conversation, Response, SamplingBackend};
use koteli_infrastructure::model::provider;

use crate::daemon::{now_rfc3339, record_outcome};
use koteli_protocol::{ProviderReadinessState, ProviderStatus};
use koteli_shared::error::{LLMError, ProviderErrorKind};
use tokio::sync::{Mutex, RwLock, mpsc::Sender};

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
    /// Every declared profile, for the fallbacks a profile names.
    profiles: HashMap<String, AgentProfile>,
    cooldowns: Cooldowns,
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
            profiles: profiles.clone(),
            cooldowns: Cooldowns::new(UNAVAILABLE_COOLDOWN),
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
        let primary = self.resolve_profile(profile_name, profile).await?;
        let mut links = vec![Link {
            profile: profile_name.to_owned(),
            backend: primary.backend.clone(),
            answers_as: None,
        }];
        for name in &profile.fallback {
            let Some(fallback) = self.profiles.get(name) else {
                continue;
            };
            match self.resolve_profile(name, fallback).await {
                Ok(resolved) => links.push(Link {
                    profile: name.clone(),
                    backend: resolved.backend,
                    answers_as: Some(resolved.model),
                }),
                Err(error) => tracing::warn!(
                    profile = profile_name,
                    fallback = name.as_str(),
                    %error,
                    "fallback profile left out: its backend cannot be built"
                ),
            }
        }
        if links.len() == 1 {
            return Ok(primary);
        }
        Ok(ResolvedBackend {
            backend: Arc::new(FallbackBackend {
                links,
                cooldowns: self.cooldowns.clone(),
            }),
            model: primary.model,
        })
    }

    /// `profile`'s own backend, without its fallbacks.
    async fn resolve_profile(
        &self,
        profile_name: &str,
        profile: &AgentProfile,
    ) -> Result<ResolvedBackend, BackendResolutionError> {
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
        if let Some(status) = self.statuses.write().await.get_mut(&self.profile_name) {
            record_outcome(status, result);
        }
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
        stream_tx: Sender<ChatStreamDelta>,
    ) -> Result<Response, LLMError> {
        let result = self.inner.think_stream(conversation, stream_tx).await;
        self.record(&result).await;
        result
    }
}

/// How long a profile whose provider could not serve a call is passed over
/// for the next profile in a fallback chain.
///
/// WHY: a provider that is down for one call is likely down for the next,
/// and its own retries already spent their backoff on the first one; a
/// minute spares the following calls that wait and checks it again soon.
const UNAVAILABLE_COOLDOWN: Duration = Duration::from_secs(60);

/// Until when each profile's provider is passed over, shared by every chain.
#[derive(Clone)]
struct Cooldowns {
    until: Arc<std::sync::Mutex<HashMap<String, Instant>>>,
    length: Duration,
}

impl Cooldowns {
    fn new(length: Duration) -> Self {
        Self {
            until: Arc::default(),
            length,
        }
    }

    fn cooling(&self, profile: &str) -> bool {
        self.lock()
            .get(profile)
            .is_some_and(|until| Instant::now() < *until)
    }

    fn start(&self, profile: &str) {
        self.lock()
            .insert(profile.to_owned(), Instant::now() + self.length);
    }

    fn end(&self, profile: &str) {
        self.lock().remove(profile);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Instant>> {
        // WHY recover: the map holds plain deadlines, and a panic elsewhere
        // must not stop every chain from calling.
        self.until
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// One profile in a fallback chain.
struct Link {
    profile: String,
    backend: Arc<dyn SamplingBackend>,
    /// The model a fallback answers as; `None` for the chain's own profile.
    answers_as: Option<String>,
}

/// A profile's backend, then its fallback profiles' in order for a call its
/// provider could not serve.
///
/// WHY per call: a rate limit or an outage is the provider's state, not the
/// task's; the task keeps its conversation and goes on with another model.
struct FallbackBackend {
    /// The profile's own link first.
    links: Vec<Link>,
    cooldowns: Cooldowns,
}

/// Whether `error` says the provider could not serve the call, so another
/// provider may: not a request, credential, or response that would fail or
/// mislead on any of them.
fn provider_unavailable(error: &LLMError) -> bool {
    match error {
        LLMError::Timeout { .. } | LLMError::RateLimited { .. } => true,
        LLMError::ProviderError(details) => matches!(
            details.kind,
            ProviderErrorKind::RateLimit
                | ProviderErrorKind::Quota
                | ProviderErrorKind::Network
                | ProviderErrorKind::Timeout
                | ProviderErrorKind::Server
                | ProviderErrorKind::NotReady
        ),
        LLMError::TokenLimit { .. }
        | LLMError::InvalidResponse { .. }
        | LLMError::ContextOverflow { .. } => false,
    }
}

/// Run one streamed call, forwarding its deltas to `stream_tx`; also
/// answers whether it forwarded any of an answer.
///
/// WHY not every delta: a provider's own retries stream retry notices
/// before it gives up, and the reader holds no answer from those.
async fn stream_through(
    backend: &dyn SamplingBackend,
    conversation: Conversation,
    stream_tx: &Sender<ChatStreamDelta>,
) -> (Result<Response, LLMError>, bool) {
    let (attempt_tx, mut attempt_rx) =
        tokio::sync::mpsc::channel::<ChatStreamDelta>(stream_tx.max_capacity());
    let forward = async {
        let mut streamed = false;
        let mut reader_left = false;
        while let Some(delta) = attempt_rx.recv().await {
            streamed |= !delta.reasoning.is_empty() || !delta.content.is_empty();
            // WHY keep draining after the reader left: the call must not
            // block on it, and it still answers.
            if !reader_left && stream_tx.send(delta).await.is_err() {
                reader_left = true;
                tracing::debug!("model stream reader left before the call ended");
            }
        }
        streamed
    };
    // The call owns `attempt_tx`, so the forwarding ends when the call does.
    tokio::join!(backend.think_stream(conversation, attempt_tx), forward)
}

impl FallbackBackend {
    /// Call each link in turn until one answers, or fails for a reason
    /// another provider would share, or has streamed part of an answer.
    ///
    /// A cooling link is passed over while a later one is not.
    async fn call(
        &self,
        conversation: Conversation,
        stream_tx: Option<&Sender<ChatStreamDelta>>,
    ) -> Result<Response, LLMError> {
        let mut last_error = None;
        for (index, link) in self.links.iter().enumerate() {
            if self.cooldowns.cooling(&link.profile)
                && self.links[index + 1..]
                    .iter()
                    .any(|later| !self.cooldowns.cooling(&later.profile))
            {
                continue;
            }
            if let Some(error) = &last_error {
                tracing::warn!(%error, fallback = %link.profile, "provider unavailable; calling the fallback");
            }
            let (result, streamed) = match stream_tx {
                Some(stream_tx) => {
                    stream_through(link.backend.as_ref(), conversation.clone(), stream_tx).await
                }
                None => (link.backend.think(conversation.clone()).await, false),
            };
            match result {
                Ok(mut response) => {
                    self.cooldowns.end(&link.profile);
                    response.usage.fallback_model = link.answers_as.clone();
                    return Ok(response);
                }
                Err(error) if provider_unavailable(&error) => {
                    self.cooldowns.start(&link.profile);
                    // WHY not after a delta: the reader has part of an
                    // answer, and a second one would follow it.
                    if streamed {
                        return Err(error);
                    }
                    last_error = Some(error);
                }
                Err(error) => return Err(error),
            }
        }
        Err(last_error.unwrap_or_else(|| {
            LLMError::provider_error(
                "fallback",
                ProviderErrorKind::NotReady,
                None,
                None,
                "no profile in the fallback chain could be called",
            )
        }))
    }
}

#[async_trait]
impl SamplingBackend for FallbackBackend {
    async fn think(&self, conversation: Conversation) -> Result<Response, LLMError> {
        self.call(conversation, None).await
    }

    async fn think_stream(
        &self,
        conversation: Conversation,
        stream_tx: Sender<ChatStreamDelta>,
    ) -> Result<Response, LLMError> {
        self.call(conversation, Some(&stream_tx)).await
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

#[cfg(test)]
mod tests {
    use async_trait::async_trait;
    use koteli_infrastructure::model::OfflineBackend;
    use koteli_shared::task::ToolPermissions;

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

    /// Fails with `kind`, after streaming `delta` when there is one, and
    /// counts its calls.
    struct Unavailable {
        kind: ProviderErrorKind,
        delta: Option<ChatStreamDelta>,
        calls: std::sync::atomic::AtomicUsize,
    }

    impl Unavailable {
        fn new(kind: ProviderErrorKind) -> Arc<Self> {
            Arc::new(Self {
                kind,
                delta: None,
                calls: Default::default(),
            })
        }

        fn calls(&self) -> usize {
            self.calls.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    #[async_trait]
    impl SamplingBackend for Unavailable {
        async fn think(&self, _conversation: Conversation) -> Result<Response, LLMError> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err(LLMError::provider_error(
                "test",
                self.kind,
                None,
                None,
                "unavailable",
            ))
        }

        async fn think_stream(
            &self,
            conversation: Conversation,
            stream_tx: Sender<ChatStreamDelta>,
        ) -> Result<Response, LLMError> {
            if let Some(delta) = &self.delta {
                stream_tx.send(delta.clone()).await.unwrap();
            }
            self.think(conversation).await
        }
    }

    fn chain(
        primary: Arc<dyn SamplingBackend>,
        fallbacks: Vec<(Arc<dyn SamplingBackend>, &str)>,
    ) -> FallbackBackend {
        chain_cooling_for(Duration::ZERO, primary, fallbacks)
    }

    fn chain_cooling_for(
        cooldown: Duration,
        primary: Arc<dyn SamplingBackend>,
        fallbacks: Vec<(Arc<dyn SamplingBackend>, &str)>,
    ) -> FallbackBackend {
        let mut links = vec![Link {
            profile: "own".into(),
            backend: primary,
            answers_as: None,
        }];
        links.extend(fallbacks.into_iter().map(|(backend, model)| Link {
            profile: format!("{model}-profile"),
            backend,
            answers_as: Some(model.into()),
        }));
        FallbackBackend {
            links,
            cooldowns: Cooldowns::new(cooldown),
        }
    }

    #[tokio::test]
    async fn an_unavailable_profile_is_passed_over_while_it_cools_down() {
        let primary = Unavailable::new(ProviderErrorKind::Network);
        let backend = chain_cooling_for(
            Duration::from_secs(60),
            primary.clone(),
            vec![(Arc::new(OfflineBackend), "backup")],
        );

        for _ in 0..3 {
            let response = backend.think(conversation()).await.unwrap();
            assert_eq!(response.usage.fallback_model.as_deref(), Some("backup"));
        }
        assert_eq!(primary.calls(), 1, "a cooling profile was called again");

        let thawed = chain(primary.clone(), vec![(Arc::new(OfflineBackend), "backup")]);
        thawed.think(conversation()).await.unwrap();
        thawed.think(conversation()).await.unwrap();
        assert_eq!(primary.calls(), 3, "a cooled-down profile is called again");
    }

    #[tokio::test]
    async fn when_every_profile_cools_down_each_is_still_tried() {
        let primary = Unavailable::new(ProviderErrorKind::Network);
        let backup = Unavailable::new(ProviderErrorKind::Server);
        let backend = chain_cooling_for(
            Duration::from_secs(60),
            primary.clone(),
            vec![(backup.clone(), "backup")],
        );

        assert!(backend.think(conversation()).await.is_err());
        assert!(backend.think(conversation()).await.is_err());

        assert_eq!((primary.calls(), backup.calls()), (2, 2));
    }

    fn conversation() -> Conversation {
        Conversation::new(None, Vec::new(), 0)
    }

    #[tokio::test]
    async fn an_unavailable_provider_hands_the_call_to_the_fallbacks_in_order() {
        let primary = Unavailable::new(ProviderErrorKind::RateLimit);
        let first = Unavailable::new(ProviderErrorKind::Server);
        let backend = chain(
            primary.clone(),
            vec![
                (first.clone(), "first-model"),
                (Arc::new(OfflineBackend), "second-model"),
                (Arc::new(FailingBackend), "never-called"),
            ],
        );

        let response = backend.think(conversation()).await.unwrap();

        assert_eq!((primary.calls(), first.calls()), (1, 1));
        assert_eq!(
            response.usage.fallback_model.as_deref(),
            Some("second-model")
        );
    }

    #[tokio::test]
    async fn an_answer_from_the_profile_itself_names_no_fallback() {
        let fallback = Unavailable::new(ProviderErrorKind::Server);
        let backend = chain(Arc::new(OfflineBackend), vec![(fallback.clone(), "backup")]);

        let response = backend.think(conversation()).await.unwrap();

        assert_eq!(fallback.calls(), 0);
        assert_eq!(response.usage.fallback_model, None);
    }

    #[tokio::test]
    async fn errors_another_provider_would_repeat_are_not_handed_on() {
        for kind in [
            ProviderErrorKind::Auth,
            ProviderErrorKind::InvalidRequest,
            ProviderErrorKind::InvalidResponse,
        ] {
            let fallback = Unavailable::new(ProviderErrorKind::Server);
            let backend = chain(Unavailable::new(kind), vec![(fallback.clone(), "backup")]);
            let error = backend
                .think(conversation())
                .await
                .err()
                .expect("every provider failed");
            assert_eq!(fallback.calls(), 0, "{kind:?} was handed on");
            assert!(!provider_unavailable(&error));
        }
        assert!(!provider_unavailable(&LLMError::ContextOverflow {
            tokens: 2,
            limit: 1
        }));
        assert!(provider_unavailable(&LLMError::RateLimited {
            retry_after: std::time::Duration::from_secs(1)
        }));
    }

    #[tokio::test]
    async fn every_provider_unavailable_answers_the_last_error() {
        let backend = chain(
            Unavailable::new(ProviderErrorKind::RateLimit),
            vec![(Unavailable::new(ProviderErrorKind::Quota), "backup")],
        );
        let error = backend
            .think(conversation())
            .await
            .err()
            .expect("every provider failed");
        let LLMError::ProviderError(details) = error else {
            panic!("expected a provider error");
        };
        assert_eq!(details.kind, ProviderErrorKind::Quota);
    }

    #[tokio::test]
    async fn a_stream_falls_back_only_before_its_first_delta() {
        let (stream_tx, mut stream_rx) = tokio::sync::mpsc::channel(8);
        let silent = chain(
            Unavailable::new(ProviderErrorKind::Network),
            vec![(Arc::new(OfflineBackend), "backup")],
        );
        let response = silent
            .think_stream(conversation(), stream_tx.clone())
            .await
            .unwrap();
        assert_eq!(response.usage.fallback_model.as_deref(), Some("backup"));

        let retried = chain(
            Arc::new(Unavailable {
                kind: ProviderErrorKind::Network,
                delta: Some(ChatStreamDelta::retry(
                    koteli_core::model::ChatRetryStatus {
                        attempt: 2,
                        max_attempts: 2,
                        delay_ms: 10,
                        kind: ProviderErrorKind::Network,
                        message: "network error".into(),
                        reset_partial: false,
                    },
                )),
                calls: Default::default(),
            }),
            vec![(Arc::new(OfflineBackend), "backup")],
        );
        let response = retried
            .think_stream(conversation(), stream_tx.clone())
            .await
            .unwrap();
        assert_eq!(
            response.usage.fallback_model.as_deref(),
            Some("backup"),
            "a retry notice is no part of an answer"
        );

        let fallback = Unavailable::new(ProviderErrorKind::Server);
        let started = chain(
            Arc::new(Unavailable {
                kind: ProviderErrorKind::Network,
                delta: Some(ChatStreamDelta::reasoning("half an answer")),
                calls: Default::default(),
            }),
            vec![(fallback.clone(), "backup")],
        );
        assert!(
            started
                .think_stream(conversation(), stream_tx)
                .await
                .is_err()
        );
        assert_eq!(fallback.calls(), 0, "a started answer was answered twice");
        let mut deltas = Vec::new();
        while let Ok(delta) = stream_rx.try_recv() {
            deltas.push(delta);
        }
        assert!(
            deltas
                .iter()
                .any(|delta| delta == &ChatStreamDelta::reasoning("half an answer")),
            "the primary's delta reached the reader"
        );
    }

    #[tokio::test]
    async fn a_fallback_that_cannot_be_built_is_left_out() {
        let mut broken = profile("unknown", "model");
        broken.api_key = "key".into();
        let mut primary = profile("mock", "offline");
        primary.fallback = vec!["broken".into()];
        let profiles: HashMap<String, AgentProfile> =
            HashMap::from([("primary".into(), primary), ("broken".into(), broken)]);
        let registry = BackendRegistry::new(
            Arc::new(OfflineBackend),
            "default".into(),
            "mock".into(),
            None,
            &profiles,
        );

        let resolved = registry
            .resolve(Some("primary"), profiles.get("primary"))
            .await
            .unwrap();
        let response = resolved.backend.think(conversation()).await.unwrap();

        assert_eq!(response.usage.fallback_model, None);
        assert_eq!(
            registry.profile_statuses().await["broken"].state,
            ProviderReadinessState::InvalidConfig
        );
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
            fallback: Vec::new(),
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
