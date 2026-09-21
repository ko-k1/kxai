//! Public provider-readiness DTOs.

use serde::{Deserialize, Serialize};

use koteli_shared::error::ProviderErrorKind;

/// Readiness state exposed for a configured model provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderReadinessState {
    Configured,
    MissingApiKey,
    InvalidConfig,
    Ready,
    Degraded,
    RateLimited,
    NotReady,
}

impl ProviderReadinessState {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Configured => "configured",
            Self::MissingApiKey => "missing_api_key",
            Self::InvalidConfig => "invalid_config",
            Self::Ready => "ready",
            Self::Degraded => "degraded",
            Self::RateLimited => "rate_limited",
            Self::NotReady => "not_ready",
        }
    }
}

impl std::fmt::Display for ProviderReadinessState {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// Public provider health snapshot.
///
/// Process-local endpoint and credential configuration is deliberately absent.
///
/// ```compile_fail
/// use koteli_shared::protocol::ProviderStatus;
/// let mut status: ProviderStatus = serde_json::from_str("{}").unwrap();
/// status.base_url = Some("https://private.example".into());
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProviderStatus {
    pub provider: String,
    #[serde(default)]
    pub model: Option<String>,
    pub state: ProviderReadinessState,
    #[serde(default)]
    pub last_error_kind: Option<ProviderErrorKind>,
    #[serde(default)]
    pub last_error_message: Option<String>,
    #[serde(default)]
    pub retry_after: Option<std::time::Duration>,
    #[serde(default)]
    pub last_checked_at: Option<String>,
    pub updated_at: String,
}
