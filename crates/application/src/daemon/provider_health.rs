//! Default-provider health state owned by application composition.

use std::sync::Arc;

use async_trait::async_trait;
use kxai_core::model::{ChatStreamDelta, Conversation, Response, SamplingBackend};
use kxai_protocol::{ProviderReadinessState, ProviderStatus};
use kxai_shared::error::{LLMError, ProviderErrorKind};
use tokio::sync::{RwLock, mpsc::UnboundedSender};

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
        match result {
            Ok(_) => self.mark_success().await,
            Err(error) => self.mark_error(error).await,
        }
    }

    async fn mark_success(&self) {
        let now = now_rfc3339();
        let mut status = self.status.write().await;
        status.state = ProviderReadinessState::Ready;
        status.last_error_kind = None;
        status.last_error_message = None;
        status.retry_after = None;
        status.last_checked_at = Some(now.clone());
        status.updated_at = now;
    }

    async fn mark_error(&self, error: &LLMError) {
        if matches!(
            error,
            LLMError::TokenLimit { .. } | LLMError::ContextOverflow { .. }
        ) || error.provider_kind() == ProviderErrorKind::InvalidRequest
        {
            return;
        }
        let now = now_rfc3339();
        let kind = error.provider_kind();
        let state = match kind {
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
        let mut status = self.status.write().await;
        status.state = state;
        status.last_error_kind = Some(kind);
        status.last_error_message = Some(error.to_string());
        status.retry_after = error.retry_after();
        status.last_checked_at = Some(now.clone());
        status.updated_at = now;
    }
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
        stream_tx: UnboundedSender<ChatStreamDelta>,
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

fn now_rfc3339() -> String {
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
            .mark_error(&LLMError::ContextOverflow {
                tokens: 101,
                limit: 100,
            })
            .await;
        assert_eq!(health.snapshot().await.state, ProviderReadinessState::Ready);

        health
            .mark_error(&LLMError::provider_error(
                "test",
                ProviderErrorKind::Server,
                Some(500),
                None,
                "upstream failed",
            ))
            .await;
        assert_eq!(
            health.snapshot().await.state,
            ProviderReadinessState::Degraded
        );
    }
}
