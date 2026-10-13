//! Default-provider health state owned by application composition.

use std::sync::Arc;

use async_trait::async_trait;
use koteli_core::model::{ChatStreamDelta, Conversation, Response, SamplingBackend};
use koteli_protocol::{ProviderReadinessState, ProviderStatus};
use koteli_shared::error::{LLMError, ProviderErrorKind};
use tokio::sync::{RwLock, mpsc::Sender};

pub struct ProviderHealth {
    status: RwLock<ProviderStatus>,
}

impl ProviderHealth {
    pub fn new(status: ProviderStatus) -> Self {
        Self {
            status: RwLock::new(status),
        }
    }

    pub async fn snapshot(&self) -> ProviderStatus {
        self.status.read().await.clone()
    }

    pub async fn mark_startup_error(
        &self,
        state: ProviderReadinessState,
        kind: ProviderErrorKind,
        message: String,
    ) {
        let now = now_rfc3339();
        let mut status = self.status.write().await;
        status.state = state;
        status.last_error_kind = Some(kind);
        status.last_error_message = Some(message);
        status.retry_after = None;
        status.last_checked_at = None;
        status.updated_at = now;
    }

    async fn record(&self, result: &Result<Response, LLMError>) {
        record_outcome(&mut *self.status.write().await, result);
    }
}

/// Fold one model call's outcome into a provider's readiness status.
///
/// WHY one mapping: the default provider and every agent profile track
/// health the same way; the two copies of this match were kept in step by
/// hand. Context-size and invalid-request errors describe the request, not
/// the provider, so they leave the status untouched.
pub(crate) fn record_outcome(status: &mut ProviderStatus, result: &Result<Response, LLMError>) {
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
                ProviderErrorKind::Auth
                | ProviderErrorKind::Quota
                | ProviderErrorKind::InvalidRequest
                | ProviderErrorKind::NotReady => ProviderReadinessState::NotReady,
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

pub(crate) struct HealthTrackingBackend {
    inner: Arc<dyn SamplingBackend>,
    health: Arc<ProviderHealth>,
}

impl HealthTrackingBackend {
    pub(crate) fn new(inner: Arc<dyn SamplingBackend>, health: Arc<ProviderHealth>) -> Self {
        Self { inner, health }
    }
}

#[async_trait]
impl SamplingBackend for HealthTrackingBackend {
    async fn think(&self, conversation: Conversation) -> Result<Response, LLMError> {
        let result = self.inner.think(conversation).await;
        self.health.record(&result).await;
        result
    }

    async fn think_stream(
        &self,
        conversation: Conversation,
        stream_tx: Sender<ChatStreamDelta>,
    ) -> Result<Response, LLMError> {
        let result = self.inner.think_stream(conversation, stream_tx).await;
        self.health.record(&result).await;
        result
    }
}

pub(crate) struct UnavailableBackend {
    provider: String,
    kind: ProviderErrorKind,
    message: String,
}

impl UnavailableBackend {
    pub(crate) fn new(provider: String, kind: ProviderErrorKind, message: String) -> Self {
        Self {
            provider,
            kind,
            message,
        }
    }

    fn error(&self) -> LLMError {
        LLMError::provider_error(&self.provider, self.kind, None, None, self.message.clone())
    }
}

#[async_trait]
impl SamplingBackend for UnavailableBackend {
    async fn think(&self, _conversation: Conversation) -> Result<Response, LLMError> {
        Err(self.error())
    }
}

pub(crate) fn initial_status(
    provider: String,
    model: Option<String>,
    state: ProviderReadinessState,
    error_kind: Option<ProviderErrorKind>,
    error_message: Option<String>,
) -> ProviderStatus {
    ProviderStatus {
        provider,
        model,
        state,
        last_error_kind: error_kind,
        last_error_message: error_message,
        retry_after: None,
        last_checked_at: None,
        updated_at: now_rfc3339(),
    }
}

/// Current time in the status timestamp format.
pub(crate) fn now_rfc3339() -> String {
    chrono::Utc::now().to_rfc3339()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn request_scoped_failures_do_not_poison_provider_health() {
        let health = ProviderHealth::new(initial_status(
            "test".into(),
            Some("model".into()),
            ProviderReadinessState::Ready,
            None,
            None,
        ));

        health
            .record(&Err(LLMError::ContextOverflow {
                tokens: 101,
                limit: 100,
            }))
            .await;
        assert_eq!(health.snapshot().await.state, ProviderReadinessState::Ready);

        health
            .record(&Err(LLMError::provider_error(
                "test",
                ProviderErrorKind::Server,
                Some(500),
                None,
                "upstream failed",
            )))
            .await;
        assert_eq!(
            health.snapshot().await.state,
            ProviderReadinessState::Degraded
        );
    }

    #[test]
    fn rate_limits_and_auth_failures_map_to_distinct_states() {
        let mut status = initial_status(
            "test".into(),
            None,
            ProviderReadinessState::Ready,
            None,
            None,
        );
        let failure = |kind| Err(LLMError::provider_error("test", kind, None, None, "x"));

        record_outcome(&mut status, &failure(ProviderErrorKind::RateLimit));
        assert_eq!(status.state, ProviderReadinessState::RateLimited);
        record_outcome(&mut status, &failure(ProviderErrorKind::Auth));
        assert_eq!(status.state, ProviderReadinessState::NotReady);
        assert!(status.last_checked_at.is_some());
    }
}
